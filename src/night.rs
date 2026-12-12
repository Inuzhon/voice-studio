//! Run one comparison without overlapping two PyTorch processes. On this
//! workstation a game can leave 18 GiB of physical RAM free but less than
//! 1 GiB of commit. Capacity is checked again by the synthesis worker.
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

#[cfg(windows)]
fn available() -> Result<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the OS fills the local, correctly sized structure.
    ensure!(
        unsafe { GlobalMemoryStatusEx(&mut m) } != 0,
        "GlobalMemoryStatusEx"
    );
    Ok(m.ullAvailPageFile.min(m.ullAvailPhys))
}
#[cfg(not(windows))]
fn available() -> Result<u64> {
    anyhow::bail!("Требуется Windows")
}

pub fn worker(dir: &Path, single: bool) -> std::path::PathBuf {
    let target = if single { "single-target" } else { "target" };
    crate::models::bundled("qwen-batch.exe")
        .unwrap_or_else(|| dir.join(target).join("release/qwen-batch.exe"))
}
fn generator(root: &Path, single: bool) -> Result<Command> {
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
    let mut cmd = Command::new(worker(&dir, single));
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
        .env("PYTHONPATH", venv.join("Lib/site-packages"))
        .env("VIRTUAL_ENV", venv)
        .env("PATH", path)
        .env("PYTHONNOUSERSITE", "1")
        .env("PYTHONSAFEPATH", "1")
        .env("PYTHONUTF8", "1")
        .env("OMP_WAIT_POLICY", "PASSIVE");
    Ok(cmd)
}

pub fn run(root: &Path, dry: bool) -> Result<()> {
    let dir = root.join("qwen");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("night.lock"))?;
    lock.try_lock().context("Уже идёт сравнение Qwen")?;
    let start = Instant::now();
    for fixed in [true, false] {
        for score in [false, true] {
            if score && dry {
                continue;
            }
            let mut cmd = if score {
                let mut c = Command::new(env::current_exe()?);
                c.arg("--compare-qwen");
                c
            } else {
                generator(root, false)?
            };
            let threads = if score { "2" } else { "4" };
            cmd.env("CUDA_VISIBLE_DEVICES", "-1")
                .env("OMP_NUM_THREADS", threads)
                .env("MKL_NUM_THREADS", threads);
            if fixed {
                cmd.arg("--fixed");
            }
            if dry {
                cmd.arg("--dry-run");
            }
            let mut waiting = false;
            loop {
                ensure!(
                    !dir.join("STOP").exists() && !root.join("cast100/stop-analysis").exists(),
                    "Остановка по запросу"
                );
                ensure!(
                    start.elapsed().as_secs() < 8 * 3600,
                    "Вышло время ожидания памяти"
                );
                if !dry && available()? <= 14u64 << 30 {
                    if !waiting {
                        eprintln!(
                            "Ожидаю свободные 14 ГиБ памяти, доступно {} МиБ",
                            available()? >> 20
                        );
                        waiting = true;
                    }
                    std::thread::sleep(Duration::from_secs(20));
                    continue;
                }
                eprintln!(
                    "{} · {}",
                    if score {
                        "Оценка"
                    } else {
                        "Синтез"
                    },
                    if fixed {
                        "постоянный образец"
                    } else {
                        "все режимы"
                    }
                );
                let status = cmd.status()?;
                if !score && !dry && status.code() == Some(75) {
                    waiting = false;
                    std::thread::sleep(Duration::from_secs(30));
                    continue;
                }
                ensure!(status.success(), "Ошибка этапа {status}");
                break;
            }
        }
    }
    Ok(())
}

pub fn status(root: &Path) -> &'static str {
    let q = root.join("qwen");
    if worker(&q, true).is_file()
        && [
            "weights/model.safetensors",
            "weights/speech_tokenizer/model.safetensors",
            "runtime/pyvenv.cfg",
        ]
        .iter()
        .all(|p| q.join(p).is_file())
    {
        match available() {
            Ok(n) if n > 14u64 << 30 => "OK · Qwen3-TTS 0.6B · CPU",
            Ok(_) => {
                "Qwen3-TTS ждёт 14 ГиБ доступной памяти. После освобождения памяти статус обновится автоматически."
            }
            Err(_) => "Не удалось проверить доступную память Windows",
        }
    } else {
        "Установи Qwen3-TTS"
    }
}

pub fn synth(root: &Path, text: &str, reference: &Path, out: &Path) -> Result<()> {
    use std::{io::Write, process::Stdio};
    let readiness = status(root);
    ensure!(readiness.starts_with("OK"), "{readiness}");
    ensure!(
        !text.trim().is_empty() && text.len() <= 8192,
        "Проверь длину текста"
    );
    let mut child = generator(root, true)?
        .arg("--single")
        .arg(reference)
        .arg(out)
        .arg(rand::random::<u32>().to_string())
        .env("CUDA_VISIBLE_DEVICES", "-1")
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
#[ignore = "Needs QWEN_STUDIO_ROOT with single-target, weights, GigaAM and cast100"]
fn single_take_and_alignment() -> Result<()> {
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
    let _ = crate::audio::align(
        tmp.path(),
        &raw,
        original,
        crate::audio::Settings::default(),
    )?;
    assert_eq!(
        crate::audio::read(&ready)?.len(),
        crate::audio::read(original)?.len()
    );
    let result = crate::asr::transcribe(&root.join("gigaam"), &ready, text)?;
    eprintln!("{} → {}", text, result.text);
    ensure!(!result.text.is_empty(), "Нет речи");
    Ok(())
}
