//! Offline all-dialogue index. Never touches the replacement manifest.
pub(crate) mod ambient;
mod archive;
use crate::{Config, Line, lines, subdir};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
    thread,
    time::{Instant, UNIX_EPOCH},
};

const MAGIC: &[u8; 8] = b"VSGLOB01";
const VERSION: u32 = 1;
const ARCHIVES: [&str; 2] = ["audio.rpf", "pack/story000/story000.rpf"];
const MAX_ANCHORS: usize = 2_000_000;
const HEADER: usize = 48;
const RECORD: usize = 32;

struct Stream {
    hashes: Vec<u64>,
    error: Option<String>,
}

fn binary_id(s: &str) -> Result<[u8; 12]> {
    ensure!(s.len() == 24 && s.is_ascii());
    let mut id = [0; 12];
    for (i, b) in id.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)?;
    }
    Ok(id)
}

fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("Нет рабочего каталога")?)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

fn sources(c: &Config) -> Result<Value> {
    let mut values = BTreeMap::new();
    for (name, path) in std::iter::once(("voices.tsv", c.index.clone()))
        .chain(ARCHIVES.map(|name| (name, c.game.join(name))))
    {
        let m = fs::metadata(&path).with_context(|| format!("Нет файла {name}"))?;
        ensure!(m.is_file() && m.len() > 0);
        let mtime = m.modified()?.duration_since(UNIX_EPOCH)?.as_nanos();
        values.insert(
            name,
            json!({"size": m.len(), "mtime_ns": mtime.to_string()}),
        );
    }
    Ok(json!(values))
}

fn current(index: &Path, report: &Path, stamp: &Value) -> Result<()> {
    validated(index, report, stamp).map(drop)
}

fn validated(index: &Path, report: &Path, stamp: &Value) -> Result<(Vec<u8>, Vec<u8>)> {
    ensure!(report.metadata()?.len() <= 32 * 1024 * 1024);
    let raw = fs::read(report)?;
    let r: Value = serde_json::from_slice(&raw)?;
    ensure!(r["version"] == VERSION && r["sources"] == *stamp);
    let anchors = r["anchors"].as_u64().context("Нет числа записей")?;
    ensure!(
        (1..=MAX_ANCHORS as u64).contains(&anchors)
            && index.metadata()?.len() == HEADER as u64 + RECORD as u64 * anchors
    );
    let bytes = fs::read(index)?;
    ensure!(bytes.len() == HEADER + RECORD * anchors as usize && &bytes[..8] == MAGIC);
    let covered = u32::from_le_bytes(bytes[8..12].try_into()?);
    ensure!(
        covered > 0
            && r["covered"] == covered
            && (covered as u64..=4 * covered as u64).contains(&anchors)
    );
    ensure!(u32::from_le_bytes(bytes[12..16].try_into()?) == anchors as u32);
    let digest = blake3::hash(&bytes[HEADER..]);
    ensure!(&bytes[16..HEADER] == digest.as_bytes() && r["hash"] == digest.to_hex().as_str());
    eprintln!("Глобальный индекс актуален · реплик {covered} · пар {anchors}");
    Ok((bytes, raw))
}

fn read_all(c: &Config, cache: &Path, stamp: &Value) -> Result<Vec<(Line, Stream)>> {
    let banks = lines(&c.index, &BTreeSet::new(), None, true)?;
    let mut plan = BTreeMap::<(String, String), archive::Files>::new();
    for ((archive, selector), rows) in banks {
        let (outer, entry) = selector.split_once('/').context("Неверный селектор")?;
        ensure!(
            plan.entry((archive, outer.to_ascii_lowercase()))
                .or_default()
                .insert(entry.to_ascii_lowercase(), rows)
                .is_none()
        );
    }
    let mut directories = BTreeMap::new();
    for archive in ARCHIVES {
        directories.insert(archive, archive::entries(c, archive, None)?);
    }
    let key = blake3::hash(&serde_json::to_vec(stamp)?).to_hex();
    let mut jobs = vec![];
    for ((archive, bank), files) in plan {
        let outer = directories
            .get(archive.as_str())
            .and_then(|d| d.get(&bank))
            .with_context(|| format!("Нет банка {bank} в {archive}"))?;
        let path = cache.join(format!("{key}-{bank}.bin"));
        jobs.push((archive, outer, files, path));
    }
    let mut rows = vec![];
    while !jobs.is_empty() {
        thread::scope(|scope| -> Result<()> {
            let mut handles = vec![];
            for (archive, outer, files, path) in jobs.drain(..jobs.len().min(3)) {
                handles.push(scope.spawn(move || -> Result<_> {
                    let streams = archive::collect(c, &archive, outer, &files, &path)?;
                    ensure!(streams.len() == files.values().map(Vec::len).sum::<usize>());
                    Ok(files.into_values().flatten().zip(streams))
                }));
            }
            for handle in handles {
                rows.extend(
                    handle
                        .join()
                        .map_err(|_| anyhow::anyhow!("Поток разбора банка прерван"))??,
                );
            }
            Ok(())
        })?;
    }
    Ok(rows)
}

#[derive(Default)]
struct Counts {
    eligible: usize,
    covered: usize,
    anchors: usize,
}

// Include *every* valid pair in collision detection before sampling.
// A repeated pair even in the middle of the same stream loses its position.
fn unique_positions(rows: &[(Line, Stream)]) -> Result<(Vec<Vec<u32>>, usize)> {
    let total: usize = rows.iter().map(|(_, s)| s.hashes.len()).sum();
    ensure!(
        total <= 50_000_000 && rows.len() <= MAX_ANCHORS,
        "Слишком большой каталог"
    );
    let mut pairs = Vec::with_capacity(total);
    for (i, (_, stream)) in rows.iter().enumerate() {
        for (p, w) in stream.hashes.windows(2).enumerate() {
            let (a, b) = (w[0], w[1]);
            if a != 0 && b != 0 && a != b {
                pairs.push((a, b, i as u32, p as u32 + 1));
            }
        }
    }
    pairs.sort_unstable();
    let mut positions = vec![vec![]; rows.len()];
    let mut ambiguous = 0;
    for group in pairs.chunk_by(|x, y| x.0 == y.0 && x.1 == y.1) {
        if let [(_, _, i, pos)] = group {
            positions[*i as usize].push(*pos);
        } else {
            ambiguous += 1;
        }
    }
    Ok((positions, ambiguous))
}

fn assemble(rows: &[(Line, Stream)]) -> Result<(Vec<u8>, Value)> {
    let (positions, ambiguous) = unique_positions(rows)?;
    let mut groups = BTreeMap::<&str, Counts>::new();
    let mut records = vec![];
    let mut covered = 0u32;
    let mut excluded = vec![];
    for ((line, stream), mut pos) in rows.iter().zip(positions) {
        let stats = groups.entry(&line.group).or_default();
        stats.eligible += 1;
        if pos.is_empty() {
            let reason = stream
                .error
                .as_deref()
                .unwrap_or("Нет уникальной пары пакетов");
            excluded.push(json!({"id": line.id, "reason": reason}));
            continue;
        }
        let id = binary_id(&line.id)?;
        pos.sort_unstable();
        let n = pos.len().min(4);
        for j in 0..n {
            let at = pos[j * (pos.len() - 1) / (n - 1).max(1)] as usize;
            records.push((stream.hashes[at - 1], stream.hashes[at], id, at as u32));
        }
        stats.covered += 1;
        stats.anchors += n;
        covered += 1;
    }
    ensure!(
        (1..=MAX_ANCHORS).contains(&records.len()),
        "Неверное число пар"
    );
    records.sort_unstable();
    let mut bytes = Vec::with_capacity(HEADER + RECORD * records.len());
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&covered.to_le_bytes());
    bytes.extend_from_slice(&(records.len() as u32).to_le_bytes());
    bytes.resize(HEADER, 0);
    for (a, b, id, pos) in &records {
        bytes.extend_from_slice(&a.to_le_bytes());
        bytes.extend_from_slice(&b.to_le_bytes());
        bytes.extend_from_slice(id);
        bytes.extend_from_slice(&pos.to_le_bytes());
    }
    let hash = blake3::hash(&bytes[HEADER..]);
    bytes[16..HEADER].copy_from_slice(hash.as_bytes());
    let groups = groups
        .into_iter()
        .map(|(group, s)| {
            json!({
                "group": group,
                "eligible": s.eligible,
                "covered": s.covered,
                "anchors": s.anchors,
            })
        })
        .collect::<Vec<_>>();
    let report = json!({
        "version": VERSION,
        "hash": hash.to_hex().as_str(),
        "eligible": rows.len(),
        "covered": covered,
        "anchors": records.len(),
        "ambiguous": ambiguous,
        "groups": groups,
        "excluded": excluded,
        "errors": rows.iter().filter(|(_,s)|s.error.is_some()).count(),
    });
    Ok((bytes, report))
}

fn build_lock(cache: &Path) -> Result<fs::File> {
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(cache.join("build.lock"))?;
    lock.try_lock()
        .context("Уже идёт сборка глобального индекса")?;
    Ok(lock)
}

pub(super) fn build(c: &Config, ensure_current: bool) -> Result<()> {
    let start = Instant::now();
    let cache = subdir(&c.out, "global-v1")?;
    let _lock = build_lock(&cache)?;
    let live = subdir(&c.studio, "live")?;
    let index = live.join("global-v1.bin");
    let report = live.join("global-v1.json");
    let stamp = sources(c)?;
    if ensure_current {
        if current(&index, &report, &stamp).is_ok() {
            return Ok(());
        }
        if report.metadata().is_ok_and(|m| m.len() <= 32 * 1024 * 1024)
            && let Ok(r) = serde_json::from_slice::<Value>(&fs::read(&report)?)
        {
            ensure!(
                !r["ambient"].is_object(),
                "Расширенный индекс устарел или повреждён. Повтори --ambient, --chase-index и --install-chase-index либо явно выбери --global для перехода к сюжетному индексу"
            );
        }
    }
    let rows = read_all(c, &cache, &stamp)?;
    eprintln!("Реплик {} · проверяем уникальность пар", rows.len());
    let (bytes, mut result) = assemble(&rows)?;
    ensure!(
        sources(c)? == stamp,
        "Во время сборки изменились файлы игры или каталог реплик"
    );
    result["sources"] = stamp;
    result["elapsed_ms"] = json!(start.elapsed().as_millis());
    let json = serde_json::to_vec_pretty(&result)?;
    atomic(&index, &bytes)?;
    atomic(&report, &json)?;
    eprintln!(
        "Покрыто {} из {} · пар {} · ошибок {} · {} мс",
        result["covered"],
        result["eligible"],
        result["anchors"],
        result["errors"],
        result["elapsed_ms"]
    );
    Ok(())
}

#[cfg(test)]
mod tests;
