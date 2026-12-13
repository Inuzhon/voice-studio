//! Independently reopen real matches, compare raw packets and decode each
//! sequence with libopus. No audio or extracted archive is published.
use super::*;
use serde_json::{Value, json};

struct Clip {
    bank: String,
    stream: u32,
    at: u64,
    hz: u16,
    samples: u32,
    packets: Vec<Vec<u8>>,
    pcm: Vec<i16>,
    digest: String,
}

// One complete packet per Ogg page. The decoder returns every frame. Apply
// the game's skip and declared end in samples explicitly, including padding.
fn page(dest: &mut Vec<u8>, n: u32, at: u64, flags: u8, data: &[u8]) -> Result<()> {
    let b = dest.len();
    dest.extend(b"OggS\0");
    dest.push(flags);
    dest.extend(at.to_le_bytes());
    dest.extend(1u32.to_le_bytes());
    dest.extend(n.to_le_bytes());
    dest.extend([0; 4]);
    dest.push(u8::try_from(1 + data.len() / 255)?);
    dest.extend(std::iter::repeat_n(255u8, data.len() / 255));
    dest.push((data.len() % 255) as u8);
    dest.extend(data);
    let mut crc = 0u32;
    for &byte in &dest[b..] {
        crc ^= (byte as u32) << 24;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc >> 31 == 0 { 0 } else { 0x04c11db7 };
        }
    }
    dest[b + 22..b + 26].copy_from_slice(&crc.to_le_bytes());
    Ok(())
}
pub(super) fn ogg(packets: &[&[u8]]) -> Result<Vec<u8>> {
    let mut stream = Vec::new();
    let mut head = b"OpusHead\x01\x01".to_vec();
    head.extend((awc::SKIP as u16).to_le_bytes());
    head.extend(48000u32.to_le_bytes());
    head.extend([0; 3]);
    page(&mut stream, 0, 0, 2, &head)?;
    page(&mut stream, 1, 0, 0, b"OpusTags\0\0\0\0\0\0\0\0")?;
    for (i, p) in packets.iter().enumerate() {
        let frame = (i + 1) as u64;
        page(
            &mut stream,
            i as u32 + 2,
            frame * awc::FRAME as u64,
            if i + 1 == packets.len() { 4 } else { 0 },
            p,
        )?;
    }
    Ok(stream)
}
fn decode(dir: &Path, packets: &[&[u8]], samples: u32) -> Result<Vec<i16>> {
    let stream = ogg(packets)?;
    let tmp = tempfile::tempdir_in(dir)?;
    let input = tmp.path().join("input.ogg");
    fs::write(&input, stream)?;
    let pcm = crate::run(
        crate::command("ffmpeg")
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-flags2",
                "+skip_manual",
                "-c:a",
                "libopus",
                "-f",
                "ogg",
                "-i",
            ])
            .arg(input)
            .args([
                "-map",
                "0:a:0",
                "-c:a",
                "pcm_s16le",
                "-f",
                "s16le",
                "pipe:1",
            ]),
    )?;
    ensure!(
        pcm.len() == packets.len() * awc::FRAME as usize * 2,
        "Неверная длина PCM"
    );
    let cut = 2 * awc::SKIP as usize;
    Ok(pcm[cut..cut + 2 * samples as usize]
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(i16::from_le_bytes)
        .collect())
}
fn clip(dir: &Path, buf: &[u8], r: &Row, expected: &str) -> Result<Clip> {
    let (p, hz) = awc::parse_with_rate(buf, r.stream, r.samples)?;
    let mut line = String::new();
    fingerprint(&mut line, r.id, r.samples, &p, &mut vec![])?;
    ensure!(line.split('\t').nth(1) == Some(expected));
    let pcm = decode(dir, &p, r.samples)?;
    let digest = blake3::hash(&voice_core::audio::encoded(&pcm)?).to_string();
    Ok(Clip {
        bank: r.bank.to_owned(),
        stream: r.stream,
        at: r.offset,
        hz,
        samples: r.samples,
        packets: p.iter().map(|p| p.to_vec()).collect(),
        pcm,
        digest,
    })
}
fn source(
    c: &Config,
    dir: &Path,
    ids: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Clip>> {
    let input = BufReader::new(File::open(c.studio.join("chase/index/ambient-map.tsv"))?).lines();
    let banks = entries(c, ARCHIVE, None)?;
    let mut file = File::open(c.game.join(ARCHIVE))?;
    let mut buf = vec![];
    let mut clips = BTreeMap::new();
    for line in input.skip(1) {
        let line = line?;
        let id = line.split('\t').next().context("Нет идентификатора")?;
        let Some(expected) = ids.get(id) else {
            continue;
        };
        let r = row(&line)?;
        let outer = banks.get(r.bank).context("Нет банка")?;
        outer.check(file.metadata()?.len(), "archive")?;
        let files = entries(c, ARCHIVE, Some(r.bank))?;
        checked(&mut file, &mut buf, &r, outer, &files)?;
        clips.insert(id.to_owned(), clip(dir, &buf, &r, expected)?);
        if clips.len() == ids.len() {
            break;
        }
    }
    ensure!(clips.len() == ids.len());
    Ok(clips)
}
pub(super) fn check(c: &Config, dir: &Path) -> Result<()> {
    let output = dir.join("audio-verification.json");
    let path = dir.join("audio-fragments.json");
    ensure!(path.canonicalize()? == path && path.metadata()?.len() <= 4 << 20);
    let report: Value = serde_json::from_slice(&fs::read(path)?)?;
    ensure!(report["version"] == 2);
    let excluded = report["excluded"].as_array().context("Нет исключений")?;
    let mut ids = BTreeMap::new();
    let mut pairs = Vec::new();
    let mut silent = BTreeMap::new();
    for x in excluded {
        let id = x["id"].as_str().context("Нет ID")?;
        let key = x["hash"].as_str().context("Нет суммы")?;
        ids.insert(id.to_owned(), key.to_owned());
        match x["kind"].as_str() {
            Some("exact") => {
                let prev = x["other"].as_str().context("Нет первого экземпляра")?;
                ids.insert(prev.to_owned(), key.to_owned());
                pairs.push((id, prev, true));
            }
            Some("no_signal") => {
                if let Some(first) = silent.insert(key, id) {
                    pairs.push((id, first, false));
                }
            }
            _ => anyhow::bail!("Неизвестный тип записи"),
        }
    }
    ensure!(!pairs.is_empty() && ids.len() <= 256);
    let data = source(c, dir, &ids)?;
    let mut checks = vec![];
    for (a, b, signal) in pairs {
        let (x, y) = (&data[a], &data[b]);
        ensure!(
            x.samples == y.samples && x.hz == y.hz && x.packets == y.packets && x.pcm == y.pcm,
            "Не совпал поток {a} / {b}"
        );
        let pcm = voice_core::audio::measure(&x.pcm);
        let peak = x
            .pcm
            .iter()
            .map(|s| s.unsigned_abs())
            .max()
            .context("Нет звука")?;
        let different = (x.at, x.stream) != (y.at, y.stream);
        let mut lengths = BTreeMap::new();
        for p in &x.packets {
            *lengths.entry(p.len()).or_insert(0usize) += 1;
        }
        let info = json!({"signals":signal,"a":a,"b":b,"hash":ids[a],"differentLocations":different,
            "banks":[x.bank,y.bank],"streams":[x.stream,y.stream],"offsets":[x.at,y.at],
            "packets":x.packets.len(),"packetSizes":lengths,"samples":x.samples,"playbackHz":x.hz,
            "peak":peak,"rmsDb":pcm.rms,"wav48k":x.digest,"packetBytesMatch":true,"decodedPcmMatch":true});
        eprintln!(
            "{a} {b} · пик {peak}, {:.1} dBFS, совпали {} пакетов и {} отсчётов",
            pcm.rms,
            x.packets.len(),
            x.samples
        );
        checks.push(info);
    }
    super::report(
        &output,
        &serde_json::to_vec_pretty(&json!({"version":1,"checks":checks}))?,
    )
}
