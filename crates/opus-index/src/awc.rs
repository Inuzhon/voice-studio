//! Parse a mono GTA VI ADAT stream, retaining *only* libopus packet bytes.
//! Format references and why the GTA VI encryption flag is not treated like GTA V.
//! No archive mutation or decryption here.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

pub const FRAME: u32 = 960;
// OpenRage or-media's decode drops this at 48 kHz. AWC does not declare it.
pub const SKIP: u32 = 312;
const BLOCK: usize = 2048;
#[derive(Serialize, Deserialize)]
pub struct Packet {
    pub hash: String,
    pub frames: u32,
}
#[derive(Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub samples: u32,
    pub skip: u32,
    pub packets: Vec<Packet>,
}
impl Record {
    pub fn from_packets(id: &str, samples: u32, packets: &[&[u8]]) -> Self {
        Self {
            id: id.to_owned(),
            samples,
            skip: SKIP,
            packets: packets
                .iter()
                .map(|p| Packet {
                    hash: blake3::hash(p).to_hex().to_string(),
                    frames: FRAME,
                })
                .collect(),
        }
    }
}
pub(crate) fn read<const N: usize>(data: &[u8], pos: usize) -> Result<[u8; N]> {
    Ok(data
        .get(pos..pos + N)
        .context("Обрезанный AWC")?
        .try_into()?)
}
pub(crate) fn word(data: &[u8], pos: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(read(data, pos)?))
}

pub fn parse(awc: &[u8], stream: u32, samples: u32) -> Result<Vec<&[u8]>> {
    Ok(parse_with_rate(awc, stream, samples)?.0)
}

/// The AWC playback clock can differ from the 48 kHz Opus decoder clock.
pub fn parse_with_rate(awc: &[u8], stream: u32, samples: u32) -> Result<(Vec<&[u8]>, u16)> {
    ensure!(awc.starts_with(b"ADAT\x01\0"), "Нужен ADAT v1");
    let flags = u16::from_le_bytes(read(awc, 6)?);
    let count = word(awc, 8)? as usize;
    ensure!(
        (1..=4096).contains(&count) && samples > 0,
        "Некорректная длина или число потоков"
    );
    let mut pos = 16;
    if flags & 1 != 0 {
        pos += count * 2;
        if flags & 0x20 != 0 {
            pos += 4 * (count + 1 + usize::from((flags >> 6) & 1));
        }
    }
    let heads = pos;
    pos += count * 4;
    let (mut format, mut data, mut seek) = (None, None, None);
    let mut found = false;
    for i in 0..count {
        let h = word(awc, heads + 4 * i)?;
        let n = (h >> 29) as usize;
        if h & 0x1fff_ffff != stream {
            pos += 8 * n;
            continue;
        }
        ensure!(!found, "Повтор потока {stream:08X}");
        found = true;
        for _ in 0..n {
            let tag = u64::from_le_bytes(read(awc, pos)?);
            pos += 8;
            let at = (tag & 0x0fff_ffff) as usize;
            let len = ((tag >> 28) & 0x0fff_ffff) as usize;
            let part = awc.get(at..at + len).context("Блок вне AWC")?;
            let slot = match tag >> 56 {
                0x55 => &mut data,
                0x76 => &mut format,
                0xa3 => &mut seek,
                _ => continue,
            };
            ensure!(slot.replace(part).is_none(), "Повтор секции в AWC");
        }
    }
    ensure!(
        found && pos <= awc.len(),
        "Нет потока {stream:08X} или повреждена таблица"
    );
    let f = format.context("Нет OpusFormat")?;
    ensure!(
        f.len() == 32
            && f[28] == 11
            && f[29] == 1
            && word(f, 0)? == samples
            && word(f, 12)? == samples,
        "Нужен моно Opus той же длины, что в каталоге"
    );
    let packets = split(
        data.context("Нет звука")?,
        seek.context("Нет таблицы поиска")?,
        samples,
    )?;
    Ok((packets, u16::from_le_bytes(read(f, 8)?)))
}
fn split<'a>(data: &'a [u8], seek: &[u8], samples: u32) -> Result<Vec<&'a [u8]>> {
    ensure!(
        !data.is_empty() && data.len().is_multiple_of(BLOCK),
        "Некратный размер блоков Opus"
    );
    let count = data.len() / BLOCK;
    ensure!(
        seek.len() == 4 * (count + 1),
        "Неверный размер таблицы поиска"
    );
    let mut out = Vec::new();
    for (i, unit) in data.as_chunks::<BLOCK>().0.iter().enumerate() {
        ensure!(
            word(seek, 4 * i)? as usize == out.len() * FRAME as usize,
            "Позиция блока {i} не совпадает с таблицей поиска"
        );
        let mut pos = 0;
        while pos + 2 <= BLOCK {
            let len = u16::from_le_bytes(read(unit, pos)?) as usize;
            if len == 0 {
                break;
            }
            pos += 2;
            let packet = unit
                .get(pos..pos + len)
                .context("Пакет выходит за границу блока Opus")?;
            let toc = packet[0];
            // RFC 6716 table 2 and section 3.1. One 20ms mono frame, no lacing.
            ensure!(
                toc & 7 == 0 && matches!(toc >> 3, 1 | 5 | 9 | 13 | 15 | 19 | 23 | 27 | 31),
                "Неподдерживаемый TOC {toc:#04X}"
            );
            out.push(packet);
            pos += len;
        }
    }
    let end = out.len() * FRAME as usize;
    ensure!(
        end >= samples as usize + SKIP as usize,
        "В Opus недостаточно отсчётов"
    );
    ensure!(
        word(seek, 4 * count)? as usize + FRAME as usize == end,
        "Не совпадает конец таблицы поиска"
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decoder_input_excludes_sizes_padding_and_zero_terminator() {
        let mut block = vec![0; BLOCK * 2];
        block[..5].copy_from_slice(&[3, 0, 0x78, 0, 7]);
        block[BLOCK..BLOCK + 4].copy_from_slice(&[2, 0, 0xf8, 1]);
        let mut seek = [0u32, FRAME, FRAME]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        let p = split(&block, &seek, 1400).unwrap();
        assert_eq!(p, [&[0x78, 0, 7][..], &[0xf8, 1][..]]);
        assert_eq!(
            Record::from_packets("x", 1400, &p).packets[0].hash,
            blake3::hash(&[0x78, 0, 7]).to_hex().as_str()
        );
        assert!(split(&block, &seek, 1609).is_err());
        seek[4] = 0;
        assert!(split(&block, &seek, 1400).is_err());
    }
    #[test]
    fn refuses_bad_framing() {
        let mut block = [0; BLOCK];
        block[..4].copy_from_slice(&[2, 0, 0x7c, 1]);
        assert!(split(&block, &[0; 8], 1).is_err());
        block[2] = 0x79;
        assert!(split(&block, &[0; 8], 1).is_err());
        block[2] = 0x78;
        block[1] = 8;
        assert!(split(&block, &[0; 8], 1).is_err());
    }
}
