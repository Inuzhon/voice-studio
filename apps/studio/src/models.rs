//! Model files come only from the compiled catalogue. Network access is opt-in.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
};

pub fn bundled(name: &str) -> Option<PathBuf> {
    let p = env::current_exe()
        .ok()?
        .parent()?
        .join("workers")
        .join(name);
    p.is_file().then_some(p)
}
struct Model {
    id: &'static str,
    name: &'static str,
    prefix: &'static str,
    base: &'static str,
    guide: &'static str,
}
const MODELS: &[Model] = &[
    Model {
        id: "emotion",
        name: "emotion2vec+ · эмоции",
        prefix: "emotion/",
        base: "https://huggingface.co/ziyu12345/emotion2vec_plus_base_onnx/resolve/041e7567f80554b846645a87b6d4d032ee949573/",
        guide: "prologue",
    },
    Model {
        id: "gigaam",
        name: "GigaAM v4 · распознавание",
        prefix: "gigaam/weights/",
        base: "https://cdn.chatwm.opensmodel.sberdevices.ru/GigaAM/",
        guide: "gigaam",
    },
    Model {
        id: "speaker",
        name: "WeSpeaker · тембр",
        prefix: "speaker/",
        base: "https://huggingface.co/Wespeaker/wespeaker-voxceleb-resnet34-LM/resolve/f0c48c298fd835726c27956a5d617bad7115627e/",
        guide: "wespeaker",
    },
    Model {
        id: "qwen",
        name: "Qwen3-TTS · 0.6B",
        prefix: "qwen/weights/",
        base: "https://huggingface.co/Qwen/Qwen3-TTS-12Hz-0.6B-Base/resolve/5d83992436eae1d760afd27aff78a71d676296fc/",
        guide: "qwen",
    },
    Model {
        id: "qwen17",
        name: "Qwen3-TTS · 1.7B Base",
        prefix: "qwen/weights-1.7b/",
        base: "https://huggingface.co/Qwen/Qwen3-TTS-12Hz-1.7B-Base/resolve/fd4b254389122332181a7c3db7f27e918eec64e3/",
        guide: "qwen",
    },
    Model {
        id: "vox",
        name: "VoxCPM2",
        prefix: "vox/weights/",
        base: "https://huggingface.co/openbmb/VoxCPM2/resolve/7936080b41163874f38610f46f438e2c0757f9fd/",
        guide: "vox",
    },
    Model {
        id: "zonos",
        name: "ZONOS3-Mini · MECT-B2",
        prefix: "zonos/model/",
        base: "https://huggingface.co/Zyphra/ZONOS3-Mini/resolve/2921b8821772b0bd10a04456863d21abf9d2f283/",
        guide: "zonos",
    },
];
struct Asset {
    path: &'static str,
    bytes: u64,
    sha: &'static str,
}
impl Model {
    fn runtime_id(&self) -> &'static str {
        if self.id == "qwen17" { "qwen" } else { self.id }
    }
    fn files(&self) -> impl Iterator<Item = Asset> {
        let prefix = self.source().0;
        voice_inference::FILES
            .lines()
            .filter(move |l| l.starts_with(prefix))
            .map(|l| {
                let mut s = l.split_whitespace();
                Asset {
                    path: s.next().unwrap(),
                    bytes: s.next().unwrap().parse().unwrap(),
                    sha: s.next().unwrap(),
                }
            })
    }
    fn source(&self) -> (&'static str, &'static str) {
        if self.id == "gigaam" && voice_inference::enabled() {
            ("gigaam/onnx/", voice_inference::GIGAAM_URL)
        } else {
            (self.prefix, self.base)
        }
    }
    fn needed(&self, root: &Path) -> u64 {
        self.files()
            .filter(|a| !a.present(root))
            .map(|a| a.bytes)
            .sum()
    }
    fn runtime(&self, root: &Path) -> &'static str {
        let has = |p: &str| root.join(p).is_file();
        if voice_inference::enabled() && self.id != "zonos" {
            let exe = voice_inference::worker(false);
            return if !exe.is_file() {
                "Нужен модуль voice-inference"
            } else if matches!(self.id, "emotion" | "speaker" | "gigaam")
                && !exe.with_file_name("onnxruntime.dll").is_file()
            {
                "Нужна библиотека onnxruntime.dll"
            } else {
                ""
            };
        }
        match self.runtime_id() {
            "emotion"
                if bundled("emotion/Emotion.exe").is_none() && !has("emotion/bin/Emotion.exe") =>
            {
                "Нужен модуль Emotion из релиза"
            }
            "speaker" if !crate::asr::installed(&root.join("gigaam")) => "Сначала установи GigaAM",
            "gigaam" if !crate::asr::worker(&root.join("gigaam")).is_file() => {
                "Нужен gigaam-worker из релиза"
            }
            "qwen" if !crate::night::worker(&root.join("qwen"), true).is_file() => {
                "Нужен qwen-batch из релиза"
            }
            "zonos"
                if !has("zonos/build/Release/zonos3-cli.exe")
                    || !has("zonos/build/Release/spk-encoder-cli.exe") =>
            {
                "Собери CLI под свой процессор"
            }
            "vox" | "qwen" | "gigaam" if !self.env_ready(root) => "Нужно окружение Python 3.12",
            _ => "",
        }
    }
    fn env_ready(&self, root: &Path) -> bool {
        if voice_inference::enabled() {
            return true;
        }
        let module = match self.runtime_id() {
            "gigaam" => "gigaam/__init__.py",
            "qwen" => "qwen_tts/__init__.py",
            "vox" => "voxcpm/cli.py",
            _ => return true,
        };
        let dir = root.join(self.runtime_id()).join("runtime");
        dir.join("Scripts/python.exe").is_file()
            && dir.join("Lib/site-packages").join(module).is_file()
    }
}
impl Asset {
    fn present(&self, root: &Path) -> bool {
        fs::metadata(root.join(self.path)).is_ok_and(|f| f.is_file() && f.len() == self.bytes)
    }
    fn verify(&self, path: &Path) -> Result<()> {
        let mut f = std::io::BufReader::with_capacity(256 * 1024, fs::File::open(path)?);
        let mut hash = Sha256::new();
        let size = std::io::copy(&mut f, &mut hash)?;
        ensure!(
            size == self.bytes && format!("{:x}", hash.finalize()) == self.sha,
            "Не совпала SHA-256 для {}",
            self.path
        );
        Ok(())
    }
}
fn model(id: &str) -> Result<&'static Model> {
    MODELS
        .iter()
        .find(|m| m.id == id)
        .context("Неизвестная модель")
}
pub fn missing(root: &Path) -> usize {
    MODELS
        .iter()
        .filter(|m| m.needed(root) > 0 || !m.runtime(root).is_empty())
        .count()
}
#[derive(Default, serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Progress {
    id: String,
    active: bool,
    done: u64,
    total: u64,
    message: String,
    error: bool,
}
static JOB: Mutex<Option<Progress>> = Mutex::new(None);
pub fn busy() -> bool {
    JOB.lock().unwrap().as_ref().is_some_and(|p| p.active)
}
fn update(f: impl FnOnce(&mut Progress)) {
    if let Some(p) = JOB.lock().unwrap().as_mut() {
        f(p)
    }
}
fn directory(root: &Path, rel: &Path) -> Result<PathBuf> {
    let mut at = root.canonicalize()?;
    for part in rel.components() {
        let std::path::Component::Normal(name) = part else {
            bail!("Недопустимый путь")
        };
        at.push(name);
        if !at.try_exists()? {
            fs::create_dir(&at)?
        }
        ensure!(
            at.is_dir() && at.canonicalize()? == at,
            "Каталог модели перенаправлен"
        );
    }
    Ok(root.join(rel))
}
fn save(root: &Path, a: &Asset, mut source: impl Read) -> Result<()> {
    let dest = root.join(a.path);
    let parent = directory(root, Path::new(a.path).parent().unwrap())?;
    ensure!(
        !dest.try_exists()?,
        "Файл {} уже есть, перемести его перед повторной загрузкой",
        a.path
    );
    let mut tmp = tempfile::NamedTempFile::new_in(&parent)?;
    let mut hash = Sha256::new();
    let mut n = 0u64;
    let mut buf = vec![0; 128 * 1024];
    loop {
        let count = source.read(&mut buf)?;
        if count == 0 {
            break;
        }
        n += count as u64;
        ensure!(n <= a.bytes, "Превышен размер файла");
        hash.update(&buf[..count]);
        tmp.write_all(&buf[..count])?;
        update(|p| p.done += count as u64);
    }
    ensure!(
        n == a.bytes && format!("{:x}", hash.finalize()) == a.sha,
        "Не совпал размер или SHA-256 для {}",
        a.path
    );
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(dest)?;
    Ok(())
}
fn download(root: &Path, m: &Model) -> Result<()> {
    let total = m.needed(root);
    ensure!(
        fs2::available_space(root)? > total + 256 * 1024 * 1024,
        "Недостаточно места"
    );
    update(|p| p.total = total);
    for a in m.files() {
        let dest = root.join(a.path);
        update(|p| p.message = format!("Проверка · {}", a.path));
        if dest.try_exists()? {
            ensure!(
                a.present(root),
                "Неполный файл {}. Перемести его перед загрузкой",
                a.path
            );
            a.verify(&dest)?;
            continue;
        }
        let (prefix, base) = m.source();
        let url = format!("{}{}", base, a.path.strip_prefix(prefix).unwrap());
        update(|p| p.message = format!("Загрузка · {}", a.path));
        let curl = PathBuf::from(env::var_os("SystemRoot").context("Нужна Windows")?)
            .join("System32/curl.exe");
        let mut cmd = Command::new(curl);
        hidden(&mut cmd);
        let mut child = cmd
            .args([
                "-q",
                "--fail",
                "--silent",
                "--location",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--connect-timeout",
                "25",
                "--speed-limit",
                "1024",
                "--speed-time",
                "90",
                "--max-time",
                "10800",
                &url,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let result = save(root, &a, child.stdout.take().unwrap());
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait()?;
        if status.code().is_some_and(|c| c != 0 && c != 1) {
            bail!(
                "Не удалось получить {} (curl {status}). Проверь сеть и повтори.",
                a.path
            )
        }
        result?;
        ensure!(status.success(), "Загрузка прервана");
    }
    Ok(())
}
fn hidden(_cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        _cmd.creation_flags(0x08000000);
    }
}
fn install_env(root: &Path, m: &Model) -> Result<()> {
    let m = model(m.runtime_id())?;
    ensure!(matches!(m.id, "gigaam" | "qwen" | "vox"));
    ensure!(
        fs2::available_space(root)? > 6 * 1024 * 1024 * 1024,
        "Для окружения оставь хотя бы 6 ГиБ"
    );
    let dir = directory(root, Path::new(m.id))?;
    let runtime = dir.join("runtime");
    let marker = dir.join(".studio-installing");
    ensure!(
        !m.env_ready(root) && (!runtime.try_exists()? || marker.is_file()),
        "Окружение уже существует. Проверь его вручную."
    );
    if !marker.try_exists()? {
        fs::File::create_new(&marker)?;
    }
    let uv = |args: &[&str]| -> Result<()> {
        let mut cmd = Command::new("uv");
        hidden(&mut cmd);
        let status = cmd
            .args(args)
            .current_dir(&dir)
            .env("UV_CACHE_DIR", dir.join("uv-cache"))
            .env("UV_HTTP_TIMEOUT", "180")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()
            .context("Установи uv и перезапусти студию")?;
        ensure!(
            status.success(),
            "uv завершился с ошибкой. Проверь подключение и вывод консоли студии."
        );
        Ok(())
    };
    update(|p| p.message = "Создаём окружение Python 3.12".into());
    if !runtime.try_exists()? {
        uv(&["venv", "--python", "3.12", "runtime"])?;
    }
    directory(root, &Path::new(m.id).join("runtime"))?;
    let pip = |pkgs: &[&str]| {
        uv(&[
            &["pip", "install", "--python", "runtime/Scripts/python.exe"][..],
            pkgs,
        ]
        .concat())
    };
    update(|p| p.message = "Устанавливаем PyTorch для CPU".into());
    let torch = if m.id == "vox" {
        "2.10.0+cpu"
    } else {
        "2.8.0+cpu"
    };
    pip(&[
        "--index-url",
        "https://download.pytorch.org/whl/cpu",
        &format!("torch=={torch}"),
        &format!("torchaudio=={torch}"),
    ])?;
    update(|p| p.message = format!("Устанавливаем зависимости · {}", m.name));
    match m.id {
        "gigaam" => pip(&[
            "gigaam @ https://github.com/salute-developers/GigaAM/archive/323ca6982c2238f9a7dd728e769dce09e1bcb908.zip#sha256=ebf5be9583bca7f1da466497be1c389f1d0a1b21e20c14ef0fe0ebab06acdea5",
        ])?,
        "vox" => {
            pip(&[
                "transformers==4.57.6",
                "einops",
                "pydantic",
                "tqdm",
                "safetensors",
                "soundfile",
                "librosa",
                "numpy<2.4",
                "argbind",
            ])?;
            pip(&["--no-deps", "voxcpm==2.0.3"])?;
        }
        "qwen" => {
            pip(&[
                "transformers==4.57.3",
                "accelerate==1.12.0",
                "librosa==0.11.0",
                "soundfile",
                "sox",
                "onnxruntime",
                "einops",
                "numpy<2.4",
            ])?;
            pip(&["--no-deps", "qwen-tts==0.1.1"])?;
        }
        _ => unreachable!(),
    }
    ensure!(m.env_ready(root), "Проверь установленное окружение");
    fs::remove_file(marker)?;
    Ok(())
}
pub fn api(root: &Path, v: &Value) -> Result<Value> {
    let action = v["action"].as_str().unwrap_or("list");
    if action != "list" {
        let m = model(crate::arg(v, "id")?)?;
        ensure!(
            v["confirmed"] == true && matches!(action, "install" | "verify" | "runtime"),
            "Подтверди действие"
        );
        ensure!(
            action != "runtime"
                || (!voice_inference::enabled()
                    && matches!(m.runtime_id(), "vox" | "qwen" | "gigaam"))
        );
        let mut job = JOB.lock().unwrap();
        ensure!(
            !job.as_ref().is_some_and(|p| p.active)
                && !crate::STOP.load(std::sync::atomic::Ordering::Relaxed),
            "Уже идёт установка"
        );
        *job = Some(Progress {
            id: m.id.into(),
            active: true,
            message: "Подготовка".into(),
            ..Default::default()
        });
        let dir = root.to_owned();
        let action = action.to_owned();
        std::thread::spawn(move || {
            let result = match action.as_str() {
                "runtime" => install_env(&dir, m),
                "verify" => verify(&dir, m),
                _ => download(&dir, m),
            };
            update(|p| {
                p.active = false;
                p.error = result.is_err();
                p.message = match result {
                    Ok(()) if action == "runtime" => "Окружение установлено".into(),
                    Ok(()) => "Файлы проверены · SHA-256 совпадает".into(),
                    Err(e) => format!("{e:#}"),
                };
            });
        });
    }
    let job = JOB.lock().unwrap().clone();
    let items = MODELS
        .iter()
        .map(|m| {
            json!({
                "id":m.id, "name":m.name, "bytes":m.files().map(|a|a.bytes).sum::<u64>(),
                "needed":m.needed(root), "runtime":m.runtime(root),
                "canSetup":!m.env_ready(root), "guide":m.guide, "source":m.source().1
            })
        })
        .collect::<Vec<_>>();
    Ok(
        json!({"items":items,"job":job,"free":fs2::available_space(root)?,"native":voice_inference::enabled()}),
    )
}
fn verify(root: &Path, m: &Model) -> Result<()> {
    for a in m.files() {
        update(|p| p.message = format!("SHA-256 · {}", a.path));
        a.verify(&root.join(a.path))
            .with_context(|| format!("Проверь {}", a.path))?;
    }
    Ok(())
}
pub fn cli(root: &Path) -> Result<()> {
    let id = env::args().nth(3);
    match env::args().nth(2).as_deref() {
        Some("verify") => {
            for m in MODELS {
                if id.as_ref().is_none_or(|i| i == m.id) {
                    verify(root, m)?;
                    println!("{} SHA-256 OK", m.id)
                }
            }
            if let Some(id) = id {
                model(&id)?;
            }
        }
        Some("list") | None => println!("{}", api(root, &json!({}))?),
        _ => bail!("--models list | --models verify [id]"),
    }
    Ok(())
}
pub fn check_package() -> Result<()> {
    let exe = env::current_exe()?;
    let dir = exe.parent().unwrap();
    for file in [
        "voice-pack.exe",
        "opus-index.exe",
        ".env.example",
        "Play-Voice.cmd",
    ] {
        ensure!(dir.join(file).is_file(), "Нет {file}");
    }
    let workers: &[&str] = if dir.join("workers/voice-inference.exe").is_file() {
        &["voice-inference.exe", "onnxruntime.dll"]
    } else {
        &[
            "gigaam-worker.exe",
            "qwen-batch.exe",
            "emotion/Emotion.exe",
            "emotion/onnxruntime.dll",
        ]
    };
    for file in workers {
        ensure!(dir.join("workers").join(file).is_file(), "Нет {file}");
    }
    for m in MODELS {
        ensure!(m.files().count() > 0, "Нет файлов модели {}", m.id);
    }
    println!(
        "Voice Studio {} · Windows x64 · {} моделей",
        env!("CARGO_PKG_VERSION"),
        MODELS.len()
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn setup_is_owner_only_and_requires_confirmation() -> Result<()> {
        let d = tempfile::tempdir()?;
        let request = json!({"op":"models","action":"install","id":"speaker"});
        for role in ["editor", "reviewer"] {
            let user = crate::team::Author {
                id: "guest".into(),
                name: "guest".into(),
                role: role.into(),
            };
            assert!(crate::team::allow(&user, &request).is_err());
        }
        assert!(api(d.path(), &request).is_err());
        assert_eq!(missing(d.path()), 7);
        assert_eq!(fs::read_dir(d.path())?.count(), 0);
        Ok(())
    }
    #[test]
    fn manifest_is_bounded_and_unique() {
        let mut paths = std::collections::BTreeSet::new();
        for m in MODELS {
            assert!(m.base.starts_with("https://"));
            for a in m.files() {
                assert!(paths.insert(a.path) && !a.path.contains("..") && a.bytes > 0);
                assert!(a.sha.len() == 64 && a.sha.bytes().all(|c| c.is_ascii_hexdigit()));
            }
        }
        assert_eq!(paths.len(), 36);
        assert_eq!(model("qwen17").unwrap().runtime_id(), "qwen");
        assert_eq!(model("qwen17").unwrap().files().count(), 11);
        assert!(model("../malicious").is_err());
    }
    #[test]
    fn only_complete_verified_files_are_published() -> Result<()> {
        let d = tempfile::tempdir()?;
        let a = Asset {
            path: "test/weights/x",
            bytes: 3,
            sha: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        };
        for bad in ["ab", "abcd", "bad"] {
            assert!(save(d.path(), &a, bad.as_bytes()).is_err());
            assert!(!d.path().join(a.path).exists());
        }
        save(d.path(), &a, &b"abc"[..])?;
        assert!(save(d.path(), &a, &b"abc"[..]).is_err());
        a.verify(&d.path().join(a.path))?;
        assert!(directory(d.path(), Path::new("../escape")).is_err());
        Ok(())
    }
    #[test]
    #[ignore = "Creates an isolated GigaAM CPU environment with uv"]
    fn setup_gigaam() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = std::path::absolute(d.path())?;
        let m = model("gigaam")?;
        install_env(&root, m)?;
        assert!(m.env_ready(&root));
        assert!(install_env(&root, m).is_err());
        ensure!(
            Command::new("uv")
                .args(["pip", "check", "--python"])
                .arg(root.join("gigaam/runtime/Scripts/python.exe"))
                .status()?
                .success()
        );
        Ok(())
    }
    #[test]
    #[ignore = "Downloads public WeSpeaker weights to a temporary directory"]
    fn fetch_speaker() -> Result<()> {
        let d = tempfile::tempdir()?;
        let m = model("speaker")?;
        download(d.path(), m)?;
        assert_eq!(m.needed(d.path()), 0);
        verify(d.path(), m)
    }
}
