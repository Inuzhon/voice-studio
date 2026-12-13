//! VODKA v2. Keep the v1 editing budget intact. The binary publisher holds
//! only one extra route and its WAV at a time, never an expanded packet JSON.
//! Directory rename publishes a complete immutable snapshot, separate from live.
use super::{Route, Table, atomic, bounded};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Seek, Write},
    path::{Path, PathBuf},
};

const MAX_ROUTES: u32 = 200_000;
const MAX_PACKETS: u32 = 32_000_000;
const MAX_PREFIX: u64 = 1 << 30;
const MAX_INDEX: u64 = 2_254_857_830;
const PREFIX: u32 = 3840;
const MAGIC: &[u8; 8] = b"VODKAV02";

/// Read just the published IDs. Validate the immutable index in one bounded
/// pass without opening the PCM files or collecting packet metadata.
pub(crate) fn published(path: &Path, expected: blake3::Hash) -> Result<HashSet<String>> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    ensure!((16..=MAX_INDEX).contains(&len));
    let mut file = BufReader::with_capacity(128 << 10, file);
    let mut header = [0; 16];
    file.read_exact(&mut header)?;
    let mut hash = blake3::Hasher::new();
    hash.update(&header);
    let count = u32::from_le_bytes(header[8..12].try_into()?);
    let packets = u32::from_le_bytes(header[12..].try_into()?);
    ensure!(&header[..8] == MAGIC && (1..=MAX_ROUTES).contains(&count) && packets <= MAX_PACKETS);
    let mut seen = HashSet::with_capacity(count as usize);
    let mut ids = HashSet::new();
    let mut payload = Vec::new();
    let mut remaining = packets;
    let mut prefix = 0u64;
    let mut consumed = 16;
    for _ in 0..count {
        let mut record = [0; 56];
        file.read_exact(&mut record)?;
        hash.update(&record);
        let id: [u8; 12] = record[..12].try_into()?;
        let samples = u32::from_le_bytes(record[12..16].try_into()?);
        let skip = u16::from_le_bytes(record[16..18].try_into()?);
        let n = u16::from_le_bytes(record[18..20].try_into()?);
        let flags = u32::from_le_bytes(record[20..24].try_into()?);
        let take = flags & 2 != 0;
        ensure!(
            seen.insert(id)
                && (1..=crate::MAX_SAMPLES).contains(&samples)
                && skip <= 5760
                && (1..=12000).contains(&n)
                && u32::from(n) <= remaining
                && matches!(flags, 0 | 1 | 2 | 3 | 7)
                && take != (record[24..] == [0; 32])
        );
        remaining -= u32::from(n);
        let bytes = if take {
            let mut plain = [0; 16];
            plain[4..].copy_from_slice(&id);
            ids.insert(format!("{:024x}", u128::from_be_bytes(plain)));
            2 * samples.min(PREFIX)
        } else {
            0
        };
        prefix += u64::from(bytes);
        let size = usize::from(n) * 34 + bytes as usize;
        consumed += 56 + size as u64;
        ensure!(consumed <= len && prefix <= MAX_PREFIX);
        payload.resize(size, 0);
        file.read_exact(&mut payload)?;
        hash.update(&payload);
    }
    ensure!(remaining == 0 && consumed == len && hash.finalize() == expected);
    Ok(ids)
}

#[derive(Default, Debug)]
pub struct Report {
    pub routes: u32,
    pub packets: u32,
    pub takes: u32,
    pub linked: u32,
    pub pcm_bytes: u64,
    pub prefix_bytes: u64,
    pub index_bytes: u64,
    pub index: Option<String>,
}

struct Stage {
    // Drop the open file before TempDir, including error paths on Windows.
    file: BufWriter<File>,
    dir: tempfile::TempDir,
    target: PathBuf,
}

pub struct Export {
    stage: Option<Stage>,
    seen: HashSet<[u8; 12]>,
    files: HashSet<blake3::Hash>,
    stats: Report,
    failed: bool,
}

impl Export {
    /// None performs the same source checks without creating any files.
    pub fn new(target: Option<&Path>) -> Result<Self> {
        let stage = if let Some(target) = target {
            ensure!(!target.try_exists()?, "Каталог выпуска уже существует");
            let parent = target.parent().context("Нет родительской папки")?;
            let dir = tempfile::Builder::new()
                .prefix(".stream-")
                .tempdir_in(parent)?;
            fs::create_dir(dir.path().join("indices"))?;
            fs::create_dir(dir.path().join("takes"))?;
            let mut file = BufWriter::with_capacity(
                256 * 1024,
                File::create_new(dir.path().join("index.tmp"))?,
            );
            file.write_all(&[0; 16])?;
            Some(Stage {
                dir,
                file,
                target: target.to_owned(),
            })
        } else {
            None
        };
        Ok(Self {
            stage,
            seen: HashSet::new(),
            files: HashSet::new(),
            stats: Report {
                index_bytes: 16,
                ..Default::default()
            },
            failed: false,
        })
    }

    /// The files in a live snapshot are immutable and content-addressed.
    /// They may be hard-linked on the same volume; editable takes never are.
    pub fn table(&mut self, table: &Table, live: &Path) -> Result<()> {
        self.failed |= table.version != 1;
        ensure!(!self.failed, "Неверная исходная таблица");
        for r in &table.entries {
            let path = r
                .take
                .as_ref()
                .map(|key| live.join("takes").join(format!("{key}.wav")));
            self.add(r, path.as_deref(), true)?;
        }
        Ok(())
    }

    /// Also accepts an iterator's current route, without collecting the rest
    /// into a Table. The path must point to a canonical matching WAV.
    pub fn append(&mut self, r: &Route, wav: Option<&Path>) -> Result<()> {
        self.add(r, wav, false)
    }

    fn add(&mut self, r: &Route, path: Option<&Path>, immutable: bool) -> Result<()> {
        ensure!(!self.failed, "Выпуск уже прерван");
        self.failed = true;
        r.check()?;
        ensure!(path.is_some() == r.take.is_some(), "Неверная привязка WAV");
        let mut id = [0; 12];
        for (byte, pair) in id.iter_mut().zip(r.id.as_bytes().as_chunks::<2>().0) {
            *byte = u8::from_str_radix(std::str::from_utf8(pair)?, 16)?;
        }
        ensure!(self.seen.insert(id), "Повтор идентификатора {}", r.id);
        let prefix = if r.take.is_some() {
            2 * r.samples.min(PREFIX)
        } else {
            0
        };
        let count = r.packets.len() as u16;
        let size = 56 + 34 * u64::from(count) + u64::from(prefix);
        let s = &mut self.stats;
        s.routes += 1;
        s.packets += u32::from(count);
        s.index_bytes += size;
        s.prefix_bytes += u64::from(prefix);
        ensure!(
            s.routes <= MAX_ROUTES
                && s.packets <= MAX_PACKETS
                && s.index_bytes <= MAX_INDEX
                && s.prefix_bytes <= MAX_PREFIX,
            "Превышен лимит индекса VODKA"
        );
        let mut record = Vec::with_capacity(size as usize);
        record.extend_from_slice(&id);
        record.extend_from_slice(&r.samples.to_le_bytes());
        record.extend_from_slice(&(r.skip as u16).to_le_bytes());
        record.extend_from_slice(&count.to_le_bytes());
        let flags = u32::from(r.scene)
            | (u32::from(r.take.is_some()) << 1)
            | (u32::from(r.standalone) << 2);
        record.extend_from_slice(&flags.to_le_bytes());
        let take = r.take.as_ref().map(blake3::Hash::from_hex).transpose()?;
        record.extend_from_slice(
            take.as_ref()
                .map_or::<&[u8; 32], _>(&[0; 32], blake3::Hash::as_bytes),
        );
        for packet in &r.packets {
            record.extend_from_slice(blake3::Hash::from_hex(&packet.hash)?.as_bytes());
            record.extend_from_slice(&(packet.frames as u16).to_le_bytes());
        }
        if let (Some(key), Some(src)) = (take, path) {
            let mut linked = None;
            let mut copy = None;
            if let Some(stage) = &self.stage
                && self.files.insert(key)
            {
                let dst = stage.dir.path().join("takes").join(format!("{key}.wav"));
                if immutable
                    && fs::symlink_metadata(src)?.is_file()
                    && fs::hard_link(src, &dst).is_ok()
                {
                    linked = Some(dst);
                    s.linked += 1;
                } else {
                    copy = Some(dst);
                }
            }
            // Validate the actual inode committed to the snapshot. A source
            // rename between opening the input and linking it must not win.
            let bytes = canonical(linked.as_deref().unwrap_or(src), r.samples, key)
                .with_context(|| format!("Проверь дубль {}", r.id))?;
            if let Some(dst) = copy {
                let mut out = File::create_new(dst)?;
                out.write_all(&bytes)?;
                out.sync_all()?;
            }
            record.extend_from_slice(&bytes[44..44 + prefix as usize]);
            s.takes += 1;
            s.pcm_bytes += u64::from(r.samples) * 2;
        }
        ensure!(record.len() == size as usize);
        if let Some(stage) = &mut self.stage {
            stage.file.write_all(&record)?;
        }
        self.failed = false;
        Ok(())
    }

    pub fn finish(mut self) -> Result<Report> {
        ensure!(
            !self.failed && self.stats.routes > 0,
            "Нет полной таблицы для выпуска"
        );
        if let Some(Stage {
            mut file,
            dir,
            target,
        }) = self.stage
        {
            file.rewind()?;
            file.write_all(MAGIC)?;
            file.write_all(&self.stats.routes.to_le_bytes())?;
            file.write_all(&self.stats.packets.to_le_bytes())?;
            file.flush()?;
            file.get_ref().sync_all()?;
            ensure!(file.get_ref().metadata()?.len() == self.stats.index_bytes);
            drop(file);
            let path = dir.path().join("index.tmp");
            let hash = blake3::Hasher::new()
                .update_reader(File::open(&path)?)?
                .finalize()
                .to_string();
            fs::rename(
                &path,
                dir.path().join("indices").join(format!("{hash}.bin")),
            )?;
            let marker = serde_json::json!({"version":2,"index":hash});
            atomic(
                &dir.path().join("current.json"),
                &serde_json::to_vec(&marker)?,
                false,
            )?;
            ensure!(!target.try_exists()?, "Каталог выпуска уже существует");
            fs::rename(dir.path(), &target)?;
            self.stats.index = Some(hash);
        }
        Ok(self.stats)
    }
}

// VODKA expects exactly the standard 44-byte PCM16 mono header. A WAV with
// extra chunks or changed sample count would break the PCM prefix offset.
fn canonical(path: &Path, count: u32, hash: blake3::Hash) -> Result<Vec<u8>> {
    let size = 44 + 2 * count;
    let bytes = bounded(path, u64::from(size))?;
    ensure!(
        bytes.len() == size as usize && blake3::hash(&bytes) == hash,
        "Неверная длина или контрольная сумма WAV"
    );
    ensure!(
        &bytes[..4] == b"RIFF"
            && bytes[4..8] == (size - 8).to_le_bytes()
            && &bytes[8..20] == b"WAVEfmt \x10\0\0\0"
            && &bytes[20..24] == b"\x01\0\x01\0"
            && bytes[24..28] == 48000u32.to_le_bytes()
            && bytes[28..32] == 96000u32.to_le_bytes()
            && &bytes[32..40] == b"\x02\0\x10\0data"
            && bytes[40..44] == (size - 44).to_le_bytes(),
        "Нужен канонический PCM16 моно 48 кГц"
    );
    Ok(bytes)
}
#[cfg(test)]
mod tests;
