//! Qwen3-TTS worker selection and isolated, offline process setup.
use anyhow::{Context, Result, ensure};
use std::{env, fs, path::Path, process::Command};

/// Persist the variant in the job's engine name. Old jobs keep their CPU route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Small,
    Large,
    SmallCuda,
    LargeCuda,
}

impl Variant {
    pub const ALL: [Self; 4] = [Self::Small, Self::Large, Self::SmallCuda, Self::LargeCuda];
    pub fn name(self) -> &'static str {
        match self {
            Self::Small => "Qwen3-TTS",
            Self::Large => "Qwen3-TTS 1.7B · CPU",
            Self::SmallCuda => "Qwen3-TTS 0.6B · CUDA",
            Self::LargeCuda => "Qwen3-TTS 1.7B · CUDA",
        }
    }
    fn flag(self) -> &'static str {
        match self {
            Self::Small => "--single",
            Self::Large => "--single-17",
            Self::SmallCuda => "--single-cuda",
            Self::LargeCuda => "--single-17-cuda",
        }
    }
    fn cuda(self) -> bool {
        matches!(self, Self::SmallCuda | Self::LargeCuda)
    }
    fn large(self) -> bool {
        matches!(self, Self::Large | Self::LargeCuda)
    }
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }
}

pub fn is_qwen(name: &str) -> bool {
    Variant::parse(name).is_some()
}

pub use voice_inference::available_memory as available;

pub fn worker(dir: &Path, single: bool) -> std::path::PathBuf {
    let exe = env::current_exe().ok();
    worker_at(dir, single, exe.as_deref())
}
fn worker_at(dir: &Path, single: bool, exe: Option<&Path>) -> std::path::PathBuf {
    let target = if single { "single-target" } else { "target" };
    exe.and_then(Path::parent)
        .map(|p| p.join("workers/qwen-batch.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| dir.join(target).join("release/qwen-batch.exe"))
}
pub fn generator(root: &Path, single: bool) -> Result<Command> {
    if voice_inference::enabled() {
        ensure!(
            single,
            "Для старого сравнения --qwen-night выбери VOICE_STUDIO_INFERENCE=legacy"
        );
        return voice_inference::command(root, false);
    }
    command(root, single, false)
}
pub fn draft_worker(root: &Path, dir: &Path) -> Result<Command> {
    let readiness = status(root, Variant::LargeCuda);
    ensure!(readiness.starts_with("OK"), "{readiness}");
    let mut cmd = if voice_inference::enabled() {
        voice_inference::command(root, true)?
    } else {
        command(root, true, true)?
    };
    cmd.arg("--draft-17-cuda")
        .arg(dir)
        .env("CUDA_VISIBLE_DEVICES", "0")
        .env("OMP_NUM_THREADS", "4")
        .env("MKL_NUM_THREADS", "4");
    Ok(cmd)
}
fn command(root: &Path, single: bool, cuda: bool) -> Result<Command> {
    let dir = root.join("qwen");
    let venv = dir.join("runtime");
    let cfg = fs::read_to_string(venv.join("pyvenv.cfg"))?;
    let home = cfg
        .lines()
        .find_map(|s| s.strip_prefix("home = "))
        .context("Нет Python в pyvenv.cfg")?;
    let path = env::join_paths(
        [home.into(), venv.join("Scripts")]
            .into_iter()
            .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
    )?;
    let packages = venv.join("Lib/site-packages");
    let modules = if cuda {
        env::join_paths([dir.join("cuda"), packages])?
    } else {
        packages.into_os_string()
    };
    let mut cmd = Command::new(worker(&dir, single));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.arg(root)
        .env("HF_HOME", dir.join("hf"))
        .env("HF_HUB_OFFLINE", "1")
        .env("HF_HUB_DISABLE_TELEMETRY", "1")
        .env("TRANSFORMERS_OFFLINE", "1")
        .env("NUMBA_CACHE_DIR", dir.join("numba"))
        .env("NUMBA_NUM_THREADS", "1")
        .env("TOKENIZERS_PARALLELISM", "false")
        .env("OPENBLAS_NUM_THREADS", "1")
        .env("PYTHONHOME", home)
        .env("PYTHONPATH", modules)
        .env("VIRTUAL_ENV", venv)
        .env("PATH", path)
        .env("PYTHONNOUSERSITE", "1")
        .env("PYTHONSAFEPATH", "1")
        .env("PYTHONUTF8", "1")
        .env("OMP_WAIT_POLICY", "PASSIVE");
    Ok(cmd)
}

pub fn status(root: &Path, mode: Variant) -> String {
    let q = root.join("qwen");
    let (folder, size, ram) = if mode.large() {
        ("weights-1.7b", 3_857_413_744, 18)
    } else {
        ("weights", 1_829_344_272, 14)
    };
    let weights = q.join(folder);
    let native = voice_inference::enabled();
    if native && !voice_inference::worker(mode.cuda()).is_file() {
        return if mode.cuda() {
            "Нужен модуль voice-inference-cuda"
        } else {
            "Нужен модуль voice-inference"
        }
        .into();
    }
    if !native && !worker(&q, true).is_file() {
        return "Нужен модуль qwen-batch".into();
    }
    if !native
        && (!q.join("runtime/pyvenv.cfg").is_file()
            || !q
                .join("runtime/Lib/site-packages/qwen_tts/__init__.py")
                .is_file())
    {
        return "Установи окружение Qwen3-TTS".into();
    }
    if ![
        ("model.safetensors", size),
        ("speech_tokenizer/model.safetensors", 682_293_092),
    ]
    .iter()
    .all(|(p, bytes)| weights.join(p).metadata().is_ok_and(|m| m.len() == *bytes))
        || ![
            "config.json",
            "generation_config.json",
            "merges.txt",
            "preprocessor_config.json",
            "tokenizer_config.json",
            "vocab.json",
            "speech_tokenizer/config.json",
            "speech_tokenizer/configuration.json",
            "speech_tokenizer/preprocessor_config.json",
        ]
        .iter()
        .all(|p| weights.join(p).is_file())
    {
        return "Скачай файлы модели в разделе «Локальные модели»".into();
    }
    if mode.cuda() && !cuda_installed(root) {
        return "Нужно окружение PyTorch с CUDA. Можно выбрать CPU.".into();
    }
    match available() {
        Ok(n) if n > (ram as u64) << 30 => match mode {
            Variant::Small => "OK · Qwen3-TTS 0.6B · CPU".into(),
            Variant::Large => "OK · Qwen3-TTS 1.7B · CPU".into(),
            Variant::SmallCuda => "OK · перед записью нужно 4 ГиБ свободной видеопамяти".into(),
            Variant::LargeCuda => "OK · перед записью нужно 6 ГиБ свободной видеопамяти".into(),
        },
        Ok(_) => format!("Qwen3-TTS ждёт {ram} ГиБ свободной оперативной памяти"),
        Err(_) => "Не удалось проверить доступную память Windows".into(),
    }
}
pub fn cuda_installed(root: &Path) -> bool {
    if voice_inference::enabled() {
        return voice_inference::worker(true).is_file();
    }
    [
        "torch/lib/torch_cuda.dll",
        "torch/__init__.py",
        "torchaudio/__init__.py",
    ]
    .iter()
    .all(|file| root.join("qwen/cuda").join(file).is_file())
}

pub fn synth(root: &Path, text: &str, reference: &Path, out: &Path) -> Result<()> {
    render(root, Variant::Small, text, reference, out)
}
pub fn render(root: &Path, mode: Variant, text: &str, reference: &Path, out: &Path) -> Result<()> {
    use std::{io::Write, process::Stdio};
    let readiness = status(root, mode);
    ensure!(readiness.starts_with("OK"), "{readiness}");
    ensure!(
        !text.trim().is_empty() && text.len() <= 8192,
        "Проверь длину текста"
    );
    if voice_inference::enabled() {
        use voice_inference::{Model, Request};
        let model = if mode.large() {
            Model::Qwen17
        } else {
            Model::Qwen
        };
        voice_inference::execute(
            root,
            Request::Synth {
                model,
                cuda: mode.cuda(),
                text: text.to_owned(),
                style: String::new(),
                reference: Some(std::path::absolute(reference)?),
                output: std::path::absolute(out)?,
                seed: rand::random(),
            },
        )?;
        ensure!(out.is_file(), "Нет WAV после синтеза");
        return Ok(());
    }
    let mut child = command(root, true, mode.cuda())?
        .arg(mode.flag())
        .arg(reference)
        .arg(out)
        .arg(rand::random::<u32>().to_string())
        .env("CUDA_VISIBLE_DEVICES", if mode.cuda() { "0" } else { "-1" })
        .env("OMP_NUM_THREADS", "4")
        .env("MKL_NUM_THREADS", "4")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let written = child
        .stdin
        .take()
        .context("Нет входа Qwen")?
        .write_all(text.as_bytes());
    let result = child.wait_with_output()?;
    if !result.status.success() {
        let error = String::from_utf8_lossy(&result.stderr);
        anyhow::bail!(
            "Qwen3-TTS · {}",
            error
                .lines()
                .last()
                .unwrap_or("Проверь образец и доступную память")
        );
    }
    written?;
    ensure!(out.is_file(), "Нет WAV после синтеза");
    Ok(())
}

#[test]
#[ignore = "Needs QWEN_STUDIO_ROOT, QWEN_ENGINE, QWEN_REFERENCE, QWEN_TEXT and a new QWEN_OUTPUT path"]
fn render_selected_voice() -> Result<()> {
    let root = std::path::PathBuf::from(env::var("QWEN_STUDIO_ROOT")?);
    let name = env::var("QWEN_ENGINE")?;
    let reference = std::path::PathBuf::from(env::var("QWEN_REFERENCE")?);
    let out = std::path::PathBuf::from(env::var("QWEN_OUTPUT")?);
    ensure!(is_qwen(&name) && !out.try_exists()?);
    let start = std::time::Instant::now();
    crate::synth(
        &root,
        &name,
        &env::var("QWEN_TEXT")?,
        "",
        Some(&reference),
        &out,
    )?;
    let reader = hound::WavReader::open(out)?;
    ensure!(reader.spec().sample_rate == 24000 && reader.duration() > 0);
    eprintln!(
        "{name} · {:.2} s audio in {:.2} s",
        reader.duration() as f64 / 24000.,
        start.elapsed().as_secs_f64()
    );
    Ok(())
}

#[test]
fn bundled_worker_precedes_both_development_builds() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("qwen");
    let app = dir.path().join("studio.exe");
    assert_eq!(
        worker_at(&root, true, Some(&app)),
        root.join("single-target/release/qwen-batch.exe")
    );
    assert_eq!(
        worker_at(&root, false, Some(&app)),
        root.join("target/release/qwen-batch.exe")
    );
    fs::create_dir(dir.path().join("workers"))?;
    let bundled = dir.path().join("workers/qwen-batch.exe");
    fs::write(&bundled, [])?;
    assert_eq!(worker_at(&root, true, Some(&app)), bundled);
    assert_eq!(worker_at(&root, false, Some(&app)), bundled);
    Ok(())
}

#[test]
#[ignore = "Needs QWEN_STUDIO_ROOT with single-target, weights, GigaAM and cast100"]
fn single_take_and_alignment() -> Result<()> {
    use voice_core::audio;
    let root =
        std::path::PathBuf::from(env::var_os("QWEN_STUDIO_ROOT").context("QWEN_STUDIO_ROOT")?);
    let tsv = fs::read_to_string(root.join("cast100/sources/test.tsv"))?;
    let mut fields = tsv
        .lines()
        .nth(1)
        .context("Нет тестовой строки")?
        .split('\t');
    let text = fields.nth(2).context("Нет текста")?;
    let original = Path::new(fields.next().context("Нет оригинала")?);
    let tmp = tempfile::tempdir_in(root.join("qwen"))?;
    let raw = tmp.path().join("raw.wav");
    synth(&root, text, original, &raw)?;
    let ready = tmp.path().join("ready.wav");
    let _ = audio::align(tmp.path(), &raw, original, audio::Settings::default())?;
    assert_eq!(audio::read(&ready)?.len(), audio::read(original)?.len());
    let result = voice_speech::asr::transcribe(&root.join("gigaam"), &ready, text)?;
    eprintln!("{} → {}", text, result.text);
    ensure!(!result.text.is_empty(), "Нет речи");
    Ok(())
}
