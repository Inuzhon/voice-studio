use super::*;
use super::{
    rank::{self, Bank},
    record::Voices,
    scan,
};
use std::time::{Duration, Instant};
use voice_analysis::{
    delivery,
    radio_join::{Joined, assemble, fit::fit},
};
use voice_core::audio;
use voice_speech::asr;

fn level(pcm: &[f32]) -> f32 {
    let mut peaks = pcm
        .chunks(960)
        .map(|p| (p.iter().map(|x| x * x).sum::<f32>() / p.len() as f32).sqrt())
        .collect::<Vec<_>>();
    let n = peaks.len() * 4 / 5;
    *peaks.select_nth_unstable_by(n, f32::total_cmp).1
}
fn adjust(pcm: &mut [f32], want: f32) -> Vec<i16> {
    let peak = pcm.iter().map(|x| x.abs()).fold(1e-6, f32::max);
    let gain = (want / level(pcm).max(0.005))
        .clamp(0.4, 2.4)
        .min(0.96 / peak);
    pcm.iter()
        .map(|x| (x * gain * 32767.).round() as i16)
        .collect()
}
struct Ready {
    pcm: Vec<i16>,
    joins: Vec<Value>,
    speed: f32,
    padding: f32,
}
fn finish(j: Joined, target: usize, want: f32) -> Result<Ready> {
    let mut f = fit(
        &j.audio,
        target,
        &j.joins.iter().map(|x| x.at).collect::<Vec<_>>(),
    )?;
    ensure!(f.audio.len() == target && f.cuts.len() == j.joins.len());
    let pcm = adjust(&mut f.audio, want);
    let mut joins = Vec::new();
    for (&at, src) in f.cuts.iter().zip(&j.joins) {
        ensure!(at > 0 && at < target);
        let edge = at.saturating_sub(144).max(1)..target.min(at + 145);
        let jump = f64::from((pcm[at] as i32 - pcm[at - 1] as i32).abs()) / 32768.;
        let transient = edge
            .map(|i| (i32::from(pcm[i]) - i32::from(pcm[i - 1])).abs())
            .max()
            .unwrap_or_default() as f64
            / 32768.;
        let risk = f64::from(src.risk)
            .max((jump * 24.).min(1.))
            .max((transient * 9.).min(1.));
        joins.push(json!({"ms":at/48,"sample":at,"risk":risk,"jump":jump,"edge_peak":transient,"gap_ms":(src.gap_ms as f32/f.speed).round(),"input":src}));
    }
    Ok(Ready {
        pcm,
        joins,
        speed: f.speed,
        padding: f.pad_samples as f32 / 48.,
    })
}
fn store_wav(dest: &Path, pcm: &[i16]) -> Result<()> {
    let bytes = audio::encoded(pcm)?;
    if dest.try_exists()? {
        ensure!(
            fs::read(dest)? == bytes,
            "Другая запись {}, выберите новое имя сравнения",
            dest.display()
        );
    } else {
        put(dest, &bytes)?;
    }
    Ok(())
}
#[derive(Serialize)]
struct Metric {
    text: String,
    wer: f64,
    speed: f32,
    pad_ms: f32,
    cosine: Option<f64>,
    timing: f64,
    contour: Option<f64>,
    rms: f64,
    peak: f64,
    hash: String,
}
struct Case<'a> {
    line: &'a Line,
    dir: &'a Path,
    worker: &'a Path,
    original: PathBuf,
    speaker: Vec<f32>,
    target: usize,
    want: f32,
}
impl Case<'_> {
    fn write(&self, which: &str, take: &Ready) -> Result<PathBuf> {
        let p = self.dir.join(which).join(format!("{}.wav", self.line.id));
        store_wav(&p, &take.pcm)?;
        Ok(p)
    }
    fn score(&self, p: &Path, t: &Ready) -> Result<Metric> {
        let text = scan::hear(self.worker, p, &self.line.ru)?;
        let wer = scan::wer(&self.line.ru, &text);
        let delivery = delivery::compare(&self.original, p)?;
        let cosine = if !self.speaker.is_empty() && delivery.take.active_ms >= 750 {
            rank::cosine(&self.speaker, &asr::vector(self.worker, p)?)
        } else {
            None
        };
        let m = audio::measure(&t.pcm);
        Ok(Metric {
            text,
            wer,
            speed: t.speed,
            pad_ms: t.padding,
            cosine,
            timing: delivery.timing,
            contour: delivery.contour,
            peak: m.peak,
            rms: m.rms,
            hash: digest(&fs::read(p)?),
        })
    }
}
fn audition(run: &Path, dir: &Path, worker: &Path, line: &Line, v: &Voices) -> Result<Value> {
    let src = run.join(format!("originals/{}.wav", line.id));
    let x = audio::read(&src)?;
    ensure!((x.len() / 48).abs_diff(line.ms as usize) < 3 && line.ms <= 30_000);
    let original = dir.join(format!("originals/{}.wav", line.id));
    store_wav(&original, &x)?;
    let want = level(&x.iter().map(|&y| y as f32 / 32768.).collect::<Vec<_>>()).clamp(0.065, 0.18);
    let speaker = if line.ms >= 1000 {
        asr::vector(worker, &original)?
    } else {
        vec![]
    };
    let c = Case {
        line,
        dir,
        worker,
        original,
        speaker,
        target: x.len(),
        want,
    };
    let bank = Bank::load(run, line, v)?;
    let whole = finish(
        assemble(std::slice::from_ref(&bank.whole.pcm), &[])?,
        c.target,
        c.want,
    )?;
    let p = c.write("whole", &whole)?;
    let base = c.score(&p, &whole)?;
    let gaps = rank::gaps(line);
    let candidates = bank.rank(line, &gaps, c.target)?;
    let scratch = tempfile::tempdir_in(dir)?;
    let mut alternatives = vec![];
    let mut winner = None;
    let mut best_loss = f64::MAX;
    let mut saved = HashSet::new();
    for (i, option) in candidates.iter().enumerate().take(3) {
        let t = finish(bank.build(&option.tones, &gaps)?, c.target, c.want)?;
        let tmp = scratch.path().join(format!("try-{i}.wav"));
        store_wav(&tmp, &t.pcm)?;
        let metric = c.score(&tmp, &t)?;
        let candidate_ok = metric.wer == 0.
            && metric.speed <= 1.25
            && t.joins
                .iter()
                .all(|j| j["risk"].as_f64().is_some_and(|x| x < 0.25));
        let loss = option.loss
            + metric.wer * 5.
            + f64::from((metric.speed - 1.24).max(0.)) * 1.5
            + if candidate_ok { 0. } else { 20. };
        let need_more = !candidate_ok;
        let chosen = bank.pick(&option.tones);
        let parts=chosen.iter().map(|s|json!({"tone":s.job.tone,"text":s.job.text,"key":s.job.key,"asr":s.obs.text,"wer":s.obs.wer,"pitch":s.obs.pitch})).collect::<Vec<_>>();
        alternatives.push(json!({"parts":parts,"metric":metric,"loss":loss,"raw_speed":option.speed,"raw_errors":option.error}));
        if option.tones.iter().all(|i| *i == option.tones[0]) {
            let tone = TONES[option.tones[0]];
            c.write(&format!("tones/{tone}"), &t)?;
            saved.insert(tone);
        }
        if loss < best_loss {
            best_loss = loss;
            winner = Some((t, metric, parts, i));
        }
        if !need_more {
            break;
        }
    }
    let (version, m, parts, best) = winner.context("Нет варианта для сравнения")?;
    c.write("assembled", &version)?;
    for (i, &tone) in TONES.iter().enumerate() {
        if saved.contains(tone) {
            continue;
        }
        let a = finish(
            bank.build(&vec![i; line.parts.len()], &gaps)?,
            c.target,
            c.want,
        )?;
        c.write(&format!("tones/{tone}"), &a)?;
    }
    let risk = version
        .joins
        .iter()
        .filter_map(|j| j["risk"].as_f64())
        .fold(0., f64::max);
    let mut notes = vec![];
    if line.parts.len() == 1 {
        notes.push("Короткий ответ, без стыка");
    }
    if risk >= 0.25 {
        notes.push("Проверить переход");
    }
    if m.speed > 1.25 {
        notes.push("Быстрый монтаж");
    }
    if base.speed > 1.25 {
        notes.push("Быстрый цельный дубль");
    }
    if m.wer > 0.0 {
        notes.push("Проверить слова в сборке");
    }
    if base.wer > 0.0 {
        notes.push("Проверить слова в целом дубле");
    }
    let status = if line.parts.len() == 1 {
        "single"
    } else if notes.is_empty() {
        "ok"
    } else {
        "review"
    };
    Ok(
        json!({"id":line.id,"group":line.group,"plays":line.plays,"ms":line.ms,"en":line.en,"quality":line.quality,
        "ru":line.ru,"target":line.tone,"parts":parts,"joins":version.joins,"whole":true,"assembled":true,"whole_key":bank.whole.job.key,
        "whole_asr":base.text,"assembled_asr":m.text,"whole_wer":base.wer,"assembled_wer":m.wer,"status":status,"reason":notes.join(" · "),
        "tones":TONES,"whole_metrics":base,"assembled_metrics":m,"alternatives":alternatives,"choice":best,"samples":c.target,"risk":risk}),
    )
}

pub fn execute(
    run: &Path,
    studio: &Path,
    lines: &[Line],
    v: &Voices,
    name: &str,
    wait: u64,
) -> Result<()> {
    ensure!(name.starts_with("ab-") && wait <= 900);
    let dir = sub(run, name)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("mix.lock"))?;
    lock.try_lock().context("Уже идёт сборка")?;
    let worker = studio.join("gigaam");
    for d in ["originals", "whole", "assembled", "audit"] {
        sub(&dir, d)?;
    }
    let to = sub(&dir, "tones")?;
    for tone in TONES {
        sub(&to, tone)?;
    }
    let mut seen = HashSet::new();
    let mut last = Instant::now();
    loop {
        for line in lines {
            if seen.contains(&line.id) {
                continue;
            }
            if run.join("stop-mix").is_file() {
                return Ok(());
            }
            let path = dir.join("audit").join(format!("{}.json", line.id));
            if path.try_exists()? {
                let r: Value = parse(&path)?;
                let parts = r["parts"].as_array().context("Нет фрагментов")?;
                let tone = r["parts"][0]["tone"].as_str().context("Нет подачи")?;
                ensure!(
                    r["ru"] == line.ru
                        && r["id"] == line.id
                        && r["whole_key"] == record::Job::whole(v, line).key
                        && TONES.contains(&tone)
                        && parts.len() == line.parts.len()
                        && parts.iter().enumerate().all(|(i, part)| {
                            part["tone"] == tone
                                && part["key"] == record::Job::fragment(v, line, i, tone).key
                        }),
                    "Изменились голос, текст, подача или разметка {}. Выберите новое имя сравнения",
                    line.id
                );
                let original = format!("originals/{}.wav", line.id);
                ensure!(
                    audio::read(&run.join(&original))? == audio::read(&dir.join(&original))?,
                    "Изменился оригинал {}. Выберите новое имя сравнения",
                    line.id
                );
            } else {
                if !rank::ready(run, line, v) {
                    continue;
                }
                let row = audition(run, &dir, &worker, line, v)
                    .with_context(|| format!("Реплика {}", line.id))?;
                put(&path, &serde_json::to_vec_pretty(&row)?)?;
                last = Instant::now();
            }
            seen.insert(line.id.clone());
            if seen.len() <= 4 || seen.len().is_multiple_of(5) {
                println!("Пар {}/{} · {}", seen.len(), lines.len(), line.id);
            }
        }
        if seen.len() == lines.len() || last.elapsed() >= Duration::from_secs(wait) {
            break;
        }
        std::thread::sleep(Duration::from_secs(5));
    }
    println!("Готовых пар {} из {}", seen.len(), lines.len());
    Ok(())
}
