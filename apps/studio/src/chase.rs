//! Local-only sampling of the ambient speech inventory. Only selected recordings
//! are decoded. The full ambient table stays out of Studio's regular catalog.
use crate::{catalog::Config, story_cast::valid_role};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::Path,
};
mod audit;
mod cast;
pub(crate) mod discovery;
mod heard;
mod prepare;
mod street;
use opus_index::awc;
use opus_pure::OpusDecoder;
use voice_core::audio;
use voice_speech::asr;

const MAP: &str = "id\tarchive\tselector\tstream\tsamples48k\toffset\tsize\tstreams\tname32";
// The decoder and packet matcher always operate on 960-sample frames.
// The game plays the two dispatcher banks at their authored rate.
pub(crate) fn dispatch(selector: &str) -> bool {
    matches!(
        selector.split('/').next(),
        Some("0xd22595cd38f2e2ed" | "0x8d69c701181f6777")
    )
}
struct Entry<'a> {
    id: &'a str,
    bank: &'a str,
    container: &'a str,
    stream: u32,
    samples: u32,
    at: u64,
    len: usize,
    streams: u32,
}
impl<'a> Entry<'a> {
    fn parse(s: &'a str) -> Result<Self> {
        let cols = s.split('\t').collect::<Vec<_>>();
        let [id, "audio.rpf", sel, stream, n, at, len, count, _] = cols.as_slice() else {
            bail!("Проверь карту AWC")
        };
        let (bank, container) = sel.split_once('/').context("Нет контейнера")?;
        for key in [bank, container] {
            ensure!(
                key.len() == 18
                    && key.starts_with("0x")
                    && key[2..].bytes().all(|c| c.is_ascii_hexdigit())
            );
        }
        let row = Self {
            id,
            bank,
            container,
            stream: u32::from_str_radix(stream, 16)?,
            samples: n.parse()?,
            at: at.parse()?,
            len: len.parse()?,
            streams: count.parse()?,
        };
        ensure!(
            voice_live::hex(row.id, 24)
                && (1..=48000 * 180).contains(&row.samples)
                && (1..=4096).contains(&row.streams)
                && (16..=256 * 1024 * 1024).contains(&row.len)
        );
        let key = format!(
            "{}\n{stream}\n{}\naudio.rpf\n{sel}\n{n}\nsingle",
            row.wave(),
            row.label()
        );
        ensure!(
            &blake3::hash(key.as_bytes()).to_hex()[..24] == row.id,
            "Не совпадает ID записи"
        );
        Ok(row)
    }
    fn wave(&self) -> String {
        format!(
            "AMBIENT_{}AU_{}_{:08X}",
            &self.bank[2..],
            &self.container[2..],
            self.stream
        )
    }
    fn label(&self) -> String {
        format!(
            "AMBIENT_{}_{}_{:08X}",
            &self.bank[2..],
            &self.container[2..],
            self.stream
        )
    }
}
struct Reader {
    f: File,
    at: Option<u64>,
    data: Vec<u8>,
}
impl Reader {
    fn new(cfg: &Config) -> Result<Self> {
        Ok(Self {
            f: File::open(cfg.tools.game.join("audio.rpf"))?,
            at: None,
            data: vec![],
        })
    }
    fn pcm(&mut self, row: &Entry) -> Result<Vec<i16>> {
        if self.at != Some(row.at) || self.data.len() != row.len {
            self.f.seek(SeekFrom::Start(row.at))?;
            self.at = None;
            self.data.resize(row.len, 0);
            self.f.read_exact(&mut self.data)?;
            self.at = Some(row.at);
        }
        let frames = awc::parse(&self.data, row.stream, row.samples)?;
        decode_mono(&frames, row.samples)
    }
}

/// Render one indexed stream. The container's other streams may be very large.
pub(crate) fn decode_mono(frames: &[&[u8]], samples: u32) -> Result<Vec<i16>> {
    ensure!((1..=voice_live::MAX_SAMPLES).contains(&samples));
    let mut decoder = OpusDecoder::new(48000, 1).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let mut pcm = Vec::with_capacity(samples as usize);
    let mut skip = awc::SKIP as usize;
    let mut frame = [0f32; 5760];
    for packet in frames {
        let n = decoder
            .decode(packet, 5760, &mut frame)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        ensure!(n == 960);
        pcm.extend(
            frame[skip..n]
                .iter()
                .take(samples as usize - pcm.len())
                .map(|x| (*x * 32768.).round() as i16),
        );
        skip = 0;
        if pcm.len() == samples as usize {
            break;
        }
    }
    ensure!(pcm.len() == samples as usize, "Длительность не совпала");
    Ok(pcm)
}
fn subset(
    root: &Path,
    dir: &Path,
    pattern: &str,
    start: usize,
    step: usize,
    count: usize,
) -> Result<()> {
    ensure!((1..=10000).contains(&count) && step > 0);
    let regex = regex::Regex::new(pattern)?;
    let mut file = BufReader::new(File::open(root.join("index/ambient-map.tsv"))?);
    let mut line = String::new();
    file.read_line(&mut line)?;
    ensure!(line.trim_end() == MAP);
    let mut out = format!("{MAP}\n");
    let (mut n, mut matched) = (0, 0usize);
    loop {
        line.clear();
        if file.read_line(&mut line)? == 0 {
            break;
        }
        if !regex.is_match(&line) {
            continue;
        }
        let ix = matched;
        matched += 1;
        if ix < start || !(ix - start).is_multiple_of(step) {
            continue;
        }
        Entry::parse(line.trim_end_matches(['\r', '\n']))?;
        out.push_str(&line);
        n += 1;
        if n == count {
            break;
        }
    }
    ensure!(n > 0, "Нет потоков");
    let path = dir.join("subset.tsv");
    if path.try_exists()? {
        ensure!(
            fs::read_to_string(path)? == out,
            "Выборка уже существует, возьми другое имя"
        )
    } else {
        voice_live::atomic(&path, out.as_bytes(), false)?;
    }
    println!("Отобрано {n}");
    Ok(())
}
fn transcribe(cfg: &Config, dir: &Path, shard: usize, total: usize) -> Result<()> {
    ensure!(shard < total && total <= 6);
    let mut reader = Reader::new(cfg)?;
    let mut n = 0;
    let mut entries = BufReader::new(File::open(dir.join("subset.tsv"))?).lines();
    ensure!(entries.next().context("Карта пуста")?? == MAP);
    let audio_dir = dir.join("wav");
    fs::create_dir_all(&audio_dir)?;
    let mut out = File::create(dir.join(format!("text-{shard}.tsv")))?;
    writeln!(out, "id\tstream\tms\ttext")?;
    for s in entries.skip(shard).step_by(total).take(10000) {
        let s = s?;
        let row = Entry::parse(&s)?;
        if row.samples > 30 * 48000 {
            continue;
        }
        let path = audio_dir.join(format!("{}.wav", row.id));
        let slow = dispatch(row.bank);
        let textfile = path.with_extension(if slow { "radio.txt" } else { "txt" });
        let reference = if slow {
            path.with_extension("radio.wav")
        } else {
            path.clone()
        };
        let text = if textfile.try_exists()? && path.try_exists()? && reference.try_exists()? {
            fs::read_to_string(&textfile)?
        } else {
            ensure!(
                fs2::available_space(dir)? > 1_000_000_000,
                "Недостаточно места"
            );
            if !path.try_exists()? {
                let pcm = reader.pcm(&row)?;
                audio::write(&path, &pcm)?;
            }
            if slow && !reference.try_exists()? {
                audio::convert(&path, &reference, "asetrate=32000,aresample=48000")?;
            }
            let t = match asr::transcribe(&cfg.root.join("gigaam"), &reference, "") {
                Ok(t) => t.text.split_whitespace().collect::<Vec<_>>().join(" "),
                Err(e) if e.to_string() == "GigaAM не обнаружил речь" => {
                    String::new()
                }
                Err(e) => return Err(e),
            };
            voice_live::atomic(&textfile, t.as_bytes(), true)?;
            t
        };
        writeln!(
            out,
            "{}\t{:08X}\t{}\t{}",
            row.id,
            row.stream,
            row.samples / if slow { 32 } else { 48 },
            text
        )?;
        if n < 6 || n % 50 == 0 {
            println!("{n} {} · {text}", row.id)
        }
        n += 1;
    }
    println!("Распознано {n}");
    Ok(())
}
pub fn run(cfg: Config, args: &[String]) -> Result<()> {
    let name = args.first().context("--chase <подборка>")?;
    ensure!(valid_role(name));
    let root = cfg.root.join("chase");
    let dir = root.join("jobs").join(name);
    fs::create_dir_all(&dir)?;
    match &args[1..] {
        [op, shard, n] if op == "speakers" => street::scan(&cfg, &dir, shard.parse()?, n.parse()?),
        [op] if op == "heard" => heard::collect(&cfg, &dir),
        [op, n] if op == "audit" => audit::check(&cfg, name, n.parse()?),
        [op, jobs @ ..] if op == "prepare" => prepare::plan(&cfg, name, jobs),
        [op] if op == "profile" => cast::profile(&cfg, &dir, name),
        [op] if op == "center" => street::center(&cfg, &dir),
        [op, flag] if op == "clone" && flag == "--confirmed" => cast::clone(&cfg, &dir, name),
        [op, re, start, step, count] if op == "sample" => subset(
            &root,
            &dir,
            re,
            start.parse()?,
            step.parse()?,
            count.parse()?,
        ),
        [op, shard, n] if op == "asr" => transcribe(&cfg, &dir, shard.parse()?, n.parse()?),
        _ => bail!("Нужно sample <выражение> <отступ> <шаг> <число> или asr <часть> <всего>"),
    }
}
