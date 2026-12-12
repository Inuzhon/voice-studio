//! Bound the bank before invoking the decoder and preserve gestures, markers and
//! animation even when the new audio bytes fit the old extent. Layout references:
//! scripts/VoiceTake.cs and OpenRage's crates/io/or-io/src/awc/{mod,opus}.rs.
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

pub(super) fn check_wav(path: &Path, samples: u32) -> Result<()> {
    let mut wav = hound::WavReader::open(path)
        .with_context(|| format!("Не удалось открыть WAV {}", path.display()))?;
    let spec = wav.spec();
    ensure!(
        spec.channels == 1
            && spec.sample_rate == 48_000
            && spec.bits_per_sample == 16
            && spec.sample_format == hound::SampleFormat::Int,
        "Нужен моно WAV, PCM16 48 кГц ({})",
        path.display()
    );
    ensure!(
        samples != 0 && wav.duration() == samples,
        "Нужно {samples} отсчётов, получено {} ({})",
        wav.duration(),
        path.display()
    );
    // A header copied from a valid WAV does not guarantee that the tail exists.
    wav.seek(samples - 1)?;
    wav.samples::<i16>()
        .next()
        .context("Нет последнего отсчёта WAV")??;
    Ok(())
}

pub(super) fn hash(path: &Path) -> Result<blake3::Hash> {
    Ok(blake3::Hasher::new()
        .update_reader(File::open(path)?)?
        .finalize())
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Bank {
    bytes: u64,
    flags: u16,
    pub streams: BTreeMap<String, u32>,
    // The ordering and payloads of timed chunks are part of the performance.
    cues: Vec<(u32, u8, blake3::Hash)>,
    order: Vec<u32>,
}

fn read<const N: usize>(r: &mut impl Read) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    r.read_exact(&mut bytes)?;
    Ok(bytes)
}

impl Bank {
    pub fn inspect(path: &Path) -> Result<Self> {
        let f = File::open(path)?;
        let bytes = f.metadata()?.len();
        let mut r = BufReader::new(f);
        ensure!(
            read::<4>(&mut r)? == *b"ADAT" && u16::from_le_bytes(read(&mut r)?) == 1,
            "Поддерживается только ADAT v1"
        );
        let flags = u16::from_le_bytes(read(&mut r)?);
        let count = u32::from_le_bytes(read(&mut r)?) as u64;
        ensure!(
            (1..=256).contains(&count),
            "Число потоков {count} вне диапазона 1–256"
        );
        let mut table = 16 + u64::from(flags & 1) * 2 * count;
        if flags & 0x21 == 0x21 {
            table += 4 * (count + 1 + u64::from((flags >> 6) & 1));
        }
        r.seek(SeekFrom::Start(table))?;
        let mut heads = Vec::new();
        for _ in 0..count {
            heads.push(u32::from_le_bytes(read(&mut r)?));
        }
        let mut streams = BTreeMap::new();
        let mut cues = Vec::new();
        let mut order = Vec::new();
        let mut decoded_bytes = 0u64;
        for head in heads {
            let id = head & 0x1fff_ffff;
            order.push(id);
            let name = format!("{id:08X}");
            for _ in 0..(head >> 29) {
                let tag = u64::from_le_bytes(read(&mut r)?);
                let kind = (tag >> 56) as u8;
                let size = (tag >> 28) & 0xfff_ffff;
                let offset = tag & 0xfff_ffff;
                ensure!(offset + size <= bytes, "Секция AWC за пределами файла");
                if !matches!(kind, 0x76 | 0x5C | 0xBD | 0x2B) {
                    continue;
                }
                let pos = r.stream_position()?;
                r.seek(SeekFrom::Start(offset))?;
                if kind == 0x76 {
                    ensure!(size == 32, "Неизвестный формат записи {name}");
                    let b = read::<32>(&mut r)?;
                    let samples = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
                    ensure!(
                        b[28] == 11 && b[29] == 1 && samples > 0 && b[..4] == samples.to_le_bytes(),
                        "Поток {name} не является моно Opus"
                    );
                    decoded_bytes += u64::from(samples) * 2;
                    ensure!(
                        decoded_bytes <= 1024 * 1024 * 1024,
                        "Декодирование этого AWC займёт больше 1 ГиБ"
                    );
                    ensure!(
                        streams.insert(name.clone(), samples).is_none(),
                        "Повтор формата {name}"
                    );
                } else {
                    ensure!(
                        size <= 16 * 1024 * 1024,
                        "Слишком большая секция маркеров AWC"
                    );
                    let mut data = vec![0; size as usize];
                    r.read_exact(&mut data)?;
                    cues.push((id, kind, blake3::hash(&data)));
                }
                r.seek(SeekFrom::Start(pos))?;
            }
        }
        ensure!(
            streams.len() as u64 == count,
            "В банке есть потоки без моно Opus"
        );
        Ok(Self {
            bytes,
            flags,
            streams,
            cues,
            order,
        })
    }

    pub fn require(&self, id: &str, samples: u32) -> Result<()> {
        ensure!(
            self.streams.get(id) == Some(&samples),
            "Поток {id} или его длина не совпадают с индексом"
        );
        Ok(())
    }
}
