//! Discover unlabelled mono Opus in audio.rpf. A stream hash on its own
//! is not a key: both enclosing RPF selectors also enter the Studio id.
use super::{
    Config,
    archive::{Entry, entries},
    atomic, subdir,
};
use crate::awc::{self, read, word};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs::File,
    io::{Read, Seek, SeekFrom},
};
use std::{
    io::{BufRead, BufReader},
    path::Path,
};

const ARCHIVE: &str = "audio.rpf";
const TSV: &str = "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k";
const MAP: &str = "id\tarchive\tselector\tstream\tsamples48k\toffset\tsize\tstreams\tname32";
const MAX_AWC: u64 = 256 * 1024 * 1024;
const MAX_SAMPLES: u32 = 180 * 48000;
const PREFIX: u64 = 8192;
pub(crate) mod chase;
pub(crate) mod dedup;

fn valid(s: &str) -> bool {
    s.len() == 18
        && s.starts_with("0x")
        && s[2..]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn key(bank: &str, container: &str, stream: u32, samples: u32) -> (String, String, String) {
    let b = &bank[2..];
    let c = &container[2..];
    let wave = format!("AMBIENT_{b}AU_{c}_{stream:08X}");
    let label = format!("AMBIENT_{b}_{c}_{stream:08X}");
    let id = blake3::hash(
        format!("{wave}\n{stream:08X}\n{label}\n{ARCHIVE}\n{bank}/{container}\n{samples}\nsingle")
            .as_bytes(),
    )
    .to_hex()[..24]
        .to_owned();
    (id, wave, label)
}

fn extend(f: &mut File, buf: &mut Vec<u8>, n: usize) -> Result<()> {
    let have = buf.len();
    if n > have {
        buf.resize(n, 0);
        f.read_exact(&mut buf[have..])?;
    }
    Ok(())
}
type Probe = (usize, Vec<(u32, u32)>, usize);
/// Read just the ADAT directory of non-mono assets. For mono candidates
/// validate the actual packet layout before offering rows to the Studio.
fn probe(f: &mut File, buf: &mut Vec<u8>, start: u64, size: u64) -> Result<Probe> {
    f.seek(SeekFrom::Start(start))?;
    buf.clear();
    extend(f, buf, size.min(PREFIX) as usize)?;
    if !buf.starts_with(b"ADAT\x01\0") {
        return Ok((0, vec![], 0));
    }
    let flags = u16::from_le_bytes(read(buf, 6)?);
    let count = word(buf, 8)? as usize;
    if count == 0 {
        return Ok((0, vec![], 0));
    }
    ensure!((1..=4096).contains(&count));
    if flags & 4 != 0 {
        return Ok((count, vec![], 0));
    }
    let mut at = 16;
    if flags & 1 != 0 {
        at += count * 2;
        if flags & 32 != 0 {
            at += 4 * (count + 1 + usize::from((flags >> 6) & 1));
        }
    }
    let heads = at;
    at += 4 * count;
    let end = word(buf, 12)? as usize;
    ensure!(end >= at && end <= size as usize && end <= 512 * 1024);
    extend(f, buf, end)?;
    let mut formats = vec![];
    for i in 0..count {
        let h = word(buf, heads + 4 * i)?;
        for _ in 0..(h >> 29) {
            let t = u64::from_le_bytes(read(buf, at)?);
            at += 8;
            ensure!(at <= end);
            if t >> 56 == 0x76 && (t >> 28) & 0xff_fffff == 32 {
                let p = (t & 0xff_fffff) as usize;
                ensure!(p + 32 <= size as usize);
                formats.push((h & 0x1fff_ffff, p));
            }
        }
    }
    if formats.is_empty() {
        return Ok((count, vec![], 0));
    }
    ensure!(size <= MAX_AWC);
    extend(f, buf, size as usize)?;
    let mut rows = vec![];
    let mut bad = 0;
    for (stream, p) in formats {
        let samples = word(buf, p)?;
        if buf[p + 28] != 11 || buf[p + 29] != 1 || !(1..=MAX_SAMPLES).contains(&samples) {
            continue;
        }
        match awc::parse(buf, stream, samples) {
            Ok(_) => rows.push((stream, samples)),
            Err(error) => {
                if bad == 0 {
                    eprintln!("AWC {start} · {stream:08X} · {error}");
                }
                bad += 1
            }
        }
    }
    Ok((count, rows, bad))
}

#[derive(Default)]
struct Export {
    tsv: String,
    map: String,
    report: String,
}
impl Export {
    fn bank(
        &mut self,
        c: &Config,
        f: &mut File,
        bank: &str,
        outer: &Entry,
        buf: &mut Vec<u8>,
    ) -> Result<()> {
        ensure!(valid(bank));
        outer.check(f.metadata()?.len(), "archive")?;
        let index = entries(c, ARCHIVE, Some(bank))?;
        let mut files = index.iter().collect::<Vec<_>>();
        files.sort_by_key(|(_, entry)| entry.start);
        let (mut count, mut containers, mut short, mut mid, mut total, mut skipped, mut errors) =
            (0, 0, 0, 0, 0u64, 0, 0);
        for (container, entry) in files {
            ensure!(valid(container));
            if entry.check(outer.real, "file").is_err() {
                skipped += 1;
                continue;
            }
            let start = outer.start + entry.start;
            let (n, rows, bad) = match probe(f, buf, start, entry.real) {
                Ok(result) => result,
                Err(e) => {
                    if errors < 2 {
                        eprintln!("{bank}/{container} · {e:#}");
                    }
                    errors += 1;
                    continue;
                }
            };
            errors += bad;
            if rows.is_empty() {
                skipped += 1;
                continue;
            }
            containers += 1;
            let name = entry.name32.as_deref().unwrap_or("");
            ensure!(
                name.is_empty()
                    || (name.len() == 10
                        && name.starts_with("0x")
                        && name[2..].bytes().all(|x| x.is_ascii_hexdigit()))
            );
            for (s, samples) in rows {
                let (id, wave, label) = key(bank, container, s, samples);
                writeln!(
                    self.tsv,
                    "single\t{wave}\t{s:08X}\t{label}\t\t\t\t{ARCHIVE}\taudio/sfx/{bank}\t{container}.awc\t{bank}/{container}\t{n}\tOpus-mono\t{samples}"
                )?;
                writeln!(
                    self.map,
                    "{id}\t{ARCHIVE}\t{bank}/{container}\t{s:08X}\t{samples}\t{start}\t{}\t{n}\t{name}",
                    entry.real
                )?;
                count += 1;
                short += usize::from(samples < 48000);
                mid += usize::from((48000..=6 * 48000).contains(&samples));
                total += u64::from(samples);
            }
        }
        let seconds = total / 48000;
        let summary = format!(
            "{bank}\t{}\t{containers}\t{count}\t{short}\t{mid}\t{seconds}\t{skipped}\t{errors}",
            index.len()
        );
        writeln!(self.report, "{summary}")?;
        if count > 0 || errors > 0 {
            eprintln!("{summary}");
        }
        Ok(())
    }
}

pub(crate) fn scan(c: &Config, mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut selected = BTreeSet::new();
    while let Some(flag) = args.next() {
        ensure!(flag == "--bank", "Ожидался --bank 0x<16 hex>");
        let h = args.next().context("Укажи банк")?.to_ascii_lowercase();
        ensure!(valid(&h), "Некорректный банк");
        selected.insert(h);
    }
    let dir = subdir(&subdir(&c.studio, "chase")?, "index")?;
    let mut f = File::open(c.game.join(ARCHIVE))?;
    let index = entries(c, ARCHIVE, None)?;
    ensure!(
        selected.iter().all(|b| index.contains_key(b)),
        "Банк не найден"
    );
    let mut out = Export {
        tsv: format!("{TSV}\n"),
        map: format!("{MAP}\n"),
        report: "bank\tfiles\tcontainers\tmono\tlt1\tone_to_six\tseconds\tskipped\terrors\n".into(),
    };
    let mut buf = Vec::new();
    let mut banks = index
        .iter()
        .filter(|(b, _)| selected.is_empty() || selected.contains(*b))
        .collect::<Vec<_>>();
    banks.sort_by_key(|(_, e)| e.start);
    for (h, outer) in banks {
        out.bank(c, &mut f, h, outer, &mut buf)?;
    }
    let stem = if selected.is_empty() {
        "ambient"
    } else {
        "filtered"
    };
    atomic(&dir.join(format!("{stem}.tsv")), out.tsv.as_bytes())?;
    atomic(&dir.join(format!("{stem}-map.tsv")), out.map.as_bytes())?;
    atomic(
        &dir.join(format!("{stem}-banks.tsv")),
        out.report.as_bytes(),
    )?;
    eprintln!("{} · {} потоков", stem, out.map.lines().count() - 1);
    Ok(())
}

struct Row<'a> {
    id: &'a str,
    bank: &'a str,
    container: &'a str,
    stream: u32,
    samples: u32,
    offset: u64,
    size: u64,
    count: usize,
}
fn row(s: &str) -> Result<Row<'_>> {
    let f = s.split('\t').collect::<Vec<_>>();
    ensure!(
        f.len() == 9 && f[1] == ARCHIVE,
        "Нужна строка ambient-map.tsv"
    );
    let (bank, container) = f[2].split_once('/').context("Неверный селектор")?;
    ensure!(
        valid(bank)
            && valid(container)
            && f[3].len() == 8
            && f[3].bytes().all(|b| b.is_ascii_hexdigit())
    );
    let stream = u32::from_str_radix(f[3], 16)?;
    let samples = f[4].parse()?;
    ensure!(
        (1..=MAX_SAMPLES).contains(&samples) && key(bank, container, stream, samples).0 == f[0],
        "Не совпал идентификатор {}",
        f[0]
    );
    Ok(Row {
        id: f[0],
        bank,
        container,
        stream,
        samples,
        offset: f[5].parse()?,
        size: f[6].parse()?,
        count: f[7].parse()?,
    })
}
fn checked<'a>(
    f: &mut File,
    buf: &'a mut Vec<u8>,
    r: &Row,
    outer: &Entry,
    files: &BTreeMap<String, Entry>,
) -> Result<&'a [u8]> {
    let entry = files.get(r.container).context("Не найден AWC")?;
    entry.check(outer.real, "file")?;
    ensure!(
        entry.start + outer.start == r.offset && entry.real == r.size && entry.real <= MAX_AWC,
        "Изменился архив"
    );
    f.seek(SeekFrom::Start(r.offset))?;
    buf.clear();
    extend(f, buf, entry.real as usize)?;
    ensure!(word(buf, 8)? as usize == r.count);
    Ok(buf)
}
/// An externally filtered subset must never be treated as an arbitrary byte range.
/// Validate the complete selection before materializing any routes.
pub(crate) fn trace(c: &Config, path: &Path) -> Result<()> {
    let f = File::open(path)?;
    ensure!(
        f.metadata()?.len() <= (2 << 20),
        "Разбей подборку на группы до 2048 строк"
    );
    let mut input = BufReader::new(f).lines();
    ensure!(
        input
            .next()
            .context("Пустая подборка")??
            .trim_start_matches('\u{feff}')
            == MAP,
        "Нужен заголовок ambient-map.tsv"
    );
    let lines = input.collect::<std::io::Result<Vec<_>>>()?;
    ensure!(
        (1..=2048).contains(&lines.len()),
        "Нужно от 1 до 2048 записей"
    );
    let mut ids = BTreeSet::new();
    let mut groups = BTreeMap::new();
    let mut frames = 0u64;
    for text in &lines {
        let r = row(text)?;
        ensure!(ids.insert(r.id.to_owned()), "Повтор id");
        frames += u64::from(r.samples) / u64::from(awc::FRAME) + 2;
        groups
            .entry(r.bank)
            .or_insert_with(BTreeMap::new)
            .entry(r.container)
            .or_insert_with(Vec::new)
            .push(r);
    }
    ensure!(
        frames <= 300_000 && fs2::available_space(&c.out)? > frames * 8192 + (512 << 20),
        "Недостаточно места или слишком большая подборка"
    );
    let mut file = File::open(c.game.join(ARCHIVE))?;
    let archives = entries(c, ARCHIVE, None)?;
    let mut buf = vec![];
    let mut outputs = vec![];
    let mut n = 0;
    for (bank, group) in groups {
        let outer = archives.get(bank).context("Нет банка")?;
        outer.check(file.metadata()?.len(), "archive")?;
        let index = entries(c, ARCHIVE, Some(bank))?;
        for rows in group.into_values() {
            let bytes = checked(&mut file, &mut buf, &rows[0], outer, &index)?;
            for r in &rows {
                ensure!(
                    (r.offset, r.size, r.count) == (rows[0].offset, rows[0].size, rows[0].count)
                );
                let packets = awc::parse(bytes, r.stream, r.samples)?;
                n += packets.len();
                ensure!(
                    n <= 300_000 && packets.len() <= 12_000,
                    "Слишком много пакетов"
                );
                outputs.push((
                    awc::Record::from_packets(r.id, r.samples, &packets),
                    packets.into_iter().map(<[u8]>::to_vec).collect::<Vec<_>>(),
                ));
            }
        }
    }
    let folder = subdir(&c.out, "trace")?;
    for (route, packets) in outputs {
        let dir = subdir(&folder, &route.id)?;
        for (i, p) in packets.iter().enumerate() {
            crate::write_once(&dir.join(format!("{i}.opus")), p)?;
        }
        crate::write_once(
            &c.out.join(format!("{}.json", route.id)),
            &serde_json::to_vec(&route)?,
        )?;
    }
    let records = crate::load_traces(&c.out, &ids)?;
    eprintln!("Проверено {} маршрутов, {} пакетов Opus", records.len(), n);
    Ok(())
}

#[cfg(test)]
mod tests;
