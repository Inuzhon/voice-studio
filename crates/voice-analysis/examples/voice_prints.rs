//! Build a local index of voice evidence for a separate, text-based duplicate search.
//! cargo run --locked -p voice-analysis --release --example voice_prints -- STUDIO OUT
//! Optional: --priority IDS.tsv --infer MAX_NEW --worker PATH_TO_GIGAAM
//! --extra DIR reads only missing IDs from DIR/<24-hex-id>.wav (mono PCM16, 48 kHz).
//! --manifest voice-ready.tsv binds extra IDs to BLAKE3 hashes of whole WAV files.
//! --reuse OUT also looks up prior vectors in OUT/prints-cache for this encoder.
//! Use --calibrate for a quick check on reference samples without writing TSVs.
//! No archive extraction, publication, provider calls or model downloads.
//!
//! speakers.tsv contains originals only. speakers-ru.tsv uses the active
//! package's verified WAVs and never supplies an identity for an original.
//! Each TSV has one row per line ID. A blank actor means abstention. The
//! confidence column is the nearest centroid's cosine, not a probability.
//! Vectors are unit length. For direct pairs use the dot product and the
//! training cutoff in speakers-report.json, after checking transcripts,
//! timing and any conflicting role labels separately.
//!
//! To check existing exports without running a model:
//! VOICE_PRINTS_OUT=OUT cargo test --locked -p voice-analysis --example voice_prints -- --ignored
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::{BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};
use voice_analysis::similarity::{self, DIMENSIONS, ENCODER};
use voice_core::audio;

#[path = "voice_prints/actors.rs"]
mod actors;
#[path = "voice_prints/catalog.rs"]
mod catalog;
#[cfg(test)]
#[path = "voice_prints/tests.rs"]
mod tests;

type Index = BTreeMap<String, Print>;
type Counts = BTreeMap<&'static str, usize>;
const MIN_ACTIVE: usize = 900;

struct Print {
    hash: String,
    ms: usize,
    vector: Vec<f32>,
    source: &'static str,
}

fn valid(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn unit(mut v: Vec<f32>) -> Result<Vec<f32>> {
    ensure!(v.len() == DIMENSIONS);
    let norm = v.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>().sqrt();
    ensure!(norm.is_finite() && norm > 1e-10);
    for x in &mut v {
        *x = (f64::from(*x) / norm) as f32;
    }
    Ok(v)
}

fn dot(a: &[f32], b: &[f32]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(&x, &y)| f64::from(x) * f64::from(y))
        .sum::<f64>()
        .clamp(-1., 1.)
}

fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Result<T> {
    ensure!(fs::metadata(p)?.len() <= 80 << 20);
    serde_json::from_slice(&fs::read(p)?).with_context(|| p.display().to_string())
}

fn write(path: &Path, content: impl FnOnce(&mut dyn Write) -> Result<()>) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    let mut w = BufWriter::new(tmp.as_file_mut());
    content(&mut w)?;
    w.flush()?;
    drop(w);
    tmp.persist(path)?;
    Ok(())
}

struct Options {
    root: PathBuf,
    out: PathBuf,
    cache: PathBuf,
    worker: PathBuf,
    infer: usize,
    priority: HashSet<String>,
    calibrate: bool,
    extra: Option<PathBuf>,
    reuse: Option<PathBuf>,
    manifest: Option<PathBuf>,
}

impl Options {
    fn parse() -> Result<Self> {
        let mut args = std::env::args_os().skip(1);
        let root = PathBuf::from(args.next().context("Нужен каталог студии")?).canonicalize()?;
        let dir = PathBuf::from(args.next().context("Нужен отдельный каталог индекса")?);
        ensure!(root.join("clips").is_dir() && root.join("fingerprints").is_dir());
        fs::create_dir_all(&dir)?;
        let out = dir.canonicalize()?;
        ensure!(
            !out.starts_with(&root) && !root.starts_with(&out),
            "Для индекса нужен отдельный каталог"
        );
        let cache = out.join("prints-cache").join(ENCODER);
        let mut conf = Self {
            worker: root.join("gigaam"),
            root,
            out,
            cache,
            infer: 0,
            priority: HashSet::new(),
            calibrate: false,
            extra: None,
            reuse: None,
            manifest: None,
        };
        while let Some(flag) = args.next() {
            if flag == "--calibrate" {
                conf.calibrate = true;
                continue;
            }
            let value = args.next().context("Нет значения параметра")?;
            match flag.to_str() {
                Some("--infer") => {
                    conf.infer = value.to_string_lossy().parse()?;
                    ensure!(conf.infer <= 30000);
                }
                Some("--worker") => conf.worker = PathBuf::from(value).canonicalize()?,
                Some("--manifest") => conf.manifest = Some(PathBuf::from(value).canonicalize()?),
                Some("--reuse") => {
                    let path = PathBuf::from(value)
                        .join("prints-cache")
                        .join(ENCODER)
                        .canonicalize()?;
                    ensure!(path.is_dir(), "Не найден кэш WeSpeaker");
                    conf.reuse = Some(path);
                }
                Some("--extra") => {
                    let path = PathBuf::from(value).canonicalize()?;
                    ensure!(path.is_dir(), "Ожидается каталог с записями");
                    conf.extra = Some(path);
                }
                Some("--priority") => {
                    for line in BufReader::new(File::open(value)?).lines() {
                        conf.priority.extend(
                            line?
                                .split('\t')
                                .filter(|s| valid(s, 24))
                                .map(str::to_owned),
                        );
                    }
                }
                _ => anyhow::bail!("Неизвестный параметр {flag:?}"),
            }
        }
        ensure!(
            conf.manifest.is_none() || conf.extra.is_some(),
            "--manifest требует --extra"
        );
        if conf.infer > 0 {
            ensure!(
                voice_speech::asr::installed(&conf.worker),
                "Нет локальной модели"
            );
        }
        Ok(conf)
    }

    fn cached(&self, hash: &str) -> Option<Vec<f32>> {
        if !valid(hash, 64) {
            return None;
        }
        let file = format!("{}.json", hash);
        let studio = self
            .root
            .join("fingerprints")
            .join(ENCODER)
            .join(&hash[..2]);
        [studio.join(&file), self.cache.join(&file)]
            .iter()
            .find_map(|p| unit(read(p).ok()?).ok())
            .or_else(|| unit(read(&self.reuse.as_ref()?.join(file)).ok()?).ok())
    }
}

struct Wanted {
    priority: u8,
    id: String,
    path: PathBuf,
    hash: String,
    ms: usize,
    source: &'static str,
    dub: bool,
}

struct Scan<'a> {
    conf: &'a Options,
    orig: Index,
    ru: Index,
    stats: Counts,
    missing: Vec<Wanted>,
}

impl Scan<'_> {
    fn count(&mut self, label: &'static str) {
        *self.stats.entry(label).or_default() += 1;
    }
    fn put(&mut self, id: String, dub: bool, print: Print) {
        let map = if dub { &mut self.ru } else { &mut self.orig };
        map.insert(id, print);
    }
    fn wav(
        &mut self,
        id: &str,
        path: PathBuf,
        source: &'static str,
        expected: Option<&str>,
        priority: u8,
    ) -> Result<()> {
        let dub = matches!(source, "live" | "live32");
        self.count(if dub { "ru_seen" } else { "original_seen" });
        let meta = path.metadata()?;
        if !(24_000..=3_000_000).contains(&meta.len()) {
            self.count("excluded_length");
            return Ok(());
        }
        // A single read keeps decoded samples and their content key on the
        // same snapshot even when Studio changes the active package.
        let bytes = fs::read(&path)?;
        let hash = blake3::hash(&bytes).to_string();
        if expected.is_some_and(|h| h != hash) {
            self.count(if dub {
                "wrong_dub_hash"
            } else {
                "extra_wrong_hash"
            });
            return Ok(());
        }
        let mut reader = hound::WavReader::new(std::io::Cursor::new(&bytes))?;
        let spec = reader.spec();
        ensure!(
            spec.sample_rate == 48000
                && spec.channels == 1
                && spec.bits_per_sample == 16
                && spec.sample_format == hound::SampleFormat::Int
                && reader.len() <= 1_440_000
        );
        let pcm = reader.samples::<i16>().collect::<Result<Vec<_>, _>>()?;
        let Ok(ms) = similarity::active(&pcm) else {
            self.count("excluded_silence");
            return Ok(());
        };
        if ms < MIN_ACTIVE || audio::measure(&pcm).rms < -43. {
            self.count("excluded_short_or_quiet");
            return Ok(());
        }
        if let Some(vector) = self.conf.cached(&hash) {
            self.count(if dub { "ru_cached" } else { "original_cached" });
            self.put(
                id.to_owned(),
                dub,
                Print {
                    hash,
                    ms,
                    vector,
                    source,
                },
            );
        } else {
            self.count(if dub {
                "ru_missing"
            } else {
                "original_missing"
            });
            self.missing.push(Wanted {
                priority,
                id: id.to_owned(),
                path,
                hash,
                ms,
                source,
                dub,
            });
        }
        Ok(())
    }
    fn infer(&mut self) -> Result<()> {
        self.missing
            .sort_by_key(|item| (item.priority, std::cmp::Reverse(item.ms.min(3000))));
        let pending = std::mem::take(&mut self.missing);
        let mut attempts = 0;
        if self.conf.infer > 0 {
            fs::create_dir_all(&self.conf.cache)?;
        }
        let mut failures = 0;
        for item in pending {
            let Wanted {
                id,
                path,
                hash,
                ms,
                source,
                dub,
                ..
            } = item;
            if self.conf.out.join("stop-prints").exists() {
                break;
            }
            let vector = if let Some(v) = self.conf.cached(&hash) {
                self.count("reused");
                v
            } else {
                if attempts >= self.conf.infer {
                    self.count("unmeasured");
                    continue;
                }
                attempts += 1;
                let result = voice_speech::asr::vector(&self.conf.worker, &path).and_then(unit);
                let v = match result {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("{id} {e}");
                        self.count("failed");
                        failures += 1;
                        ensure!(failures < 3, "Сбой локального обработчика");
                        continue;
                    }
                };
                failures = 0;
                ensure!(
                    blake3::hash(&fs::read(&path)?).to_string() == hash,
                    "Аудио изменилось при обработке"
                );
                write(&self.conf.cache.join(format!("{hash}.json")), |w| {
                    Ok(serde_json::to_writer(w, &v)?)
                })?;
                self.count(if dub { "ru_new" } else { "original_new" });
                if attempts.is_multiple_of(250) {
                    eprintln!("WeSpeaker {attempts} · {source}");
                }
                std::thread::sleep(std::time::Duration::from_millis(8));
                v
            };
            self.put(
                id,
                dub,
                Print {
                    hash,
                    ms,
                    vector,
                    source,
                },
            );
        }
        Ok(())
    }
}

fn export(out: &Path, index: &Index, actors: &actors::Gallery) -> Result<()> {
    write(out, |w| {
        writeln!(
            w,
            "id\tactor\tconfidence\tembedding\tactive_ms\thash\tsource"
        )?;
        for (id, p) in index {
            let (name, score) = actors.identify(p);
            write!(w, "{id}\t{name}\t{score:.6}\t")?;
            for (i, n) in p.vector.iter().enumerate() {
                if i > 0 {
                    write!(w, ",")?;
                }
                write!(w, "{n}")?;
            }
            writeln!(w, "\t{}\t{}\t{}", p.ms, p.hash, p.source)?;
        }
        Ok(())
    })
}

fn main() -> Result<()> {
    let conf = Options::parse()?;
    let mut scan = Scan {
        conf: &conf,
        orig: Index::new(),
        ru: Index::new(),
        stats: Counts::new(),
        missing: vec![],
    };
    let scratch = tempfile::tempdir_in(&conf.out)?;
    catalog::collect(&mut scan, scratch.path())?;
    eprintln!(
        "Готовые слепки до досчёта {:?} · оригиналов {} · дублей {}",
        scan.stats,
        scan.orig.len(),
        scan.ru.len()
    );
    scan.infer()?;
    let gallery = actors::Gallery::new(&conf.root, &scan.orig)?;
    if !conf.calibrate {
        export(&conf.out.join("speakers.tsv"), &scan.orig, &gallery)?;
        export(&conf.out.join("speakers-ru.tsv"), &scan.ru, &gallery)?;
    }
    let report = json!({"encoder":ENCODER,"dimensions":DIMENSIONS,"minActiveMs":MIN_ACTIVE,
        "originals":scan.orig.len(),"dubs":scan.ru.len(),"stats":scan.stats,"evaluation":gallery.report});
    let dest = if conf.calibrate {
        "speakers-calibration.json"
    } else {
        "speakers-report.json"
    };
    write(&conf.out.join(dest), |w| {
        Ok(serde_json::to_writer_pretty(w, &report)?)
    })?;
    eprintln!(
        "Оригиналов {} · дублей {} · {:?}",
        scan.orig.len(),
        scan.ru.len(),
        scan.stats
    );
    Ok(())
}
