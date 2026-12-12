//! Single publisher for the local live directory. An incomplete update never
//! exposes a partial set of recordings to the title. Keep retired editions
//! alive here so a decoder dropping its cursor does not free a large book.
use super::{Book, Bridge, Edition, Hit, Line, Packet, global, relay::Relay};
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs,
    io::{self, Read, Write},
    path::Path,
    sync::{Arc, RwLock, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
struct Manifest {
    version: u32,
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    scene: bool,
    id: String,
    samples: usize,
    skip: usize,
    packets: Vec<Stamp>,
    take: Option<String>,
}

#[derive(Deserialize)]
struct Stamp {
    hash: String,
    frames: usize,
}

pub(super) fn check(ok: bool, msg: &'static str) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidData, msg))
    }
}

pub(super) fn read(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    check(meta.is_file() && meta.len() <= limit, "oversize file")?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(limit + 1).read_to_end(&mut bytes)?;
    check(bytes.len() as u64 == meta.len(), "file changed")?;
    Ok(bytes)
}

fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn take(dir: &Path, key: &str, count: usize) -> io::Result<Vec<i16>> {
    check(hex(key, 64), "bad take id")?;
    let size = 44 + 2 * count;
    let bytes = read(&dir.join("takes").join(format!("{key}.wav")), size as u64)?;
    check(
        bytes.len() == size && blake3::hash(&bytes).to_hex().as_str() == key,
        "take checksum",
    )?;
    check(
        &bytes[..4] == b"RIFF"
            && bytes[4..8] == ((size - 8) as u32).to_le_bytes()
            && &bytes[8..20] == b"WAVEfmt \x10\0\0\0"
            && &bytes[20..24] == b"\x01\0\x01\0"
            && bytes[24..28] == 48000u32.to_le_bytes()
            && bytes[28..32] == 96000u32.to_le_bytes()
            && &bytes[32..40] == b"\x02\0\x10\0data"
            && bytes[40..44] == ((size - 44) as u32).to_le_bytes(),
        "expected canonical PCM16 mono 48 kHz",
    )?;
    Ok(bytes[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(i16::from_le_bytes)
        .collect())
}

pub(super) fn load(dir: &Path) -> io::Result<Book> {
    let json = read(&dir.join("current.json"), 64 << 20)?;
    let manifest: Manifest = serde_json::from_slice(&json)?;
    check(
        manifest.version == 1 && manifest.entries.len() <= 10000,
        "unsupported catalogue",
    )?;
    let mut seen = HashSet::new();
    let mut lines = Vec::new();
    let mut samples = 0usize;
    for entry in manifest.entries {
        check(
            hex(&entry.id, 24) && seen.insert(entry.id.clone()),
            "bad or duplicate id",
        )?;
        check(
            entry.skip <= 5760
                && (1..=48000 * 180).contains(&entry.samples)
                && (1..=12000).contains(&entry.packets.len()),
            "invalid line extent",
        )?;
        let mut packets = Vec::new();
        let mut total = 0;
        for stamp in entry.packets {
            check(
                (120..=5760).contains(&stamp.frames) && stamp.frames.is_multiple_of(120),
                "bad frame count",
            )?;
            let hash = blake3::Hash::from_hex(stamp.hash)
                .map_err(|_| io::Error::other("bad packet hash"))?;
            packets.push(Packet {
                hash: *hash.as_bytes(),
                frames: stamp.frames,
            });
            total += stamp.frames;
        }
        check(entry.samples + entry.skip <= total, "truncated sequence")?;
        let data = if let Some(key) = entry.take {
            samples += entry.samples;
            check(samples <= (256 << 20), "PCM budget exceeded")?;
            Some(take(dir, &key, entry.samples)?)
        } else {
            None
        };
        let mut id = [0; 24];
        id.copy_from_slice(entry.id.as_bytes());
        lines.push(Line {
            scene: entry.scene,
            stats: Default::default(),
            id,
            skip: entry.skip,
            packets,
            samples: data,
        });
    }
    Ok(Book::new(lines))
}

pub(super) const MISSING_BYTES: u64 = 2 << 20;

// PID alone may be recycled. Use the same timestamp for the whole process.
pub(super) fn session_ms() -> u64 {
    static SESSION: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *SESSION.get_or_init(|| {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
    })
}

fn missing(dir: &Path, hit: Hit, seq: u64, millis: u128, relay: &mut Relay) -> io::Result<()> {
    let record = serde_json::to_vec(&serde_json::json!({
        "id": String::from_utf8_lossy(&hit.id), "seq": seq,
        "at_ms": millis, "pid": std::process::id(), "session_ms": session_ms()
    }))?;
    append(dir, "missing", record, relay)
}

fn append(dir: &Path, name: &str, mut record: Vec<u8>, relay: &mut Relay) -> io::Result<()> {
    let path = dir.join(format!("{name}.jsonl"));
    record.push(b'\n');
    let result = write_record(dir, name, &path, &record);
    relay.send(&record);
    result
}

fn write_record(dir: &Path, name: &str, path: &Path, record: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    if file.metadata()?.len() > MISSING_BYTES - record.len() as u64 {
        drop(file);
        let old = dir.join(format!("{name}.1.jsonl"));
        // Only missing lines need permanent history while Studio is offline.
        // The much busier playback diagnostics retain their bounded rotation.
        if name == "missing" && old.try_exists()? {
            let archive = dir.join("missing-archive");
            fs::create_dir_all(&archive)?;
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
            let dest = archive.join(format!("{}-{stamp}.jsonl", std::process::id()));
            check(!dest.try_exists()?, "voice archive conflict")?;
            fs::rename(&old, dest)?;
        }
        fs::rename(path, old)?;
        file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
    }
    file.write_all(record)
}

// Keep a bounded record of decoded audio, even when the last event was
// ambience. This measures frames written before the game's own mixer.
#[cfg(test)]
pub(super) fn report(dir: &Path, edition: &Edition) -> io::Result<()> {
    report_to(dir, &edition.active, (edition.index.lines, edition.index.pairs), &mut Relay::default())
}

fn report_to(dir: &Path, book: &Book, global: (u32, u32), relay: &mut Relay) -> io::Result<()> {
    use super::{DUAL, MONO, Relaxed, STEREO};
    let mut routes = Vec::new();
    for line in &book.0 {
        let samples = line.stats.samples.swap(0, Relaxed);
        let starts = line.stats.starts.swap(0, Relaxed);
        if samples != 0 || starts != 0 {
            routes.push(serde_json::json!({
                "id": String::from_utf8_lossy(&line.id),
                "starts": starts, "dub_frames": samples,
                "end_frame": line.stats.position.load(Relaxed)
            }));
        }
    }
    let mono = MONO.swap(0, Relaxed);
    let dual = DUAL.swap(0, Relaxed);
    let stereo = STEREO.swap(0, Relaxed);
    if routes.is_empty() && mono == 0 && dual == 0 && stereo == 0 {
        return Ok(());
    }
    let record = serde_json::to_vec(&serde_json::json!({
            "at_ms": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
            "pid": std::process::id(), "mono": mono, "dual": dual, "stereo": stereo,
            "session_ms": session_ms(), "global_lines": global.0, "global_pairs": global.1,
            "anchors": book.1.len(), "routes":routes,
        }))?;
    append(dir, "playback", record, relay)
}

#[cfg(test)]
pub(super) fn event(dir: &Path, name: &str, hit: Hit, seq: u64) -> io::Result<()> {
    event_to(dir, name, hit, seq, &mut Relay::default())
}

fn event_to(dir: &Path, name: &str, hit: Hit, seq: u64, relay: &mut Relay) -> io::Result<()> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    if name == "last.json"
        && !hit.replaced
        && let Err(error) = missing(dir, hit, seq, millis, relay)
    {
        tracing::warn!(%error, "cannot append missing voice event");
    }
    let json = serde_json::json!({
        "id": String::from_utf8_lossy(&hit.id), "seq": seq, "at_ms": millis, "replaced": hit.replaced
    });
    let tmp = dir.join(format!(".{name}.{}.{}.tmp", std::process::id(), seq));
    let mut file = fs::File::create_new(&tmp)?;
    let result = file.write_all(json.to_string().as_bytes());
    drop(file);
    if let Err(e) = result.and_then(|_| fs::rename(&tmp, dir.join(name))) {
        let _ = fs::remove_file(tmp);
        return Err(e);
    }
    Ok(())
}

fn hotkey() -> bool {
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_V},
        WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };
    let mut pid = 0;
    // SAFETY: the foreground handle is used only for the process query,
    // the out parameter is local, and all three key codes are valid.
    unsafe {
        let window = GetForegroundWindow();
        !window.is_null()
            && GetWindowThreadProcessId(window, &mut pid) != 0
            && pid == std::process::id()
            && [VK_CONTROL, VK_MENU, VK_V]
                .into_iter()
                .all(|k| GetAsyncKeyState(i32::from(k)) < 0)
    }
}

type Revision = Option<(SystemTime, u64)>;

fn revision(dir: &Path, file: &str) -> io::Result<Revision> {
    match fs::metadata(dir.join(file)) {
        Ok(m) => Ok(Some((m.modified()?, m.len()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub(super) fn preload(dir: std::path::PathBuf) -> io::Result<Arc<Bridge>> {
    check(
        dir.is_absolute() && victory_core::ensure_outside_repo(&dir).is_ok(),
        "invalid VICTORY_VOICE_DIR",
    )?;
    let stamp = revision(&dir, "current.json")?;
    let global_stamp = revision(&dir, global::FILE).unwrap_or_default();
    let book = if stamp.is_some() {
        load(&dir)?
    } else {
        Book::default()
    };
    let index = if global_stamp.is_some() {
        match global::Index::load(&dir) {
            Ok(index) => index,
            Err(error) if stamp.is_some() => {
                tracing::warn!(%error, "rejected global voice index");
                global::Index::default()
            }
            Err(error) => return Err(error),
        }
    } else {
        check(stamp.is_some(), "no voice catalogue or global index")?;
        global::Index::default()
    };
    check(
        revision(&dir, "current.json")? == stamp,
        "voice catalogue changed during startup",
    )?;
    tracing::info!(
        lines = book.0.len(),
        anchors = book.1.len(),
        global_lines = index.lines,
        global_pairs = index.pairs,
        "Voice Studio ready"
    );
    spawn(dir, Edition { active: Arc::new(book), index }, stamp, global_stamp)
}

pub(super) fn start() -> Option<Arc<Bridge>> {
    let dir = std::path::PathBuf::from(std::env::var_os("VICTORY_VOICE_DIR")?);
    if !dir.is_absolute() || victory_core::ensure_outside_repo(&dir).is_err() {
        tracing::warn!("VICTORY_VOICE_DIR must be absolute and outside the checkout");
        return None;
    }
    spawn(dir, Edition::default(), None, None)
        .map_err(|error| {
            tracing::warn!(%error, "Voice Studio worker unavailable");
        })
        .ok()
}

fn spawn(
    dir: std::path::PathBuf,
    edition: Edition,
    stamp: Revision,
    global_stamp: Revision,
) -> io::Result<Arc<Bridge>> {
    let (events, rx) = mpsc::sync_channel(1024);
    let bridge = Arc::new(Bridge {
        book: RwLock::new(edition),
        events,
    });
    let worker = Arc::clone(&bridge);
    std::thread::Builder::new()
        .name("victory-voice".into())
        .spawn(move || {
            let mut relay = Relay::start(&dir);
            let mut last = None;
            let mut seq = 0u64;
            let mut held = false;
            let mut previous = stamp;
            let mut last_global = global_stamp;
            let mut next = Instant::now();
            let mut retired = Vec::<Arc<Book>>::new();
            loop {
                if Instant::now() >= next {
                    let (active, counts) = {
                        let edition = worker.book.read().unwrap_or_else(|e| e.into_inner());
                        (Arc::clone(&edition.active), (edition.index.lines, edition.index.pairs))
                    };
                    if let Err(error) = report_to(&dir, &active, counts, &mut relay) {
                        tracing::warn!(%error, "cannot append voice playback");
                    }
                    retired.retain(|book| Arc::strong_count(book) > 1);
                    let current = revision(&dir, "current.json").unwrap_or(previous);
                    if current != previous && retired.len() < 2 {
                        let updated = if current.is_some() {
                            load(&dir)
                        } else {
                            Ok(Book::default())
                        };
                        match updated {
                            Ok(new) => {
                                tracing::info!(
                                    lines = new.0.len(),
                                    "Voice Studio catalogue loaded"
                                );
                                let new = Arc::new(new);
                                let mut lock =
                                    worker.book.write().unwrap_or_else(|e| e.into_inner());
                                let old = std::mem::replace(&mut lock.active, new);
                                drop(lock);
                                retired.push(old);
                            }
                            Err(error) => tracing::warn!(%error, "rejected Voice Studio catalogue"),
                        }
                        previous = current;
                    }
                    let current = revision(&dir, global::FILE).unwrap_or(last_global);
                    if current != last_global {
                        let updated = if current.is_some() {
                            global::Index::load(&dir)
                        } else {
                            Ok(global::Index::default())
                        };
                        match updated {
                            Ok(index) => {
                                tracing::info!(
                                    global_lines = index.lines, global_pairs = index.pairs,
                                    "Voice Studio global index refreshed"
                                );
                                let mut lock = worker.book.write().unwrap_or_else(|e| e.into_inner());
                                let old = std::mem::replace(&mut lock.index, index);
                                drop(lock);
                                drop(old);
                            }
                            Err(error) => tracing::warn!(%error, "rejected global voice index"),
                        }
                        last_global = current;
                    }
                    next = Instant::now() + Duration::from_millis(500);
                }
                if let Ok(hit) = rx.recv_timeout(Duration::from_millis(25)) {
                    seq = seq.wrapping_add(1);
                    last = Some(hit);
                    if let Err(error) = event_to(&dir, "last.json", hit, seq, &mut relay) {
                        tracing::warn!(%error, "cannot publish voice event");
                    }
                }
                let pressed = hotkey();
                if pressed
                    && !held
                    && let Some(hit) = last
                {
                    seq = seq.wrapping_add(1);
                    if let Err(error) = event_to(&dir, "marked.json", hit, seq, &mut relay) {
                        tracing::warn!(%error, "cannot mark line");
                    }
                }
                held = pressed;
            }
        })?;
    Ok(bridge)
}
