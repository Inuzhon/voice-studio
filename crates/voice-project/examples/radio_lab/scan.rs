use super::*;
use record::{Job, Receipt};
use std::time::{Duration, Instant};
use voice_analysis::delivery::edits;
use voice_core::audio;
use voice_speech::asr;

#[derive(Serialize, Deserialize, Debug)]
pub struct Obs {
    pub hash: String,
    pub mp3: String,
    pub text: String,
    pub wer: f64,
    pub duration: f64,
    pub voiced: u32,
    pub pitch: f32,
    pub vector: Vec<f32>,
}
pub fn wer(want: &str, got: &str) -> f64 {
    let words = asr::words(want);
    edits(&words, &asr::words(got)) as f64 / words.len().max(1) as f64
}
// Estimate voiced pitch in 40 ms frames by normalized autocorrelation at 6 kHz.
fn pitch(samples: &[i16]) -> f32 {
    let mut hz = vec![];
    for frame in samples.as_chunks::<1920>().0 {
        let data = frame
            .as_chunks::<8>()
            .0
            .iter()
            .map(|s| s.iter().map(|&x| x as f32).sum::<f32>() / 8.)
            .collect::<Vec<_>>();
        let mut best = (0.5, 0);
        for lag in 17..83 {
            let (mut aa, mut bb, mut ab) = (0., 0., 0.);
            for (&a, &b) in data.iter().zip(&data[lag..]) {
                aa += a * a;
                bb += b * b;
                ab += a * b;
            }
            let score = ab / (aa * bb).sqrt().max(1.) - 0.0015 * lag as f32;
            if aa > 3e6 && score > best.0 {
                best = (score, lag);
            }
        }
        if best.1 != 0 {
            hz.push(6000. / (best.1 as f32));
        }
    }
    hz.sort_by(f32::total_cmp);
    hz.get(hz.len() / 2).copied().unwrap_or_default()
}
pub fn hear(worker: &Path, path: &Path, expected: &str) -> Result<String> {
    match asr::transcribe(worker, path, expected) {
        Ok(v) => Ok(v.text),
        Err(e) if e.to_string().contains("не обнаружил речь") => Ok(String::new()),
        Err(e) => Err(e),
    }
}
pub fn read_audio(p: &Path, o: &Obs) -> Result<Vec<f32>> {
    ensure!(digest(&fs::read(p)?) == o.hash, "Изменился исходник");
    Ok(audio::read(p)?
        .iter()
        .map(|&x| f32::from(x) / 32768.)
        .collect())
}
pub fn decode(run: &Path, worker: &Path, cache: &Path, job: &Job) -> Result<bool> {
    let dest = cache.join(format!("{}.json", job.key));
    if dest.is_file() {
        return Ok(false);
    }
    let base = run.join("takes").join(&job.key);
    if !base.with_extension("json").is_file() || base.with_extension("pending").exists() {
        return Ok(false);
    }
    let receipt: Receipt = parse(&base.with_extension("json"))?;
    let file = base.with_extension("mp3");
    ensure!(receipt.job == *job && digest(&fs::read(&file)?) == receipt.hash);
    let temp = tempfile::tempdir_in(cache)?;
    let raw = temp.path().join("source.wav");
    let pcm = audio::decode(&file, &raw, "anull", "mp3")?;
    ensure!(pcm.len() <= 48_000 * 30);
    let metrics = audio::measure(&pcm);
    let hash = digest(&fs::read(&raw)?);
    let wav = dest.with_extension("wav");
    if wav.try_exists()? {
        ensure!(
            digest(&fs::read(&wav)?) == hash,
            "Несовпадение декодированного файла"
        );
    } else {
        fs::rename(&raw, &wav)?;
    }
    let text = hear(worker, &wav, &job.text)?;
    let voiced = (pcm.len() / 48).saturating_sub(metrics.lead_ms + metrics.tail_ms);
    let vector = if voiced >= 900 {
        asr::vector(worker, &wav)?
    } else {
        vec![]
    };
    let obs = Obs {
        hash,
        mp3: receipt.hash,
        wer: wer(&job.text, &text),
        text,
        duration: pcm.len() as f64 / 48.,
        voiced: voiced as u32,
        pitch: pitch(&pcm),
        vector,
    };
    put(&dest, &serde_json::to_vec(&obs)?)?;
    Ok(true)
}
pub fn run_scan(run: &Path, studio: &Path, jobs: &[Job], wait: u64) -> Result<()> {
    ensure!(wait <= 600);
    let worker = studio.join("gigaam");
    ensure!(asr::installed(&worker), "Установите GigaAM v4");
    let cache = sub(run, "decoded")?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(run.join("scan.lock"))?;
    lock.try_lock().context("Уже идёт распознавание")?;
    let mut last = Instant::now();
    let mut done = HashSet::new();
    loop {
        for j in jobs {
            if done.contains(&j.key) {
                continue;
            }
            if run.join("stop-scan").is_file() {
                return Ok(());
            }
            if decode(run, &worker, &cache, j)? {
                last = Instant::now();
            }
            if cache.join(format!("{}.json", j.key)).is_file() {
                done.insert(j.key.clone());
                if done.len().is_multiple_of(25) {
                    println!("GigaAM + WeSpeaker · {}/{}", done.len(), jobs.len());
                }
            }
        }
        if done.len() == jobs.len() || last.elapsed() >= Duration::from_secs(wait) {
            break;
        }
        std::thread::sleep(Duration::from_secs(4));
    }
    println!("Готово {}/{}", done.len(), jobs.len());
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn errors_include_missing_end_and_wrong_callsign() {
        assert_eq!(wer("Принято, цель потеряна.", "принято цель потеряна"), 0.);
        assert_eq!(wer("пять четыре три", "пять четыре два"), 1. / 3.);
        assert_eq!(wer("цель потеряна", "цель"), 0.5);
    }
    #[test]
    fn pitch_tone() {
        let x = (0..48000)
            .map(|i| (10000. * (std::f32::consts::TAU * 200. * i as f32 / 48000.).sin()) as i16)
            .collect::<Vec<_>>();
        assert!((pitch(&x) - 200.).abs() < 1.);
    }
}
