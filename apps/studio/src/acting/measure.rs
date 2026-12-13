use super::batch::Trial;
use super::*;
use voice_analysis::{delivery, similarity};
use voice_speech::asr;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Metrics {
    pub profile: f64,
    pub original: f64,
    pub words: f64,
    pub transcript: String,
    pub source_mood: String,
    pub take_mood: String,
    pub emotion: f64,
    pub timing: f64,
    pub pitch: Option<f64>,
    pub dynamics: Option<f64>,
    pub original_ms: u32,
    pub take_ms: u32,
    pub hash: String,
    pub cost: u32,
    pub original_hz: Option<u16>,
    pub take_hz: Option<u16>,
    pub original_active: u32,
    pub take_active: u32,
    pub original_range: Option<f64>,
    pub take_range: Option<f64>,
}
pub(super) fn overlap(a: &Value, b: &Value) -> Result<f64> {
    let mut affinity = 0.;
    for (key, v) in a.as_object().context("Нет оценок")? {
        affinity += (v.as_f64().context("Нет вероятности")?
            * b[key].as_f64().context("Нет эмоции")?)
        .sqrt();
    }
    Ok(100. * affinity.clamp(0., 1.))
}
#[test]
fn emotion_vectors_keep_secondary_moods() -> Result<()> {
    let a = json!({"happy":1.0,"sad":0.0});
    assert_eq!(overlap(&a, &a)?, 100.);
    assert_eq!(overlap(&a, &json!({"happy":0.25,"sad":0.75}))?, 50.);
    assert!(overlap(&a, &json!({})).is_err());
    Ok(())
}
fn one(st: &Studio, dir: &Path, t: &Trial) -> Result<Metrics> {
    let root = &st.config.root;
    let base = dir.join("takes").join(&t.key);
    let meta: Value = serde_json::from_slice(&fs::read(base.with_extension("json"))?)?;
    ensure!(meta["job"] == json!(t), "Проверь квитанцию");
    let cost = serde_json::from_value(meta["cost"].clone())?;
    let wav = base.with_extension("wav");
    if !wav.is_file() {
        voice_engine::decode(&fs::read(base.with_extension("mp3"))?, "mp3", &wav)?;
    }
    let reference = st.original(&t.id)?;
    let (a, _, _) = similarity::embedding(root, &reference)?;
    let (b, _, hash) = similarity::embedding(root, &wav)?;
    let original = 100. * similarity::cosine(&a, &b)?;
    let profile = voice_project::profiles::center_similarity(root, &t.profile, &wav)?;
    let before = emotion::detect(st, &reference)?;
    let after = emotion::detect(st, &wav)?;
    let emotion = overlap(&before, &after)?;
    let source_mood = top(&before)?.0.into();
    let take_mood = top(&after)?.0.into();
    let d = delivery::compare_raw(&reference, &wav)?;
    let transcript = asr::transcribe(&root.join("gigaam"), &wav, &t.text)?.text;
    let words = delivery::word_match(&t.text, &transcript) * 100.;
    Ok(Metrics {
        profile,
        original,
        words,
        transcript,
        source_mood,
        take_mood,
        emotion,
        timing: d.timing * 100.,
        pitch: d.contour.map(|x| 100. * x),
        dynamics: d.dynamics.map(|x| 100. * x),
        original_ms: d.original.duration_ms,
        take_ms: d.take.duration_ms,
        hash,
        cost,
        original_hz: d.original.median_hz,
        take_hz: d.take.median_hz,
        original_active: d.original.active_ms,
        take_active: d.take.active_ms,
        original_range: d.original.range_st,
        take_range: d.take.range_st,
    })
}
pub(super) fn run(st: &Studio, dir: &Path, shard: usize, total: usize) -> Result<()> {
    ensure!(
        shard < total && total <= 4,
        "Укажи часть от 0 до числа потоков минус один"
    );
    let jobs = batch::jobs(dir)?;
    let folder = dir.join("metrics");
    fs::create_dir_all(&folder)?;
    let mut last = std::time::Instant::now();
    let mut count = 0;
    let mut errors = 0;
    for t in jobs.iter().skip(shard).step_by(total) {
        let path = folder.join(format!("{}.json", t.key));
        if path.is_file() {
            continue;
        }
        let base = dir.join("takes").join(&t.key);
        while !base.with_extension("json").exists() || base.with_extension("pending").exists() {
            if last.elapsed().as_secs() >= 120 {
                bail!("Ожидание {} прервано. Оценено {count}", t.key)
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        match one(st, dir, t) {
            Ok(m) => {
                save(&path, &m)?;
                count += 1;
            }
            Err(e) => {
                eprintln!("{} · {e:#}", t.key);
                errors += 1;
                ensure!(errors < 5, "Проверь модели");
            }
        }
        last = std::time::Instant::now();
        if count % 30 == 0 {
            println!("Оценено {count} · ошибок {errors}")
        }
    }
    println!("Готово {count}, ошибок {errors}");
    ensure!(errors == 0, "Проверь пропуски");
    Ok(())
}
