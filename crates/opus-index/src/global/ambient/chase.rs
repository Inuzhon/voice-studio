//! Build a separate, compatible VSGLOB01 candidate for the story, dispatcher,
//! helicopter and pedestrian banks. Never overwrite the active journal.
//! Store 32-bit offsets in shards and expand one shard at a time for exact
//! pair comparison. Sampling happens *after* verifying global uniqueness.
use super::super::{
    HEADER, MAGIC, MAX_ANCHORS, RECORD, VERSION, binary_id, current, read_all, sources,
};
use super::*;
use serde_json::{Value, json};
use std::time::Instant;
mod install;
pub(crate) use install::install;
#[cfg(test)]
mod tests;

const CENTRAL: &str = "0xd22595cd38f2e2ed";
const HELI: &str = "0x8d69c701181f6777";
const PED: &str = "0xdba16ef85233fb29";
const BANKS: [&str; 3] = [CENTRAL, HELI, PED];
const SHARDS: usize = 2048;
const MAX_HASHES: usize = 250_000_000;

#[derive(Default)]
struct Corpus {
    hashes: Vec<u64>,
    lines: Vec<Position>,
    groups: Vec<String>,
    names: BTreeMap<String, usize>,
}
struct Position {
    id: [u8; 12],
    group: usize,
    start: usize,
    end: usize,
    chosen: [u32; 4],
    n: usize,
}
impl Corpus {
    fn push(&mut self, group: &str, id: &str, hashes: impl Iterator<Item = u64>) -> Result<()> {
        let group = if let Some(&v) = self.names.get(group) {
            v
        } else {
            let v = self.names.len();
            self.groups.push(group.into());
            self.names.insert(group.to_owned(), v);
            v
        };
        let start = self.hashes.len();
        self.hashes.extend(hashes);
        let end = self.hashes.len();
        ensure!(
            end <= MAX_HASHES && self.lines.len() < MAX_ANCHORS,
            "Превышен размер подборки"
        );
        self.lines.push(Position {
            id: binary_id(id)?,
            group,
            start,
            end,
            chosen: [0; 4],
            n: 0,
        });
        Ok(())
    }
    fn ambient(&mut self, c: &Config, input: &Path) -> Result<usize> {
        // A handful of archive streams already have Studio IDs and possibly
        // takes. Index them only once, under their original identities.
        let mut named = BTreeMap::<String, BTreeSet<u32>>::new();
        for ((archive, selector), rows) in crate::lines(&c.index, &BTreeSet::new(), None, true)? {
            if archive == ARCHIVE {
                named
                    .entry(selector.to_ascii_lowercase())
                    .or_default()
                    .extend(rows.into_iter().map(|l| l.stream));
            }
        }
        let mut reused = 0;
        let archives = entries(c, ARCHIVE, None)?;
        let mut file = File::open(c.game.join(ARCHIVE))?;
        let mut rows = BufReader::new(File::open(input)?).lines();
        ensure!(rows.next().context("Нет карты audio.rpf")?? == MAP);
        let mut loaded = String::new();
        let mut files = BTreeMap::new();
        let mut buf = vec![];
        let mut last = None;
        let mut seen = BTreeSet::new();
        for line in rows {
            let line = line?;
            let selector = line.split('\t').nth(2).context("Нет селектора")?;
            if !selector
                .split_once('/')
                .is_some_and(|(bank, _)| BANKS.contains(&bank))
            {
                continue;
            }
            let r = row(&line)?;
            if named
                .get(selector)
                .is_some_and(|streams| streams.contains(&r.stream))
            {
                reused += 1;
                continue;
            }
            if loaded != r.bank {
                ensure!(seen.insert(r.bank.to_owned()), "Нарушена группировка карты");
                let outer = archives.get(r.bank).context("Нет банка")?;
                outer.check(file.metadata()?.len(), "archive")?;
                files = entries(c, ARCHIVE, Some(r.bank))?;
                loaded = r.bank.to_owned();
                eprintln!(
                    "{} · обработано до банка {} строк",
                    r.bank,
                    self.lines.len()
                );
                last = None;
            }
            if last != Some(r.offset) {
                checked(&mut file, &mut buf, &r, &archives[r.bank], &files)?;
                last = Some(r.offset);
            }
            let entry = files.get(r.container).context("Нет контейнера")?;
            ensure!(
                entry.start + archives[r.bank].start == r.offset
                    && entry.real == r.size
                    && entry.real as usize == buf.len()
            );
            let bytes = awc::parse(&buf, r.stream, r.samples)?;
            self.push(
                r.bank,
                r.id,
                bytes.into_iter().map(|p| {
                    if p.len() < 16 {
                        0
                    } else {
                        u64::from_le_bytes(blake3::hash(p).as_bytes()[..8].try_into().unwrap())
                    }
                }),
            )?;
        }
        ensure!(seen.len() == BANKS.len(), "Нужна полная карта трёх банков");
        Ok(reused)
    }

    fn unique(&self) -> (Vec<bool>, usize) {
        let mut shards: Vec<Vec<u32>> = (0..SHARDS)
            .map(|_| Vec::with_capacity(self.hashes.len() / SHARDS + 1024))
            .collect();
        for line in &self.lines {
            for (p, w) in self.hashes[line.start..line.end].windows(2).enumerate() {
                if w[0] == 0 || w[1] == 0 || w[0] == w[1] {
                    continue;
                }
                let shard = (w[0].rotate_left(17) ^ w[1]) as usize & (SHARDS - 1);
                shards[shard].push((line.start + p + 1) as u32);
            }
        }
        let mut unique = vec![false; self.hashes.len()];
        let mut ambiguous = 0;
        let mut records = vec![];
        for offsets in shards {
            records.clear();
            records.extend(offsets.into_iter().map(|p| {
                let i = p as usize;
                (self.hashes[i - 1], self.hashes[i], p)
            }));
            records.sort_unstable();
            for chunk in records.chunk_by(|x, y| x.0 == y.0 && x.1 == y.1) {
                if let [(_, _, p)] = chunk {
                    unique[*p as usize] = true
                } else {
                    ambiguous += 1;
                }
            }
        }
        (unique, ambiguous)
    }

    fn finish(mut self, limit: usize) -> Result<(Vec<u8>, Value)> {
        ensure!(limit <= MAX_ANCHORS);
        let mut ids = self.lines.iter().map(|x| x.id).collect::<Vec<_>>();
        ids.sort_unstable();
        ensure!(
            ids.windows(2).all(|p| p[0] != p[1]),
            "Повтор id. Для --chase-index нужен сюжетный VOICE_INDEX без добавленных строк из ambient.tsv"
        );
        drop(ids);
        let (unique, ambiguous) = self.unique();
        let mut stats = vec![[0usize; 3]; self.groups.len()];
        let mut available = limit;
        let mut slots = vec![];
        for l in &mut self.lines {
            stats[l.group][0] += 1;
            slots.clear();
            slots.extend(
                unique[l.start..l.end]
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &ok)| ok.then_some(i)),
            );
            if slots.is_empty() {
                continue;
            }
            stats[l.group][1] += 1;
            let ambient = BANKS.contains(&self.groups[l.group].as_str());
            let k = slots.len().min(if ambient { 2 } else { 4 });
            for i in 0..k {
                l.chosen[i] = slots[i * (slots.len() - 1) / (k - 1).max(1)] as u32;
            }
            l.n = if ambient { 1 } else { k };
            available = available
                .checked_sub(l.n)
                .context("Слишком много обязательных пар")?;
        }
        drop(unique);
        // Give every identified line one anchor. Spend the rest on a second
        // spread-out anchor for pedestrians first, then airborne and dispatch.
        for bank in [PED, HELI, CENTRAL] {
            let Some(&group) = self.names.get(bank) else {
                continue;
            };
            let count = self
                .lines
                .iter()
                .filter(|l| l.group == group && l.chosen[1] != 0)
                .count();
            let quota = available.min(count);
            let mut cursor = 0;
            for l in self
                .lines
                .iter_mut()
                .filter(|l| l.group == group && l.chosen[1] != 0)
            {
                cursor += quota;
                if cursor >= count {
                    cursor -= count;
                    l.n = 2;
                    available -= 1;
                }
            }
        }
        let mut records = Vec::with_capacity(limit - available);
        for l in &self.lines {
            stats[l.group][2] += l.n;
            for &p in &l.chosen[..l.n] {
                let i = l.start + p as usize;
                records.push((self.hashes[i - 1], self.hashes[i], l.id, p));
            }
        }
        drop(self.hashes);
        ensure!(!records.is_empty() && records.len() <= MAX_ANCHORS);
        records.sort_unstable();
        ensure!(
            records
                .windows(2)
                .all(|x| (x[0].0, x[0].1) < (x[1].0, x[1].1))
        );
        let covered = stats.iter().map(|x| x[1]).sum::<usize>();
        let mut bytes = Vec::with_capacity(HEADER + RECORD * records.len());
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&(covered as u32).to_le_bytes());
        bytes.extend_from_slice(&(records.len() as u32).to_le_bytes());
        bytes.resize(HEADER, 0);
        for (a, b, id, p) in &records {
            bytes.extend_from_slice(&a.to_le_bytes());
            bytes.extend_from_slice(&b.to_le_bytes());
            bytes.extend_from_slice(id);
            bytes.extend_from_slice(&p.to_le_bytes());
        }
        let hash = blake3::hash(&bytes[HEADER..]);
        bytes[16..HEADER].copy_from_slice(hash.as_bytes());
        let make = |x: [usize; 3]| json!({"eligible":x[0],"covered":x[1],"anchors":x[2]});
        let mut totals = [[0usize; 3]; 2];
        let mut groups = vec![];
        for (name, values) in self.groups.iter().zip(stats) {
            let mut v = make(values);
            v["group"] = json!(name);
            groups.push(v);
            let total = &mut totals[usize::from(BANKS.contains(&name.as_str()))];
            for (t, n) in total.iter_mut().zip(values) {
                *t += n
            }
        }
        let report = json!({"version":VERSION,"hash":hash.to_hex().as_str(),"eligible":self.lines.len(),"covered":covered,"anchors":records.len(),"ambiguous":ambiguous,"errors":0,"story":make(totals[0]),"ambient":make(totals[1]),"groups":groups});
        Ok((bytes, report))
    }
}
pub(crate) fn build(c: &Config) -> Result<()> {
    let start = Instant::now();
    let dir = subdir(&subdir(&c.studio, "chase")?, "index")?;
    let _build = super::super::build_lock(&dir)?;
    let cache = subdir(&dir, "story-cache")?;
    let stamp = sources(c)?;
    let input = dir.join("ambient-map.tsv");
    let before = input.metadata()?.modified()?;
    let mut corpus = Corpus::default();
    corpus.hashes.try_reserve_exact(MAX_HASHES)?;
    for (line, stream) in read_all(c, &cache, &stamp)? {
        ensure!(stream.error.is_none(), "Проверь {}", line.id);
        corpus.push(&line.group, &line.id, stream.hashes.into_iter())?;
    }
    let reused = corpus.ambient(c, &input)?;
    eprintln!(
        "{} строк · {} пакетов · проверяю все пары",
        corpus.lines.len(),
        corpus.hashes.len()
    );
    let (bytes, mut report) = corpus.finish(MAX_ANCHORS)?;
    report["reused_story_ids"] = json!(reused);
    ensure!(
        input.metadata()?.modified()? == before && sources(c)? == stamp,
        "Во время сборки изменились источники"
    );
    report["sources"] = stamp.clone();
    report["elapsed_ms"] = json!(start.elapsed().as_millis());
    let index = dir.join("global-v1.bin");
    let path = dir.join("global-v1.json");
    atomic(&index, &bytes)?;
    atomic(&path, &serde_json::to_vec_pretty(&report)?)?;
    current(&index, &path, &stamp)?;
    eprintln!(
        "Сюжет {} · прочие {} · {} мс",
        report["story"], report["ambient"], report["elapsed_ms"]
    );
    Ok(())
}
