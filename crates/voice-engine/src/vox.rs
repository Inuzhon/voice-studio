//! Local OpenBMB VoxCPM2 via the native worker or the classic isolated CLI.

use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const PYTHON: &str = "runtime/Scripts/python.exe";
const TIMEOUT: Duration = Duration::from_secs(600);
// Pinned to openbmb/VoxCPM2 revision 7936080b41163874f38610f46f438e2c0757f9fd.
// Lengths are checked on each UI refresh, not a 5 GB rehash. Digests are verified at install.
const FILES: &[(&str, u64)] = &[
    ("weights/model.safetensors", 4_580_080_592),
    ("weights/audiovae.pth", 376_951_122),
    ("weights/config.json", 4_336),
    ("weights/tokenizer.json", 3_676_772),
    ("weights/tokenizer_config.json", 5_059),
    ("weights/special_tokens_map.json", 1_632),
];

fn device() -> Result<String> {
    let value = std::env::var("VOICE_STUDIO_VOX_DEVICE").unwrap_or_else(|_| "cpu".into());
    ensure!(
        matches!(value.as_str(), "auto" | "cpu" | "cuda"),
        "Укажи auto, cpu или cuda для VOICE_STUDIO_VOX_DEVICE"
    );
    Ok(value)
}

fn check(root: &Path) -> Result<()> {
    if voice_inference::enabled() {
        ensure!(
            voice_inference::worker(device()? == "cuda").is_file(),
            "Нет модуля voice-inference для выбранного устройства"
        );
    } else {
        ensure!(
            root.join(PYTHON).is_file()
                && root
                    .join("runtime/Lib/site-packages/voxcpm/cli.py")
                    .is_file(),
            "Требуется установка VoxCPM2"
        );
    }
    for &(path, size) in FILES {
        let len = fs::metadata(root.join(path))
            .ok()
            .filter(|m| m.is_file())
            .map(|m| m.len());
        ensure!(
            len == Some(size),
            "VoxCPM2 · файл {path} отсутствует или загружен частично"
        );
    }
    Ok(())
}

pub fn status(root: &Path) -> String {
    #[cfg(windows)]
    if let Err(e) = check_commit() {
        return e.to_string();
    }
    match check(root).and_then(|_| device()) {
        Ok(d) => format!("OK · 48 кГц · {d}"),
        Err(e) => e.to_string(),
    }
}

#[cfg(windows)]
fn check_commit() -> Result<()> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut memory = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the OS writes to an exclusively borrowed, sized MEMORYSTATUSEX.
    if unsafe { GlobalMemoryStatusEx(&mut memory) } != 0 {
        // The CLI constructs the 2B-parameter network in FP32 before casting it.
        // Even a CPU render can fail despite plentiful *physical* free RAM.
        // At 5 GiB of commit headroom PyTorch crashed allocating a Linear layer.
        let gib = memory.ullAvailPageFile as f64 / (1_u64 << 30) as f64;
        ensure!(
            gib >= 12.0,
            "Windows может выделить ещё {gib:.1} ГиБ. Для загрузки VoxCPM2 студия оставляет запас в 12 ГиБ. Повтори после завершения тяжёлых задач."
        );
    }
    Ok(())
}

pub fn synth(
    root: &Path,
    text: &str,
    style: &str,
    reference: Option<&Path>,
    output: &Path,
) -> Result<()> {
    let text = text.trim();
    ensure!(
        !text.is_empty() && text.chars().count() <= 1500,
        "Нужно от 1 до 1500 символов"
    );
    let style = style.trim();
    ensure!(
        style.chars().count() <= 500,
        "Описание подачи длиннее 500 символов"
    );
    let root = std::path::absolute(root)?;
    check(&root)?;
    #[cfg(windows)]
    check_commit()?;
    let output = std::path::absolute(output)?;
    ensure!(!output.try_exists()?, "Файл дубля уже существует");
    let parent = output.parent().context("Укажи каталог дубля")?;
    fs::create_dir_all(parent)?;
    if voice_inference::enabled() {
        use voice_inference::{Model, Request};
        let cuda = match device()?.as_str() {
            "auto" => voice_inference::worker(true).is_file(),
            "cuda" => true,
            _ => false,
        };
        voice_inference::execute(
            root.parent().context("Нет каталога моделей")?,
            Request::Synth {
                model: Model::Vox,
                cuda,
                text: text.to_owned(),
                style: style.to_owned(),
                reference: reference.map(std::path::absolute).transpose()?,
                output: output.clone(),
                seed: rand::random(),
            },
        )?;
        ensure!(output.is_file(), "Нет WAV после синтеза");
        return Ok(());
    }
    let work = tempfile::tempdir_in(parent)?;
    let wav = work.path().join("take.wav");
    let mut log = tempfile::tempfile_in(work.path())?;
    let mut cmd = Command::new(root.join(PYTHON));
    cmd.current_dir(&root)
        .env("HF_HOME", root.join("hf"))
        .env("HF_HUB_OFFLINE", "1")
        .env("HF_HUB_DISABLE_TELEMETRY", "1")
        .env("HF_HUB_DISABLE_IMPLICIT_TOKEN", "1")
        .env("TRANSFORMERS_OFFLINE", "1")
        .env("NUMBA_CACHE_DIR", root.join("numba"))
        .env("OMP_NUM_THREADS", "4")
        .env("MKL_NUM_THREADS", "4")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log.try_clone()?)
        .args(["-I", "-X", "utf8", "-m", "voxcpm.cli"]);
    if let Some(path) = reference {
        ensure!(path.is_file(), "Нет WAV с образцом голоса");
        cmd.args(["clone", "--reference-audio"])
            .arg(std::path::absolute(path)?);
    } else {
        cmd.arg("design");
    }
    if !style.is_empty() {
        cmd.arg(format!("--control={style}"));
    }
    cmd.arg(format!("--text={text}"))
        .args([
            "--local-files-only",
            "--no-denoiser",
            "--no-optimize",
            "--device",
        ])
        .arg(device()?)
        .arg("--model-path")
        .arg(root.join("weights"))
        .arg("--output")
        .arg(&wav);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd.spawn().context("Не удалось запустить VoxCPM2")?;
    let start = Instant::now();
    let exit = loop {
        if let Some(exit) = child.try_wait()? {
            break exit;
        }
        if start.elapsed() >= TIMEOUT {
            // CPython's Windows venv launcher can spawn a second interpreter.
            // Only this job's own process tree is stopped, never other Python sessions.
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                let _ = Command::new("taskkill.exe")
                    .args(["/T", "/F", "/PID"])
                    .arg(child.id().to_string())
                    .creation_flags(0x08000000)
                    .output();
            }
            let _ = child.kill();
            let _ = child.wait();
            bail!("VoxCPM2 не завершил синтез за 10 минут");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if !exit.success() {
        let mut tail = Vec::new();
        log.seek(SeekFrom::Start(log.metadata()?.len().saturating_sub(1500)))?;
        log.read_to_end(&mut tail)?;
        bail!(
            "VoxCPM2 ({exit}) · {}",
            String::from_utf8_lossy(&tail).trim()
        );
    }
    let mut audio = hound::WavReader::open(&wav).context("VoxCPM2 не создал WAV")?;
    let spec = audio.spec();
    ensure!(
        spec.channels == 1
            && spec.sample_rate == 48_000
            && spec.bits_per_sample == 16
            && spec.sample_format == hound::SampleFormat::Int
            && (1..=600 * 48_000).contains(&audio.len()),
        "Ожидался моно WAV 48 кГц PCM16"
    );
    let mut peak = 0;
    for sample in audio.samples::<i16>() {
        peak = peak.max(sample?.unsigned_abs());
    }
    ensure!(peak > 1, "VoxCPM2 вернул тишину");
    drop(audio);
    // Both paths share a volume. A concurrent take is never replaced.
    fs::hard_link(&wav, output).context("Не удалось сохранить новый дубль VoxCPM2")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_model_is_not_ready() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!status(dir.path()).starts_with("OK"));
        assert!(synth(dir.path(), "  ", "", None, &dir.path().join("take.wav")).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    #[ignore = "Requires VOX_TEST_ROOT with installed VoxCPM2 and a free inference device"]
    fn local_russian_speech() -> Result<()> {
        let root =
            std::path::PathBuf::from(std::env::var_os("VOX_TEST_ROOT").context("VOX_TEST_ROOT")?);
        let out = tempfile::tempdir_in(&root)?;
        let wav = out.path().join("test.wav");
        synth(
            &root,
            "Хорошо. Да, я поняла.",
            "A calm young woman, natural Russian speech",
            None,
            &wav,
        )?;
        eprintln!("{} samples", hound::WavReader::open(&wav)?.len());
        if let Some(dest) = std::env::var_os("VOX_TEST_WAV") {
            fs::hard_link(&wav, dest)?;
        }
        Ok(())
    }
}
