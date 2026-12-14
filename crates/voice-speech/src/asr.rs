//! Sber GigaAM v4 CTC. A short-lived worker keeps the model warm during a
//! recording session. PyTorch never enters the studio process.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Word {
    pub text: String,
    pub start: f64,
    pub end: f64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Transcript {
    pub text: String,
    pub exact: bool,
    pub words: Vec<Word>,
    model: String,
}

pub fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}
const EXE: &str = "gigaam-worker.exe";
pub fn worker(root: &Path) -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.join("workers").join(EXE)))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| root.join(EXE))
}
const WEIGHTS: &str = "weights/v4_ctc.ckpt";
pub fn installed(root: &Path) -> bool {
    if voice_inference::enabled() {
        return voice_inference::worker(false).is_file()
            && root.parent().is_some_and(|p| {
                p.join(voice_inference::GIGAAM)
                    .metadata()
                    .is_ok_and(|f| f.len() == 940_312_291)
            });
    }
    worker(root).is_file()
        && root
            .join(WEIGHTS)
            .metadata()
            .is_ok_and(|f| f.len() == 472_398_109)
        && root
            .join("runtime/Lib/site-packages/gigaam/__init__.py")
            .is_file()
}
struct Worker {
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
    fn start(root: &Path) -> Result<Self> {
        let venv = root.join("runtime");
        let cfg = std::fs::read_to_string(venv.join("pyvenv.cfg"))?;
        let home = cfg
            .lines()
            .find_map(|s| s.strip_prefix("home = "))
            .context("Нет Python 3.12 в pyvenv.cfg")?;
        let mut paths = vec![home.into(), venv.join("Scripts")];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let mut cmd = Command::new(worker(root));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let log = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(root.join("recognition.log"))?;
        let mut child = cmd
            .arg(root)
            .current_dir(root)
            .env("PATH", std::env::join_paths(paths)?)
            .env("PYTHONHOME", home)
            .env("PYTHONPATH", venv.join("Lib/site-packages"))
            .env("PYTHONNOUSERSITE", "1")
            .env("PYTHONUTF8", "1")
            .env("PYTHONSAFEPATH", "1")
            .env("OMP_NUM_THREADS", "2")
            .env("MKL_NUM_THREADS", "2")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log)
            .spawn()
            .context("Не удалось запустить GigaAM")?;
        let out = child.stdout.take().context("Нет вывода GigaAM")?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Some(data) = line.strip_prefix("GIGAAM\t")
                    && tx.send(data.to_string()).is_err()
                {
                    break;
                }
            }
        });
        Ok(Self { child, rx })
    }
    fn request(&mut self, wav: &Path, operation: &str) -> Result<String> {
        let input = self
            .child
            .stdin
            .as_mut()
            .context("Нет соединения с GigaAM")?;
        writeln!(
            input,
            "{}",
            serde_json::json!({"path":wav,"operation":operation})
        )?;
        input.flush()?;
        self.rx
            .recv_timeout(Duration::from_secs(120))
            .context("Нет ответа GigaAM v4. Проверь gigaam/recognition.log")
    }
}
static WORKER: Mutex<Option<Worker>> = Mutex::new(None);
pub fn transcribe(root: &Path, wav: &Path, expected: &str) -> Result<Transcript> {
    ensure!(installed(root), "Не найдена локальная модель GigaAM v4 CTC");
    let audio = hound::WavReader::open(wav)?;
    ensure!(
        audio.duration() <= audio.spec().sample_rate * 30,
        "Для проверки GigaAM выбери фразу до 30 секунд"
    );
    let data = infer(root, wav, "speech")?;
    let text = data["text"].as_str().unwrap_or("").trim().to_owned();
    ensure!(!text.is_empty(), "GigaAM не обнаружил речь");
    Ok(Transcript {
        exact: words(&text) == words(expected),
        text,
        words: serde_json::from_value(data["words"].clone())?,
        model: "GigaAM v4 CTC".into(),
    })
}
pub fn vector(root: &Path, wav: &Path) -> Result<Vec<f32>> {
    Ok(serde_json::from_value(
        infer(root, wav, "speaker")?["vector"].clone(),
    )?)
}
fn infer(root: &Path, wav: &Path, operation: &str) -> Result<serde_json::Value> {
    if voice_inference::enabled() {
        use voice_inference::Request;
        let path = std::path::absolute(wav)?;
        let request = match operation {
            "speaker" => Request::Speaker { path },
            "speech" => Request::Speech { path },
            _ => bail!("Неизвестный анализ"),
        };
        return voice_inference::execute(root.parent().context("Нет каталога моделей")?, request);
    }
    let mut slot = WORKER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(w) = slot.as_mut()
        && w.child.try_wait()?.is_some()
    {
        *slot = None
    }
    if slot.is_none() {
        *slot = Some(Worker::start(root)?)
    }
    let result = slot
        .as_mut()
        .context("Нет процесса анализа")?
        .request(wav, operation);
    if result.is_err() {
        *slot = None
    }
    let data: serde_json::Value = serde_json::from_str(&result?)?;
    if let Some(error) = data["error"].as_str() {
        bail!("Ошибка анализа: {error}")
    }
    Ok(data)
}
#[cfg(test)]
mod tests {
    #[test]
    fn ignore_case_and_punctuation() {
        assert_eq!(super::words("Ежик, пойдём?"), super::words("ёжик пойдем."));
        assert_ne!(super::words("не пойду"), super::words("пойду"));
    }
    #[test]
    #[ignore = "Local GigaAM v4 and Russian test recordings"]
    fn local_asr() -> anyhow::Result<()> {
        let dir = std::path::PathBuf::from(std::env::var_os("VOICE_STUDIO_DATA").unwrap());
        for wav in ["zonos/sample.wav", "vox/russian-cpu.wav"] {
            let transcript =
                super::transcribe(&dir.join("gigaam"), &dir.join(wav), "Хорошо. Да, я поняла.")?;
            eprintln!("{wav} {transcript:?}");
            assert!(!transcript.words.is_empty());
        }
        Ok(())
    }
}
