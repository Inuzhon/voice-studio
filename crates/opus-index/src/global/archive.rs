//! OpenRage supplies the directory offsets. For uncompressed, unencrypted
//! nested RPFs the AWC bytes are directly readable from the top-level file.
//! Validate both spans before seeking, and never write to either archive.
use super::{Config, Line, Stream, atomic};
use crate::{awc, command, run};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

#[derive(Deserialize)]
pub(super) struct Entry {
    pub(super) hash: String,
    pub(super) start: u64,
    pub(super) real: u64,
    pub(super) name32: Option<String>,
    stored: u64,
    cipher: bool,
    kind: String,
}

impl Entry {
    pub(super) fn check(&self, len: u64, kind: &str) -> Result<()> {
        ensure!(
            !self.cipher
                && self.kind == kind
                && self.real > 0
                && self.stored >= self.real
                && self.stored - self.real < 16
                && self.start <= len
                && self.stored <= len - self.start,
            "Недопустимый диапазон, сжатие или шифрование {}",
            self.hash
        );
        Ok(())
    }
}

pub(super) fn entries(
    c: &Config,
    archive: &str,
    bank: Option<&str>,
) -> Result<BTreeMap<String, Entry>> {
    let mut cmd = command(&c.cli);
    cmd.args(["rpf9", "list"]).arg(c.game.join(archive));
    if let Some(name) = bank {
        cmd.arg(name);
    }
    cmd.arg("--json")
        .arg("--exe")
        .arg(c.game.join("game_scarlett_master.exe"));
    let rows: Vec<Entry> = serde_json::from_slice(&run(&mut cmd)?)?;
    let mut map = BTreeMap::new();
    for row in rows {
        ensure!(
            map.insert(row.hash.to_ascii_lowercase(), row).is_none(),
            "Повтор селектора в {archive}"
        );
    }
    Ok(map)
}

pub(super) type Files = BTreeMap<String, Vec<Line>>;
const CACHE_LIMIT: u64 = 384 * 1024 * 1024;
const MAX_PACKETS: usize = 120_000;

fn decode_cache(bytes: &[u8], files: &Files) -> Result<Vec<Stream>> {
    ensure!(bytes.len() >= 32);
    let (checksum, mut data) = bytes.split_at(32);
    ensure!(checksum == blake3::hash(data).as_bytes());
    let mut streams = vec![];
    for l in files.values().flatten() {
        ensure!(data.len() >= 16 && data[..12] == super::binary_id(&l.id)?);
        let count = u32::from_le_bytes(data[12..16].try_into()?) as usize;
        data = &data[16..];
        ensure!((1..=MAX_PACKETS).contains(&count) && data.len() >= count * 8);
        let hashes = data[..8 * count]
            .as_chunks::<8>()
            .0
            .iter()
            .map(|&a| u64::from_le_bytes(a))
            .collect();
        streams.push(Stream {
            hashes,
            error: None,
        });
        data = &data[8 * count..];
    }
    ensure!(data.is_empty());
    Ok(streams)
}

fn encode_cache(files: &Files, streams: &[Stream]) -> Result<Vec<u8>> {
    let mut bytes = vec![0; 32];
    for (line, stream) in files.values().flatten().zip(streams) {
        bytes.extend_from_slice(&super::binary_id(&line.id)?);
        bytes.extend_from_slice(&u32::try_from(stream.hashes.len())?.to_le_bytes());
        for h in &stream.hashes {
            bytes.extend_from_slice(&h.to_le_bytes());
        }
    }
    let digest = blake3::hash(&bytes[32..]);
    bytes[..32].copy_from_slice(digest.as_bytes());
    Ok(bytes)
}

fn fingerprint(bytes: &[u8], line: &Line) -> Result<Vec<u64>> {
    let packets = awc::parse(bytes, line.stream, line.samples)?;
    ensure!(
        (1..=MAX_PACKETS).contains(&packets.len()),
        "Неверное число пакетов"
    );
    Ok(packets
        .into_iter()
        .map(|p| {
            if p.len() < 16 {
                0
            } else {
                u64::from_le_bytes(blake3::hash(p).as_bytes()[..8].try_into().unwrap())
            }
        })
        .collect())
}

pub(super) fn collect(
    c: &Config,
    archive: &str,
    outer: &Entry,
    files: &Files,
    cache: &Path,
) -> Result<Vec<Stream>> {
    if cache.metadata().is_ok_and(|m| m.len() <= CACHE_LIMIT)
        && let Ok(data) = fs::read(cache)
        && let Ok(streams) = decode_cache(&data, files)
    {
        eprintln!("{} · из кэша {}", outer.hash, streams.len());
        return Ok(streams);
    }
    let mut file = fs::File::open(c.game.join(archive))?;
    outer.check(file.metadata()?.len(), "archive")?;
    let index = entries(c, archive, Some(&outer.hash))?;
    let mut by_offset = Vec::with_capacity(files.len());
    let mut count = 0;
    for (selector, lines) in files {
        let entry = index
            .get(selector)
            .with_context(|| format!("Нет AWC {selector}"))?;
        entry.check(outer.real, "file")?;
        ensure!(entry.real <= 256 * 1024 * 1024, "Слишком большой AWC");
        by_offset.push((entry.start, count, entry.real as usize, lines));
        count += lines.len();
    }
    by_offset.sort_unstable_by_key(|row| row.0);
    let mut streams: Vec<Option<Stream>> = (0..count).map(|_| None).collect();
    let mut buf = Vec::new();
    let mut failures = 0;
    for (at, base, size, lines) in by_offset {
        buf.resize(size, 0);
        file.seek(SeekFrom::Start(outer.start + at))?;
        file.read_exact(&mut buf)?;
        ensure!(
            buf.starts_with(b"ADAT"),
            "Не найден заголовок AWC {} по смещению {at}",
            outer.hash
        );
        for (i, line) in lines.iter().enumerate() {
            let stream = match fingerprint(&buf, line) {
                Ok(hashes) => Stream {
                    hashes,
                    error: None,
                },
                Err(e) => {
                    failures += 1;
                    if failures <= 3 {
                        eprintln!("{} · {} · {e:#}", outer.hash, line.id);
                    }
                    Stream {
                        hashes: vec![],
                        error: Some(e.to_string()),
                    }
                }
            };
            streams[base + i] = Some(stream);
        }
    }
    ensure!(
        failures <= usize::max(3, count / 50),
        "{} · ошибки разбора {failures} из {count}, публикация отменена",
        outer.hash
    );
    let streams = streams
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .context("Потерян AWC")?;
    if failures == 0 {
        atomic(cache, &encode_cache(files, &streams)?)?;
    }
    eprintln!(
        "{} · извлечено {} · ошибок {failures}",
        outer.hash,
        count - failures
    );
    Ok(streams)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_spans_require_plain_bounded_data() {
        let mut entry = Entry {
            hash: "test".into(),
            name32: None,
            start: 100,
            real: 17,
            stored: 32,
            cipher: false,
            kind: "file".into(),
        };
        assert!(entry.check(132, "file").is_ok());
        assert!(entry.check(131, "file").is_err());
        assert!(entry.check(132, "archive").is_err());
        entry.cipher = true;
        assert!(entry.check(132, "file").is_err());
        entry.cipher = false;
        entry.real = 33;
        assert!(entry.check(132, "file").is_err());
        entry.start = u64::MAX;
        entry.real = 32;
        assert!(entry.check(u64::MAX, "file").is_err());
    }

    #[test]
    fn cache_rejects_mixed_and_truncated_streams() -> Result<()> {
        let mut files = Files::from([(
            "bank".into(),
            vec![Line {
                id: "a".repeat(24),
                group: "test".into(),
                stream: 1,
                samples: 3000,
            }],
        )]);
        let streams = [Stream {
            hashes: vec![0, 7, 9],
            error: None,
        }];
        let bytes = encode_cache(&files, &streams)?;
        assert_eq!(decode_cache(&bytes, &files)?[0].hashes, streams[0].hashes);
        assert!(decode_cache(&bytes[..bytes.len() - 1], &files).is_err());
        files.get_mut("bank").unwrap()[0].id = "b".repeat(24);
        assert!(decode_cache(&bytes, &files).is_err());
        Ok(())
    }
}
