//! Optional local dubbing for mono Opus. A stream is a reusable
//! decoder, not a line id. Match a contiguous prefix of the actual packets,
//! pin that edition until the line ends, then let the next line pick up a
//! new take. Both XApu paths keep decoding even while playing a replacement:
//! a hole or a seek can therefore fall back to the original immediately.
//!
//! The worker sorts lines by packet sequence. Lines sharing a prefix are
//! contiguous, so two binary searches narrow the window without allocating.
//! Seekable stems also have an index of unambiguous full packet hashes.
//! No file, network, JSON, or blocking lock on the command path.

use std::{
    collections::HashMap,
    ops::Range,
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc::SyncSender,
    },
};

mod files;
mod global;
mod relay;
#[cfg(test)]
mod tests;

static LIVE: OnceLock<Option<Arc<Bridge>>> = OnceLock::new();

pub(super) fn prepare() -> std::io::Result<()> {
    let Some(dir) = std::env::var_os("VICTORY_VOICE_DIR") else {
        return Ok(());
    };
    if LIVE.get().is_none() {
        let ready = files::preload(dir.into())?;
        LIVE.set(Some(ready))
            .map_err(|_| std::io::Error::other("audio already active"))?;
    }
    Ok(())
}

pub(super) fn connect() {
    LIVE.get_or_init(files::start);
}

struct Bridge {
    book: RwLock<Edition>,
    events: SyncSender<Hit>,
}

#[derive(Default)]
struct Edition {
    active: Arc<Book>,
    index: global::Index,
}

#[derive(Default)]
struct Book(Vec<Line>, HashMap<Packet, Point>, global::LiveFilter);

#[derive(Clone, Copy)]
struct Point {
    line: usize,
    index: usize,
    offset: usize,
}

impl Book {
    fn new(mut lines: Vec<Line>) -> Self {
        lines.sort_unstable_by(|a, b| a.packets.cmp(&b.packets));
        let mut points = HashMap::new();
        for (line, entry) in lines.iter().enumerate().filter(|(_, l)| l.scene) {
            let mut offset = 0;
            for (index, &packet) in entry.packets.iter().enumerate() {
                points
                    .entry(packet)
                    .and_modify(|p: &mut Point| p.line = usize::MAX)
                    .or_insert(Point {
                        line,
                        index,
                        offset,
                    });
                offset += packet.frames;
            }
        }
        points.retain(|_, p| p.line != usize::MAX);
        for entry in lines.iter().filter(|l| !l.scene) {
            for packet in &entry.packets {
                points.remove(packet);
            }
        }
        let filter = global::LiveFilter::new(&lines, points.keys());
        Self(lines, points, filter)
    }
}

struct Line {
    scene: bool,
    stats: Stats,
    id: [u8; 24],
    packets: Vec<Packet>,
    skip: usize,
    samples: Option<Vec<i16>>,
}

#[derive(Default)]
struct Stats {
    samples: AtomicU64,
    starts: AtomicU64,
    position: AtomicU64,
}

#[derive(Clone, Copy, PartialOrd, Ord, PartialEq, Eq, Hash)]
struct Packet {
    hash: [u8; 32],
    frames: usize,
}

#[derive(Clone, Copy)]
struct Hit {
    id: [u8; 24],
    replaced: bool,
}

#[derive(Default)]
pub(super) struct Cursor {
    book: Option<Arc<Book>>,
    candidates: Range<usize>,
    index: usize,
    offset: usize,
    identified: bool,
    detector: global::Detector,
}

impl Cursor {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn apply(&mut self, bytes: &[u8], pcm: &mut [f32], channels: usize) {
        if let Some(Some(bridge)) = LIVE.get() {
            if channels == 1 {
                MONO.fetch_add(1, Relaxed);
                self.receive_channels(bridge, bytes, pcm, channels);
            } else if bytes.first().is_some_and(|toc| toc & 4 == 0) {
                // A mono Opus packet may be decoded to two output channels.
                DUAL.fetch_add(1, Relaxed);
                self.receive_channels(bridge, bytes, pcm, channels);
            } else {
                STEREO.fetch_add(1, Relaxed);
                self.reset();
            }
        }
    }

    #[cfg(test)]
    fn receive(&mut self, bridge: &Bridge, bytes: &[u8], pcm: &mut [f32]) {
        self.receive_channels(bridge, bytes, pcm, 1)
    }

    fn receive_channels(
        &mut self,
        bridge: &Bridge,
        bytes: &[u8],
        pcm: &mut [f32],
        channels: usize,
    ) {
        if bytes.is_empty() || pcm.is_empty() {
            self.reset();
            return;
        }
        let packet = Packet {
            hash: *blake3::hash(bytes).as_bytes(),
            frames: pcm.len() / channels,
        };
        // A reused decoder need not be reset between two adjacent lines.
        if self.book.is_some() {
            if self.advance(bridge, packet, bytes.len(), pcm) {
                if self.book.is_some() && !self.identified {
                    // A shared prefix is not yet a match. Keep following
                    // unregistered speech across these ambiguous packets.
                    if let Ok(current) = bridge.book.try_read() {
                        self.detector.observe(&current, bridge, packet, bytes.len());
                    } else {
                        self.detector = Default::default();
                    }
                }
                return;
            }
            *self = Self { detector: self.detector, ..Self::default() };
        }
        let Ok(edition) = bridge.book.try_read() else {
            self.detector = Default::default();
            return;
        };
        let current = &edition.active;
        self.detector.observe(&edition, bridge, packet, bytes.len());
        // Most packets belong to unrelated ambience. The bitmap covers
        // every live start and every scene anchor and may only overmatch.
        if !current.2.maybe(packet) {
            return;
        }
        // A page may start in the middle of a take, or follow a decoder
        // reset. Never align a new cursor by a DTX token or repeated hash.
        if let Some(p) = current.1.get(&packet).filter(|_| bytes.len() >= 16) {
            self.candidates = p.line..p.line + 1;
            self.index = p.index;
            self.offset = p.offset;
        } else {
            self.candidates = 0..current.0.len();
        }
        self.book = Some(Arc::clone(current));
        drop(edition);
        if !self.advance(bridge, packet, bytes.len(), pcm) {
            self.book = None;
            self.candidates = 0..0;
        }
    }

    fn advance(&mut self, bridge: &Bridge, packet: Packet, size: usize, pcm: &mut [f32]) -> bool {
        let Some(book) = &self.book else { return false };
        let start = self.candidates.start;
        let window = &book.0[self.candidates.clone()];
        let at = |l: &Line| l.packets.get(self.index).copied();
        let lower = window.partition_point(|l| at(l) < Some(packet));
        let end = window.partition_point(|l| at(l) <= Some(packet));
        if lower == end {
            return false;
        }
        self.candidates = start + lower..start + end;
        self.index += 1;
        let offset = self.offset;
        self.offset += packet.frames;
        if self.candidates.len() != 1 {
            return true;
        }

        let line = &book.0[self.candidates.start];
        // A standalone line needs a prefix. A scene can restart at an exact anchor.
        let starting = !self.identified
            && (self.index >= 2 || (line.scene && book.1.contains_key(&packet)))
            && size >= 16
            && self.offset > line.skip;
        if starting {
            self.detector = Default::default();
            self.identified = true;
            let first = line.stats.starts.fetch_add(1, Relaxed) == 0;
            if !line.scene || first {
                let _ = bridge.events.try_send(Hit {
                    id: line.id,
                    replaced: line.samples.is_some(),
                });
            }
        }
        if self.identified
            && let Some(data) = &line.samples
        {
            // The archive's first sample is after Opus pre-skip. XApu's
            // first_frame/frame_count and converter are applied afterwards.
            let channels = pcm.len() / packet.frames;
            let dst = line.skip.saturating_sub(offset).min(packet.frames);
            let src = offset.saturating_sub(line.skip).min(data.len());
            let n = (packet.frames - dst).min(data.len() - src);
            line.stats.position.store((src + n) as u64, Relaxed);
            line.stats.samples.fetch_add(n as u64, Relaxed);
            // Blend over two milliseconds rather than jumping to the
            // Russian waveform at an arbitrary point in its cycle.
            for (i, (out, sample)) in pcm[dst * channels..]
                .chunks_exact_mut(channels)
                .zip(&data[src..])
                .enumerate()
            {
                let dub = f32::from(*sample) / 32768.;
                if starting && !line.scene && i < 96 {
                    for s in out {
                        *s += (dub - *s) * (i as f32 / 96.);
                    }
                } else {
                    out.fill(dub);
                }
            }
        }
        if self.index == line.packets.len() {
            self.reset();
        }
        true
    }
}

static MONO: AtomicU64 = AtomicU64::new(0);
static DUAL: AtomicU64 = AtomicU64::new(0);
static STEREO: AtomicU64 = AtomicU64::new(0);
