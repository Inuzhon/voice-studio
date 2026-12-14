//! CPU emotion classification. Retain the full distribution for comparisons.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Mutex, mpsc},
    time::Duration,
};

struct Worker {
    dir: PathBuf,
    executable: PathBuf,
    child: Child,
    rx: mpsc::Receiver<String>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Worker {
    fn start(dir: &Path, executable: &Path) -> Result<Self> {
        let mut cmd = Command::new(executable);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .arg(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Установи emotion2vec+ по инструкции студии")?;
        let out = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            dir: dir.into(),
            executable: executable.into(),
            child,
            rx,
        })
    }
    fn analyze(&mut self, path: &Path) -> Result<Value> {
        writeln!(self.child.stdin.as_mut().unwrap(), "{}", path.display())?;
        let data: Value = serde_json::from_str(
            &self
                .rx
                .recv_timeout(Duration::from_secs(60))
                .context("Нет ответа emotion2vec+")?,
        )?;
        top(&data)?;
        Ok(data)
    }
}
static WORKER: Mutex<Option<Worker>> = Mutex::new(None);

/// Analyze a WAV with emotion2vec+, reusing cached scores in the model directory.
/// The caller selects the installed worker executable.
pub fn detect(dir: &Path, executable: &Path, path: &Path) -> Result<Value> {
    let cache = dir.join("scores-v1");
    fs::create_dir_all(&cache)?;
    let dest = cache.join(format!("{}.json", blake3::hash(&fs::read(path)?).to_hex()));
    if let Ok(bytes) = fs::read(&dest) {
        let data = serde_json::from_slice(&bytes)?;
        top(&data)?;
        return Ok(data);
    }
    let data = if voice_inference::enabled() {
        voice_inference::execute(
            dir.parent().context("Нет каталога моделей")?,
            voice_inference::Request::Emotion {
                path: std::path::absolute(path)?,
            },
        )?
    } else {
        legacy(dir, executable, path)?
    };
    top(&data)?;
    let mut tmp = tempfile::NamedTempFile::new_in(&cache)?;
    serde_json::to_writer_pretty(&mut tmp, &data)?;
    tmp.persist(dest)?;
    Ok(data)
}
fn legacy(dir: &Path, executable: &Path, path: &Path) -> Result<Value> {
    let mut guard = WORKER.lock().unwrap_or_else(|e| e.into_inner());
    if guard
        .as_ref()
        .is_none_or(|w| w.dir != dir || w.executable != executable)
    {
        *guard = Some(Worker::start(dir, executable)?)
    }
    let data = match guard.as_mut().unwrap().analyze(path) {
        Ok(d) => d,
        Err(e) => {
            *guard = None;
            return Err(e);
        }
    };
    Ok(data)
}
/// Select the most likely class, rejecting invalid worker and cache responses.
pub fn top(data: &Value) -> Result<(&str, f64)> {
    let scores = data
        .as_object()
        .filter(|o| o.len() == 9)
        .context("Не удалось определить эмоцию")?;
    ensure!(
        scores
            .values()
            .all(|v| v.as_f64().is_some_and(|p| (0.0..=1.0).contains(&p))),
        "Неверные оценки эмоций"
    );
    scores
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_f64().unwrap_or_default()))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .context("Не удалось определить эмоцию")
}
// The classifier sees arousal but can confuse a panicked shout with laughter.
pub fn direction(label: &str, mood: &str, p: f64) -> &'static str {
    let scene = label.strip_prefix("INT_PROLO_").unwrap_or(label);
    if scene.starts_with("INT_CHASE_") {
        if scene.contains("TIGER") || scene.contains("GOTOPOS2_S") {
            return "whispers";
        }
        return if mood == "angry" && p >= 0.65 {
            "shouts"
        } else {
            "urgent"
        };
    }
    if scene.starts_with("CIV_NO_")
        || scene.starts_with("THREATEN_")
        || scene.starts_with("CARJACK")
        || scene == "LI_STICKUP_1"
    {
        return if scene.ends_with("L_09") || scene.ends_with("L_10") {
            "nervous"
        } else if mood == "angry" && p >= 0.65 {
            "shouts"
        } else {
            "angry"
        };
    }
    if scene.starts_with("DYE_") || scene.starts_with("NO_VISION") {
        return "panicked";
    }
    if scene.starts_with("VEH_CRASH") || scene.starts_with("TRY_RTRN") {
        return "frustrated";
    }
    if scene.starts_with("ES_REACT") || scene.starts_with("SEECOP") || scene == "COPSPOT2_L_1" {
        return if scene.ends_with("REACT1_L_03") {
            "sarcastic"
        } else if mood == "angry" {
            "frustrated"
        } else {
            "anxious"
        };
    }
    if scene.starts_with("CINE_COP_") {
        return if matches!(
            scene,
            "CINE_COP_PICKUP1_1"
                | "CINE_COP_PICKUP1_3"
                | "CINE_COP_PICKUP2_2"
                | "CINE_COP_PICKUP2_4"
        ) {
            "out of breath"
        } else {
            "stern"
        };
    }
    if scene.starts_with("LI_MCS4_") || scene.contains("SIT_L_") {
        return "calm";
    }
    if scene.starts_with("COMMON") && scene.contains("_NEG_") && mood == "happy" {
        return "sarcastic";
    }
    if p < 0.58 {
        return "";
    }
    match mood {
        "angry" => "angry",
        "sad" => "sad",
        "fearful" => "scared",
        "happy" => "happy",
        "surprised" => "surprised",
        "disgusted" => "disgusted",
        _ => "",
    }
}

#[test]
fn acting_cues_follow_context() {
    assert_eq!(direction("INT_PROLO_LI_STICKUP_1", "angry", 0.9), "shouts");
    assert_eq!(
        direction("INT_PROLO_DYE_ALARM2_L_1", "happy", 0.9),
        "panicked"
    );
    assert_eq!(direction("SOME_LINE", "happy", 0.4), "");
}

#[test]
fn cached_distribution_does_not_require_a_worker() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let wav = dir.join("sample.wav");
    let worker = dir.join("missing.exe");
    voice_core::audio::write(&wav, &[0; 12000])?;
    let cache = dir.join("scores-v1");
    fs::create_dir(&cache)?;
    let hash = blake3::hash(&fs::read(&wav)?).to_hex();
    let dest = cache.join(format!("{hash}.json"));
    let mut scores = serde_json::json!({
        "angry":0.8, "happy":0.2, "sad":0., "fearful":0., "surprised":0.,
        "neutral":0., "disgusted":0., "other":0., "unknown":0.
    });
    fs::write(&dest, serde_json::to_vec(&scores)?)?;
    let data = detect(dir, &worker, &wav)?;
    assert_eq!(data, scores);
    assert_eq!(top(&data)?, ("angry", 0.8));
    scores["angry"] = Value::Null;
    fs::write(&dest, serde_json::to_vec(&scores)?)?;
    assert!(detect(dir, &worker, &wav).is_err());
    assert!(top(&Value::Null).is_err());
    Ok(())
}
