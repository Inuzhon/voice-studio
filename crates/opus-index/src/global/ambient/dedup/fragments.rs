//! Continuous reuse is measured on the union of matching 30 ms frames per
//! distinct recording, not on all pairs of intersecting windows. Whole-file
//! copies and copies differing only at the two margins cannot prove reuse.
use super::*;
use serde_json::json;
use std::collections::HashSet;
const BANKS: [&str; 2] = ["0xd22595cd38f2e2ed", "0x8d69c701181f6777"];
const RATE: u16 = 32000;
const FRAME_MS: usize = awc::FRAME as usize * 1000 / RATE as usize;
const MIN: usize = 300 / FRAME_MS;
const PARTS: usize = 2048;
const LIMIT: usize = 180_000_000;
type Hash = [u8; 32];
type Frame = [u8; 16];
const EMPTY: Frame = [0; 16];

#[derive(Default, Serialize)]
struct Inputs {
    scanned: usize,
    no_signal: usize,
    exact_copies: usize,
    edge_copies: usize,
    distinct: usize,
    active_frames: usize,
    packets: usize,
    rates: BTreeMap<u16, usize>,
}
#[derive(Clone, Copy, Default, Serialize)]
struct Coverage {
    recordings: usize,
    runs: usize,
    frames: usize,
    longest: usize,
}
impl Coverage {
    fn add(&mut self, mask: &[u8], bit: u8) {
        let mut length = 0;
        let mut seen = false;
        for &v in mask {
            if v & bit == 0 {
                length = 0;
                continue;
            }
            if length == 0 {
                self.runs += 1;
            }
            seen = true;
            length += 1;
            self.frames += 1;
            self.longest = self.longest.max(length);
        }
        self.recordings += usize::from(seen);
    }
}
struct Recording {
    id: String,
    bank: usize,
    start: usize,
    end: usize,
    core: Hash,
}
#[derive(Default)]
struct Corpus {
    inputs: [Inputs; 2],
    list: Vec<Recording>,
    data: Vec<Frame>,
    excluded: Vec<serde_json::Value>,
}

fn read(c: &Config, dir: &Path) -> Result<Corpus> {
    let path = dir.join("audio-ambient.tsv");
    let progress = dir.join("audio-ambient.progress.json");
    ensure!(
        path.canonicalize()? == path
            && progress.canonicalize()? == progress
            && progress.metadata()?.len() < 4096
    );
    let p: Progress = serde_json::from_slice(&fs::read(progress)?)?;
    ensure!(
        p.done && p.hash == digest(&path)? && p.source == signature(c, "ambient")?,
        "Сначала заверши --audio-hashes RUN ambient"
    );
    let mut hashes = BufReader::new(File::open(path)?).lines();
    let mut input =
        BufReader::new(File::open(c.studio.join("chase/index/ambient-map.tsv"))?).lines();
    ensure!(
        input.next().context("Нет карты")?? == MAP
            && hashes.next().context("Нет таблицы")?? == HEADER.trim_end()
    );
    let mut file = File::open(c.game.join(ARCHIVE))?;
    let banks = entries(c, ARCHIVE, None)?;
    let mut files = BTreeMap::new();
    let mut buf = Vec::new();
    let mut last = None;
    let mut selected = None;
    let mut exact = BTreeMap::new();
    let mut core = HashSet::new();
    let mut out = Corpus::default();
    let start = Instant::now();
    let mut scratch = vec![];
    let mut calculated = String::new();
    for line in input {
        let line = line?;
        let info = hashes.next().context("Потеряны строки отпечатков")??;
        let name = line
            .split('\t')
            .nth(2)
            .and_then(|s| s.split_once('/'))
            .context("Нет банка")?
            .0;
        let Some(bank) = BANKS.iter().position(|&b| b == name) else {
            continue;
        };
        let r = row(&line)?;
        let fields = info.split('\t').collect::<Vec<_>>();
        ensure!(fields.len() == 9 && fields[0] == r.id);
        let counts = &mut out.inputs[bank];
        counts.scanned += 1;
        let outer = banks.get(r.bank).context("Нет архива")?;
        if selected != Some(bank) {
            outer.check(file.metadata()?.len(), "archive")?;
            files = entries(c, ARCHIVE, Some(r.bank))?;
            selected = Some(bank);
            last = None;
        }
        let selector = u64::from_str_radix(&r.container[2..], 16)?;
        if last != Some((r.offset, selector, r.size, r.count)) {
            checked(&mut file, &mut buf, &r, outer, &files)?;
            last = Some((r.offset, selector, r.size, r.count));
        }
        let (packets, hz) = awc::parse_with_rate(&buf, r.stream, r.samples)?;
        *counts.rates.entry(hz).or_default() += 1;
        ensure!(hz == RATE, "Проверь частоту {hz} у {}", r.id);
        calculated.clear();
        fingerprint(&mut calculated, r.id, r.samples, &packets, &mut scratch)?;
        ensure!(calculated.trim_end() == info, "Изменился поток {}", r.id);
        if fields[8] != "1" {
            out.excluded.push(json!({"id":r.id,"kind":"no_signal","bank":bank,"samples":r.samples,"packets":packets.len(),"hash":fields[1]}));
            counts.no_signal += 1;
            continue;
        }
        let key = *blake3::Hash::from_hex(fields[1])?.as_bytes();
        let middle = *blake3::Hash::from_hex(fields[2])?.as_bytes();
        if let Some(first) = exact.insert((bank, key), r.id.to_owned()) {
            out.excluded.push(json!({"id":r.id,"kind":"exact","other":first,"bank":bank,"samples":r.samples,"packets":packets.len(),"hash":fields[1]}));
            counts.exact_copies += 1;
            continue;
        }
        if !core.insert((bank, middle)) {
            counts.edge_copies += 1;
            continue;
        }
        let begin = out.data.len();
        ensure!(begin + packets.len() <= LIMIT);
        if out.data.capacity() < begin + packets.len() {
            out.data.try_reserve_exact(4_000_000)?;
        }
        for (i, p) in packets.iter().enumerate() {
            // Only complete audible packets count towards the threshold.
            // Exclude small DTX and constant packet runs (even if padded).
            let clipped =
                i == 0 || (i + 1) * awc::FRAME as usize > (r.samples + awc::SKIP) as usize;
            let repeated = (i > 0 && packets[i - 1] == *p) || packets.get(i + 1) == Some(p);
            let frame = if clipped || repeated || p.len() < 16 {
                EMPTY
            } else {
                counts.active_frames += 1;
                blake3::hash(p).as_bytes()[..16].try_into()?
            };
            out.data.push(frame);
        }
        counts.distinct += 1;
        counts.packets += packets.len();
        out.list.push(Recording {
            id: r.id.to_owned(),
            bank,
            start: begin,
            end: out.data.len(),
            core: middle,
        });
        if out.list.len().is_multiple_of(100000) {
            eprintln!(
                "Потоков {} · пакетов {} · {:.1} с",
                out.list.len(),
                out.data.len(),
                start.elapsed().as_secs_f64()
            );
        }
    }
    ensure!(hashes.next().is_none() && out.inputs.iter().all(|i| i.scanned > 0));
    Ok(out)
}

#[derive(Clone, Copy)]
struct Window {
    key: u64,
    row: u32,
    at: u32,
}
fn frame_key(frame: &Frame) -> u64 {
    u64::from_le_bytes(frame[..8].try_into().unwrap())
}
fn windows(c: &Corpus) -> Vec<Vec<Window>> {
    let mut shards = (0..PARTS)
        .map(|_| Vec::with_capacity(c.data.len() / PARTS))
        .collect::<Vec<_>>();
    for (n, r) in c.list.iter().enumerate() {
        let mut rolling = 0u64;
        let mut active = 0;
        for i in r.start..r.end {
            if c.data[i] == EMPTY {
                rolling = 0;
                active = 0;
                continue;
            }
            rolling = rolling.rotate_left(5) ^ frame_key(&c.data[i]);
            if active >= MIN {
                rolling ^= frame_key(&c.data[i - MIN]).rotate_left((5 * MIN) as u32);
            }
            active += 1;
            if active >= MIN {
                shards[(rolling as usize) % PARTS].push(Window {
                    key: rolling,
                    row: n as u32,
                    at: (i + 1 - MIN) as u32,
                });
            }
        }
    }
    shards
}
#[derive(Default, Serialize)]
struct Results {
    within: [Coverage; 2],
    other_bank: [Coverage; 2],
    either: [Coverage; 2],
}
struct Hits {
    marks: Vec<u8>,
    windows: [usize; 2],
    examples: Vec<serde_json::Value>,
}
fn section(c: &Corpus, w: Window, n: usize) -> &[Frame] {
    &c.data[w.at as usize..w.at as usize + n]
}
impl Hits {
    fn matching(&mut self, c: &Corpus, group: &[Window], length: usize) {
        let mut first: [Option<&Recording>; 2] = [None, None];
        let mut other = [false; 2];
        let shift = if length == MIN { 0 } else { 2 };
        for w in group {
            let line = &c.list[w.row as usize];
            let initial = first[line.bank].get_or_insert(line);
            other[line.bank] |= initial.core != line.core;
        }
        let mut shared = false;
        for w in group {
            let line = &c.list[w.row as usize];
            let own = other[line.bank];
            let cross =
                other[1 - line.bank] || first[1 - line.bank].is_some_and(|a| a.core != line.core);
            if !own && !cross {
                continue;
            }
            let mask = (u8::from(own) | u8::from(cross) << 1) << shift;
            for byte in &mut self.marks[w.at as usize..w.at as usize + length] {
                *byte |= mask;
            }
            if !shared
                && self.examples.len() < 20
                && let Some(partner) = group
                    .iter()
                    .find(|p| c.list[p.row as usize].core != line.core)
            {
                let mate = &c.list[partner.row as usize];
                self.examples.push(json!({"frames":length,"id":line.id,"packet":w.at as usize-line.start,"other":mate.id,"offset":partner.at as usize-mate.start}));
            }
            shared = true;
        }
        self.windows[shift / 2] += usize::from(shared);
    }
    fn bucket(&mut self, c: &Corpus, bucket: &mut [Window]) {
        if bucket.len() < 2 || bucket.iter().all(|w| w.row == bucket[0].row) {
            return;
        }
        // The rolling integer is only an accelerator. Compare every 128-bit
        // packet digest in order before admitting a continuous match.
        bucket.sort_unstable_by(|a, b| section(c, *a, MIN).cmp(section(c, *b, MIN)));
        for same in bucket.chunk_by(|a, b| section(c, *a, MIN) == section(c, *b, MIN)) {
            if same.len() < 2 {
                continue;
            }
            self.matching(c, same, MIN);
            let mut long = same
                .iter()
                .copied()
                .filter(|w| {
                    w.at as usize + 2 * MIN <= c.list[w.row as usize].end
                        && !section(c, *w, 2 * MIN)[MIN..].contains(&EMPTY)
                })
                .collect::<Vec<_>>();
            if long.len() < 2 {
                continue;
            }
            long.sort_unstable_by(|a, b| section(c, *a, 2 * MIN).cmp(section(c, *b, 2 * MIN)));
            for same in long.chunk_by(|a, b| section(c, *a, 2 * MIN) == section(c, *b, 2 * MIN)) {
                if same.len() > 1 {
                    self.matching(c, same, 2 * MIN);
                }
            }
        }
    }
    fn summary(&self, c: &Corpus) -> [Results; 2] {
        let mut results = [Results::default(), Results::default()];
        for r in &c.list {
            let marks = &self.marks[r.start..r.end];
            let out = &mut results[r.bank];
            for i in 0..2 {
                out.within[i].add(marks, 1 << (2 * i));
                out.other_bank[i].add(marks, 2 << (2 * i));
                out.either[i].add(marks, 3 << (2 * i));
            }
        }
        results
    }
}
fn analyse(c: &Corpus) -> Hits {
    let mut hits = Hits {
        marks: vec![0; c.data.len()],
        windows: [0, 0],
        examples: vec![],
    };
    for (n, mut bucket) in windows(c).into_iter().enumerate() {
        bucket.sort_unstable_by_key(|w| w.key);
        for group in bucket.chunk_by_mut(|a, b| a.key == b.key) {
            if group.len() > 1 {
                hits.bucket(c, group);
            }
        }
        if (n + 1).is_multiple_of(512) {
            eprintln!("Сверено {}/{} частей", n + 1, PARTS);
        }
    }
    hits
}
pub(super) fn scan(c: &Config, dir: &Path) -> Result<()> {
    let file = dir.join("audio-fragments.json");
    let started = Instant::now();
    let corpus = read(c, dir)?;
    eprintln!(
        "Готовы отпечатки {} потоков · {} пакетов",
        corpus.list.len(),
        corpus.data.len()
    );
    let hits = analyse(&corpus);
    let summary = hits.summary(&corpus);
    let result = json!({"version":2,"banks":BANKS,"playbackHz":RATE,"samplesPerPacket":awc::FRAME,
        "packetMs":FRAME_MS,"thresholdPackets":[MIN,MIN*2],"thresholdMs":[MIN*FRAME_MS,2*MIN*FRAME_MS],
        "inputs":corpus.inputs,"coverage":summary,"sharedWindowTypes":hits.windows,"examples":hits.examples,"excluded":corpus.excluded});
    let bytes = serde_json::to_vec_pretty(&result)?;
    super::report(&file, &bytes)?;
    eprintln!(
        "Фрагменты {:?} · {:.1} с",
        hits.windows,
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn add(c: &mut Corpus, bank: usize, code: u8, frames: impl IntoIterator<Item = u8>) {
        let start = c.data.len();
        c.data.extend(frames.into_iter().map(|n| [n; 16]));
        c.list.push(Recording {
            id: code.to_string(),
            bank,
            start,
            end: c.data.len(),
            core: [code; 32],
        });
    }
    #[test]
    fn shared_packet_spans_count_once_and_at_the_awc_playback_clock() {
        assert_eq!((FRAME_MS, MIN), (30, 10));
        let mut c = Corpus::default();
        add(&mut c, 0, 1, 1..=35);
        add(&mut c, 0, 2, 7..=30);
        add(&mut c, 1, 3, 20..=36);
        let hits = analyse(&c);
        let r = hits.summary(&c);
        assert_eq!(r[0].within[0].frames, 48);
        assert_eq!(r[0].within[1].frames, 48);
        assert_eq!(r[0].within[1].runs, 2);
        assert_eq!(r[1].other_bank[0].frames, 16);
        assert_eq!(r[1].other_bank[1].frames, 0);
        assert_eq!(r[0].either[0].frames, 53);
    }
    #[test]
    fn empty_frame_interrupts_both_matches_and_equal_recordings_do_not_count() {
        let mut c = Corpus::default();
        add(&mut c, 0, 1, 1..=19);
        add(&mut c, 1, 1, 1..=19);
        add(&mut c, 0, 2, (1..10).chain([0]).chain(11..=19));
        let hits = analyse(&c);
        assert_eq!(hits.windows, [0, 0]);
        assert!(hits.marks.iter().all(|v| *v == 0));
    }
}
