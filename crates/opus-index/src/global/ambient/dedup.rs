//! Offline byte-exact Opus fingerprints. Never use a global pair, a text
//! label, the stream number, or an edge-trimmed candidate as proof of identity.
use super::super::{ARCHIVES, sources};
use super::*;
use serde::{Deserialize, Serialize};
use std::{fs, io::Write as _, path::PathBuf, time::Instant};
mod audit;
mod fragments;
#[cfg(test)]
mod tests;
mod voices;

const HEADER: &str = "id\thash\ttrim\tsamples\tskip\tpackets\thead\ttail\tsignal\n";
const VERSION: &str = "opus-dedup-1";
const INTERVAL: usize = 20000;

// Exact conventional 20 ms mono Opus silence. Never strip arbitrary small
// packets or repeated speech, nor remove any internal pause.
fn empty(packet: &&[u8]) -> bool {
    *packet == [0xf8, 0xff, 0xfe]
}
fn fingerprint(
    line: &mut String,
    id: &str,
    samples: u32,
    packets: &[&[u8]],
    scratch: &mut Vec<u8>,
) -> Result<()> {
    ensure!(!packets.is_empty());
    let head = packets.iter().take_while(|p| empty(p)).count();
    let tail = packets[head..]
        .iter()
        .rev()
        .take_while(|p| empty(p))
        .count();
    let mut first = None;
    let mut signal = false;
    scratch.clear();
    scratch.extend(b"VOPUS001");
    scratch.extend(samples.to_le_bytes());
    scratch.extend(awc::SKIP.to_le_bytes());
    scratch.extend(awc::FRAME.to_le_bytes());
    let start = scratch.len();
    for &p in packets {
        scratch.extend(u16::try_from(p.len())?.to_le_bytes());
        scratch.extend_from_slice(p);
        if p.len() >= 16 {
            if let Some(prev) = first {
                signal |= prev != p;
            } else {
                first = Some(p);
            }
        }
    }
    let digest = blake3::hash(scratch).to_hex();
    let trimmed =
        signal.then(|| blake3::hash(&scratch[start + head * 5..scratch.len() - tail * 5]).to_hex());
    writeln!(
        line,
        "{id}\t{digest}\t{}\t{samples}\t{}\t{}\t{head}\t{tail}\t{}",
        trimmed.as_deref().unwrap_or(""),
        awc::SKIP,
        packets.len(),
        u8::from(signal)
    )?;
    Ok(())
}
fn digest(path: &Path) -> Result<String> {
    Ok(blake3::Hasher::new()
        .update_reader(File::open(path)?)?
        .finalize()
        .to_string())
}
// A concurrent Windows reader may open an otherwise valid checkpoint without
// FILE_SHARE_DELETE. Retry the rename of the same complete, flushed file.
fn checkpoint(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("Нет рабочего каталога")?)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    for delay in [10, 25, 50, 100, 200, 400, 800, 0] {
        match tmp.persist(path) {
            Ok(_) => return Ok(()),
            Err(error) if delay > 0 && matches!(error.error.raw_os_error(), Some(5 | 32 | 33)) => {
                tmp = error.file;
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            Err(error) => return Err(error.into()),
        }
    }
    unreachable!()
}
fn report(path: &Path, bytes: &[u8]) -> Result<()> {
    if path.try_exists()? {
        ensure!(
            path.canonicalize()? == path
                && path.metadata()?.len() == bytes.len() as u64
                && fs::read(path)? == bytes,
            "Результат отличается, выбери новый каталог"
        );
        eprintln!("Отчёт повторно подтверждён · {}", blake3::hash(bytes));
        return Ok(());
    }
    let mut stage =
        tempfile::NamedTempFile::new_in(path.parent().context("Нет рабочего каталога")?)?;
    stage.write_all(bytes)?;
    stage.as_file().sync_all()?;
    stage.persist_noclobber(path)?;
    Ok(())
}
fn signature(c: &Config, kind: &str) -> Result<String> {
    let map = match kind {
        "main" => c.index.clone(),
        "ambient" => c.studio.join("chase/index/ambient-map.tsv"),
        _ => anyhow::bail!("Нужен основной или фоновый каталог"),
    };
    Ok(blake3::hash(&serde_json::to_vec(&(
        VERSION,
        kind,
        sources(c)?,
        digest(&map)?,
    ))?)
    .to_string())
}
#[derive(Serialize, Deserialize)]
struct Progress {
    source: String,
    rows: usize,
    bytes: u64,
    hash: String,
    done: bool,
}
struct Output {
    prefix: PathBuf,
    progress: Progress,
    file: File,
    hasher: blake3::Hasher,
    lines: String,
    scratch: Vec<u8>,
    started: Instant,
    read: usize,
    initial: usize,
}
impl Output {
    fn open(prefix: PathBuf, source: String) -> Result<Option<Self>> {
        let meta = prefix.with_extension("progress.json");
        let dest = prefix.with_extension("tsv");
        let temp = prefix.with_extension("part");
        let progress = if meta.try_exists()? {
            ensure!(meta.canonicalize()? == meta && meta.metadata()?.len() < 4096);
            let p: Progress = serde_json::from_slice(&fs::read(&meta)?)?;
            ensure!(
                p.source == source,
                "Изменился исходный архив или каталог. Выбери новый каталог прогона."
            );
            p
        } else {
            ensure!(
                !temp.try_exists()? && !dest.try_exists()?,
                "Неизвестный результат"
            );
            let p = Progress {
                source,
                rows: 0,
                bytes: 0,
                hash: blake3::hash(&[]).to_string(),
                done: false,
            };
            checkpoint(&meta, &serde_json::to_vec(&p)?)?;
            p
        };
        if progress.done {
            if !dest.try_exists()? {
                ensure!(temp.canonicalize()? == temp && digest(&temp)? == progress.hash);
                fs::rename(&temp, &dest)?;
            }
            ensure!(dest.canonicalize()? == dest && digest(&dest)? == progress.hash);
            eprintln!("Готово ранее · {} строк · {}", progress.rows, progress.hash);
            return Ok(None);
        }
        ensure!(!dest.try_exists()?);
        let mut file = if temp.try_exists()? {
            ensure!(temp.canonicalize()? == temp && temp.metadata()?.len() >= progress.bytes);
            File::options().read(true).write(true).open(&temp)?
        } else {
            ensure!(progress.bytes == 0);
            File::options()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&temp)?
        };
        let mut hasher = blake3::Hasher::new();
        hasher.update_reader((&mut file).take(progress.bytes))?;
        ensure!(
            hasher.finalize().to_string() == progress.hash,
            "Повреждён незавершённый TSV"
        );
        let mut lines = String::with_capacity(INTERVAL * 200);
        if progress.bytes == 0 {
            lines.push_str(HEADER);
        }
        let initial = progress.rows;
        if initial > 0 {
            eprintln!("Возобновление после {initial} строк");
        }
        Ok(Some(Self {
            prefix,
            progress,
            file,
            hasher,
            lines,
            scratch: Vec::new(),
            started: Instant::now(),
            read: 0,
            initial,
        }))
    }
    fn flush(&mut self, done: bool) -> Result<()> {
        let bytes = self.lines.as_bytes();
        self.file.write_all(bytes)?;
        self.hasher.update(bytes);
        self.progress.bytes += bytes.len() as u64;
        // Only the uncommitted tail of our own interrupted part may remain.
        self.file.set_len(self.progress.bytes)?;
        self.file.sync_data()?;
        self.progress.rows = self.read;
        self.progress.done = done;
        self.progress.hash = self.hasher.finalize().to_string();
        checkpoint(
            &self.prefix.with_extension("progress.json"),
            &serde_json::to_vec_pretty(&self.progress)?,
        )?;
        self.lines.clear();
        eprintln!(
            "{} · {} строк, {:.1} с · {:.0} строк/с",
            self.prefix.file_name().unwrap().to_string_lossy(),
            self.read,
            self.started.elapsed().as_secs_f64(),
            (self.read - self.initial) as f64 / self.started.elapsed().as_secs_f64()
        );
        Ok(())
    }
    fn emit(&mut self, buf: &[u8], id: &str, stream: u32, samples: u32) -> Result<()> {
        let packets = awc::parse(buf, stream, samples).with_context(|| format!("Проверь {id}"))?;
        fingerprint(&mut self.lines, id, samples, &packets, &mut self.scratch)?;
        self.read += 1;
        if self.read.is_multiple_of(INTERVAL) {
            self.flush(false)?;
        }
        Ok(())
    }
    fn skip(&mut self) -> bool {
        if self.read < self.initial {
            self.read += 1;
            true
        } else {
            false
        }
    }
    fn finish(mut self) -> Result<()> {
        ensure!(self.read > 0 && self.read >= self.initial);
        self.flush(true)?;
        drop(self.file);
        let temp = self.prefix.with_extension("part");
        let dest = self.prefix.with_extension("tsv");
        ensure!(!dest.try_exists()? && digest(&temp)? == self.progress.hash);
        fs::rename(temp, dest)?;
        eprintln!("BLAKE3 {}", self.progress.hash);
        Ok(())
    }
}
fn ambient(c: &Config, out: &mut Output) -> Result<()> {
    let mut input =
        BufReader::new(File::open(c.studio.join("chase/index/ambient-map.tsv"))?).lines();
    ensure!(input.next().context("Нет карты")?? == MAP);
    let mut file = File::open(c.game.join(ARCHIVE))?;
    let banks = entries(c, ARCHIVE, None)?;
    let mut selected = String::new();
    let mut files = BTreeMap::new();
    let mut buf = Vec::new();
    let mut last = None;
    for line in input {
        let line = line?;
        if out.skip() {
            continue;
        }
        let r = row(&line)?;
        let outer = banks.get(r.bank).context("Нет банка")?;
        if selected != r.bank {
            outer.check(file.metadata()?.len(), "archive")?;
            files = entries(c, ARCHIVE, Some(r.bank))?;
            selected = r.bank.to_owned();
            last = None;
        }
        let selector = u64::from_str_radix(&r.container[2..], 16)?;
        if last != Some((r.offset, selector, r.size, r.count)) {
            checked(&mut file, &mut buf, &r, outer, &files)?;
            last = Some((r.offset, selector, r.size, r.count));
        }
        out.emit(&buf, r.id, r.stream, r.samples)?;
    }
    Ok(())
}
fn main_catalog(c: &Config, out: &mut Output) -> Result<()> {
    out.read = out.initial;
    visit_main(c, &BTreeSet::new(), out.initial, |r, buf| {
        out.emit(buf, &r.id, r.stream, r.samples)
    })
}
fn visit_main(
    c: &Config,
    ids: &BTreeSet<String>,
    mut skip: usize,
    mut visit: impl FnMut(&crate::Line, &[u8]) -> Result<()>,
) -> Result<()> {
    let mut groups = BTreeMap::<(String, String), Vec<_>>::new();
    for ((archive, selector), rows) in crate::lines(&c.index, ids, None, ids.is_empty())? {
        let (bank, entry) = selector.split_once('/').context("Нет селектора")?;
        groups
            .entry((archive, bank.to_ascii_lowercase()))
            .or_default()
            .push((entry.to_ascii_lowercase(), rows));
    }
    let mut buf = Vec::new();
    for archive in ARCHIVES {
        let banks = entries(c, archive, None)?;
        let mut file = File::open(c.game.join(archive))?;
        let mut selected = groups
            .iter()
            .filter(|((name, _), _)| name == archive)
            .collect::<Vec<_>>();
        selected.sort_by_key(|((_, bank), _)| banks.get(bank).map(|v| v.start));
        for ((_, bank), items) in selected {
            let outer = banks.get(bank).context("Нет банка")?;
            outer.check(file.metadata()?.len(), "archive")?;
            let files = entries(c, archive, Some(bank))?;
            let mut queue = vec![];
            for (key, rows) in items {
                let entry = files.get(key).context("Нет контейнера")?;
                entry.check(outer.real, "file")?;
                ensure!(entry.real <= MAX_AWC);
                queue.push((outer.start + entry.start, entry.real as usize, rows));
            }
            queue.sort_by_key(|q| q.0);
            for (offset, n, rows) in queue {
                let mut loaded = false;
                for r in rows {
                    if skip > 0 {
                        skip -= 1;
                        continue;
                    }
                    if !loaded {
                        file.seek(SeekFrom::Start(offset))?;
                        buf.resize(n, 0);
                        file.read_exact(&mut buf)?;
                        loaded = true;
                    }
                    visit(r, &buf)?;
                }
            }
        }
    }
    ensure!(skip == 0, "Неверная позиция возобновления");
    Ok(())
}
pub(crate) fn scan(c: &Config, run: &str, kind: &str) -> Result<()> {
    ensure!(
        run.starts_with("voice-dedup-")
            && run.len() <= 64
            && run
                .bytes()
                .all(|v| v.is_ascii_lowercase() || v.is_ascii_digit() || matches!(v, b'-' | b'_'))
    );
    let bench = c
        .studio
        .parent()
        .context("Нет каталога замеров")?
        .canonicalize()?;
    let dir = subdir(&bench, run)?;
    if kind == "voices" {
        return voices::run(c, &dir);
    }
    if kind == "all" {
        for stage in ["main", "ambient", "fragments", "verify"] {
            scan(c, run, stage)?;
        }
        return Ok(());
    }
    if kind == "fragments" {
        return fragments::scan(c, &dir);
    }
    if kind == "verify" {
        return audit::check(c, &dir);
    }
    let source = signature(c, kind)?;
    let prefix = dir.join(format!("audio-{kind}"));
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(prefix.with_extension("lock"))?;
    lock.try_lock().context("Уже идёт обработка")?;
    let Some(mut out) = Output::open(prefix, source)? else {
        return Ok(());
    };
    match kind {
        "ambient" => ambient(c, &mut out)?,
        "main" => main_catalog(c, &mut out)?,
        _ => unreachable!(),
    }
    ensure!(
        out.progress.source == signature(c, kind)?,
        "Источники изменились"
    );
    out.finish()
}
