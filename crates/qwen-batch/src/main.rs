//! CPU benchmark and single-line rendering with the official qwen-tts package.
use anyhow::{Context, Result, ensure};
use pyo3::{
    prelude::*,
    types::{PyDict, PyList},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(Debug)]
struct Row {
    id: String,
    actor: String,
    text: String,
    wav: PathBuf,
}
#[test]
#[ignore = "Needs the Studio Python runtime, QWEN_STUDIO_ROOT and QWEN_TEST_RUNTIME=cpu or cuda"]
fn offline_runtime_and_weights() -> Result<()> {
    let root = PathBuf::from(std::env::var("QWEN_STUDIO_ROOT")?).join("qwen");
    let runtime = std::env::var("QWEN_TEST_RUNTIME")?;
    ensure!(matches!(runtime.as_str(), "cuda" | "cpu"));
    ensure!(std::env::var("CUDA_VISIBLE_DEVICES")? == "-1");
    Python::attach(|py| -> Result<()> {
        let torch = py.import("torch")?;
        let cuda = !torch.getattr("version")?.getattr("cuda")?.is_none();
        ensure!(cuda == (runtime == "cuda"), "Wrong PyTorch build");
        eprintln!(
            "torch {} / torchaudio {}",
            torch.getattr("__version__")?,
            py.import("torchaudio")?.getattr("__version__")?
        );
        py.import("qwen_tts")?.getattr("Qwen3TTSModel")?;
        let open = py.import("safetensors")?.getattr("safe_open")?;
        for large in [false, true] {
            let dir = Variant { large, cuda }.weights(&root);
            for path in ["model.safetensors", "speech_tokenizer/model.safetensors"] {
                let f = open.call1((dir.join(path).to_string_lossy(), "pt", "cpu"))?;
                let count = f.call_method0("keys")?.len()?;
                ensure!(count > 0);
                eprintln!(
                    "{} {path} {count} tensors",
                    if large { "1.7B" } else { "0.6B" }
                );
            }
        }
        Ok(())
    })
}

#[test]
fn variant_separates_model_and_device() {
    let root = Path::new("qwen");
    for (flag, dir, cuda) in [
        ("--single", "weights", false),
        ("--single-cuda", "weights", true),
        ("--single-17", "weights-1.7b", false),
        ("--single-17-cuda", "weights-1.7b", true),
    ] {
        let variant = Variant::single(flag).unwrap();
        assert_eq!(variant.weights(root), root.join(dir));
        assert_eq!(variant.cuda, cuda);
    }
    assert_eq!(Variant::single("--single-unknown"), None);
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Variant {
    large: bool,
    cuda: bool,
}

impl Variant {
    fn single(flag: &str) -> Option<Self> {
        let (large, cuda) = match flag {
            "--single" => (false, false),
            "--single-17" => (true, false),
            "--single-cuda" => (false, true),
            "--single-17-cuda" => (true, true),
            _ => return None,
        };
        Some(Self { large, cuda })
    }

    fn weights(self, root: &Path) -> PathBuf {
        root.join(if self.large {
            "weights-1.7b"
        } else {
            "weights"
        })
    }
}
fn read(path: &Path) -> Result<Vec<Row>> {
    let tsv = fs::read_to_string(path)?;
    let mut lines = tsv.trim_start_matches('\u{feff}').lines();
    ensure!(lines.next() == Some("actor\tid\ttext\twav"), "Bad header");
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for row in lines {
        let v: Vec<_> = row.split('\t').collect();
        ensure!(
            v.len() == 4
                && v[1].len() == 24
                && v[1].bytes().all(|b| b.is_ascii_hexdigit())
                && seen.insert(v[1].to_lowercase()),
            "Bad row or duplicate ID"
        );
        let wav = PathBuf::from(v[3]);
        ensure!(
            wav.is_absolute()
                && wav.is_file()
                && v[0].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && !v[2].trim().is_empty(),
            "Bad source"
        );
        result.push(Row {
            id: v[1].into(),
            actor: v[0].into(),
            text: v[2].trim().into(),
            wav,
        });
    }
    Ok(result)
}
fn verify(path: &Path) -> Result<u32> {
    let mut wav = hound::WavReader::open(path)?;
    let s = wav.spec();
    let n = wav.duration();
    ensure!(
        s.sample_rate == 24_000
            && s.channels == 1
            && s.bits_per_sample == 16
            && s.sample_format == hound::SampleFormat::Int
            && (4800..=720000).contains(&n),
        "Invalid audio {}",
        path.display()
    );
    let mut peak = 0;
    for x in wav.samples::<i16>() {
        peak = peak.max(x?.unsigned_abs());
    }
    ensure!(peak >= 100, "Silent audio");
    Ok(n)
}
fn memory(required_gib: u64) -> Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: the OS writes to an initialized, correctly sized structure.
        ensure!(
            unsafe { GlobalMemoryStatusEx(&mut status) } != 0,
            "Windows memory status"
        );
        ensure!(
            status.ullAvailPageFile > required_gib * (1 << 30),
            "Windows commit headroom {} MiB, physical memory free {} MiB, need >{required_gib} GiB commit",
            status.ullAvailPageFile >> 20,
            status.ullAvailPhys >> 20
        );
    }
    Ok(())
}
// Torch can hold the calling thread inside its kernels for a long time.
// Only expensive work is guarded; publication happens outside this scope so
// a low-memory exit cannot interrupt a marker or a timings line.
fn guarded<T>(work: impl FnOnce() -> PyResult<T>) -> PyResult<T> {
    std::thread::scope(|scope| {
        let (done, signal) = std::sync::mpsc::channel::<()>();
        scope.spawn(move || {
            let start = Instant::now();
            while matches!(
                signal.recv_timeout(std::time::Duration::from_millis(250)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                if let Err(e) = memory(2) {
                    eprintln!("Stopped Qwen to free memory: {e}");
                    std::process::exit(75);
                }
                if start.elapsed().as_secs() >= 600 {
                    eprintln!("Qwen timed out after ten minutes");
                    std::process::exit(124);
                }
            }
        });
        let result = work();
        drop(done);
        result
    })
}
struct Engine<'py> {
    net: Bound<'py, PyAny>,
    torch: Bound<'py, PyModule>,
    sound: Bound<'py, PyModule>,
    prompts: HashMap<PathBuf, Bound<'py, PyAny>>,
}
impl<'py> Engine<'py> {
    fn load(py: Python<'py>, root: &Path, variant: Variant) -> PyResult<Self> {
        let torch = py.import("torch")?;
        torch.call_method1("set_num_threads", (4,))?;
        torch.call_method1("set_num_interop_threads", (1,))?;
        let kw = PyDict::new(py);
        if variant.cuda {
            let cuda = torch.getattr("cuda")?;
            if !cuda.call_method0("is_available")?.is_truthy()?
                || !cuda.call_method0("is_bf16_supported")?.is_truthy()?
            {
                return Err(pyo3::exceptions::PyRuntimeError::new_err(
                    "CUDA с BF16 недоступна. Выбери CPU.",
                ));
            }
            let free = cuda
                .call_method0("mem_get_info")?
                .get_item(0)?
                .extract::<u64>()?;
            let needed = if variant.large { 6 } else { 4 };
            if (free >> 30) < needed {
                return Err(pyo3::exceptions::PyRuntimeError::new_err(format!(
                    "Для Qwen нужно {needed} ГиБ свободной видеопамяти, доступно {} МиБ. Выбери CPU или освободи карту.",
                    free >> 20
                )));
            }
        }
        let device = if variant.cuda { "cuda:0" } else { "cpu" };
        kw.set_item("device_map", device)?;
        kw.set_item("dtype", torch.getattr("bfloat16")?)?;
        kw.set_item("local_files_only", true)?;
        kw.set_item("attn_implementation", "sdpa")?;
        let net = py
            .import("qwen_tts")?
            .getattr("Qwen3TTSModel")?
            .call_method(
                "from_pretrained",
                (variant.weights(root).to_string_lossy(),),
                Some(&kw),
            )?;
        let actual = net.getattr("device")?.str()?.to_string();
        if actual != device {
            return Err(pyo3::exceptions::PyRuntimeError::new_err(format!(
                "Вместо {device} загружено {actual}"
            )));
        }
        eprintln!(
            "Qwen3-TTS {} device={actual}",
            if variant.large { "1.7B" } else { "0.6B" }
        );
        Ok(Self {
            net,
            torch,
            sound: py.import("soundfile")?,
            prompts: HashMap::new(),
        })
    }
    fn generate(
        &mut self,
        rows: &[&Row],
        refs: &[&Row],
        seed: u32,
        cache: bool,
        temp: &Path,
    ) -> PyResult<()> {
        let py = self.net.py();
        let prompts = PyList::empty(py);
        for r in refs {
            if let Some(p) = self.prompts.get(&r.wav) {
                prompts.append(p)?;
            } else {
                let kw = PyDict::new(py);
                kw.set_item("ref_audio", r.wav.to_string_lossy())?;
                kw.set_item("x_vector_only_mode", true)?;
                let p = self
                    .net
                    .call_method("create_voice_clone_prompt", (), Some(&kw))?
                    .get_item(0)?;
                prompts.append(&p)?;
                if cache {
                    self.prompts.insert(r.wav.clone(), p);
                }
            }
        }
        let kw = PyDict::new(py);
        kw.set_item("text", rows.iter().map(|r| &r.text).collect::<Vec<_>>())?;
        kw.set_item("language", "Russian")?;
        kw.set_item("voice_clone_prompt", prompts)?;
        kw.set_item("max_new_tokens", 240)?;
        self.torch.call_method1("manual_seed", (seed,))?;
        let y = self
            .net
            .call_method("generate_voice_clone", (), Some(&kw))?;
        let wavs = y.get_item(0)?;
        let sr = y.get_item(1)?;
        for i in 0..rows.len() {
            let dest = temp.join(format!("{i}.wav"));
            self.sound.call_method1(
                "write",
                (dest.to_string_lossy(), wavs.get_item(i)?, &sr, "PCM_16"),
            )?;
        }
        Ok(())
    }
}
fn number(hash: &blake3::Hash) -> u32 {
    u32::from_le_bytes(hash.as_bytes()[..4].try_into().unwrap()) & 0x7fff_ffff
}

fn single_text(input: impl Read) -> Result<String> {
    let mut bytes = Vec::new();
    input.take(8193).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 8192, "Текст превышает 8192 байта UTF-8");
    let raw = std::str::from_utf8(&bytes).context("Нужен текст в UTF-8")?;
    let text = raw.trim_start_matches('\u{feff}').trim();
    ensure!(
        !text.is_empty() && !text.contains('\0'),
        "Пустая или некорректная реплика"
    );
    Ok(text.to_owned())
}

fn check_reference(path: &Path) -> Result<()> {
    let info = path.metadata().context("Образец не найден")?;
    ensure!(
        info.is_file() && info.len() <= 52 * 1024 * 1024,
        "Нужен файл WAV до 52 МиБ"
    );
    let mut reader = hound::WavReader::open(path).context("Не удалось прочитать WAV образца")?;
    let spec = reader.spec();
    ensure!(
        (1..=2).contains(&spec.channels)
            && (8_000..=192_000).contains(&spec.sample_rate)
            && (spec.sample_rate.div_ceil(5)..=spec.sample_rate * 30).contains(&reader.duration()),
        "Нужен образец WAV длительностью 0,2–30 с, моно или стерео, 8–192 кГц"
    );
    let mut peak = 0.0f32;
    match spec.sample_format {
        hound::SampleFormat::Int => {
            ensure!(
                [8, 16, 24, 32].contains(&spec.bits_per_sample),
                "Ожидается PCM WAV"
            );
            let scale = (1u32 << (spec.bits_per_sample - 1)) as f32;
            for value in reader.samples::<i32>() {
                peak = peak.max((value? as f32 / scale).abs());
            }
        }
        hound::SampleFormat::Float => {
            ensure!(spec.bits_per_sample == 32, "Ожидается float32 WAV");
            for value in reader.samples::<f32>() {
                let value = value?;
                ensure!(value.is_finite(), "Повреждённые отсчёты WAV");
                peak = peak.max(value.abs());
            }
        }
    }
    ensure!(peak >= 0.0001, "Образец содержит тишину");
    Ok(())
}

fn single_lock(root: &Path) -> Result<File> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("single.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock).context("Уже идёт одиночный синтез Qwen")?;
    Ok(lock)
}

fn publish(wav: &Path, dest: &Path) -> Result<u32> {
    let samples = verify(wav)?;
    // Both names are on the same volume. A concurrent writer always wins
    // over this operation, since hard_link never replaces its destination.
    fs::hard_link(wav, dest).context("Не удалось создать новый WAV дубля")?;
    Ok(samples)
}

fn single(root: &Path, reference: &Path, dest: &Path, seed: u32, variant: Variant) -> Result<()> {
    ensure!(
        dest.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("wav")),
        "Укажи новый WAV для дубля"
    );
    ensure!(!dest.try_exists()?, "Файл дубля уже существует");
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    ensure!(parent.is_dir(), "Папка дубля не найдена");
    let text = single_text(std::io::stdin().lock())?;
    check_reference(reference)?;
    let _lock = single_lock(root)?;
    ensure!(
        fs2::available_space(parent)? > 10_000_000,
        "Недостаточно места для дубля"
    );
    memory(if variant.large { 18 } else { 14 })?;
    let temp = tempfile::tempdir_in(parent)?;
    let row = Row {
        id: String::new(),
        actor: String::new(),
        text,
        wav: reference.to_owned(),
    };
    Python::attach(|py| -> Result<()> {
        let mut engine =
            guarded(|| Engine::load(py, root, variant)).inspect_err(|e| e.print(py))?;
        memory(2)?;
        guarded(|| engine.generate(&[&row], &[&row], seed, false, temp.path()))
            .inspect_err(|e| e.print(py))?;
        Ok(())
    })?;
    let samples = publish(&temp.path().join("0.wav"), dest)?;
    println!("single samples={samples} rate=24000 seed={seed}");
    Ok(())
}

// An isolated directory is shared with the studio. The worker can only write
// numbered files there, and loads the model once per bounded batch.
fn queued(input: impl Read) -> Result<Vec<(Row, u32)>> {
    let mut text = String::new();
    input.take(65537).read_to_string(&mut text)?;
    ensure!(!text.is_empty() && text.len() <= 65536 && text.lines().count() <= 16);
    text.lines()
        .map(|line| {
            let mut fields = line.splitn(3, '\t');
            let seed = fields.next().context("Нет seed")?.parse()?;
            let wav = PathBuf::from(fields.next().context("Нет образца")?);
            ensure!(wav.is_absolute());
            let text = single_text(fields.next().context("Нет текста")?.as_bytes())?;
            Ok((
                Row {
                    id: String::new(),
                    actor: String::new(),
                    text,
                    wav,
                },
                seed,
            ))
        })
        .collect()
}

fn drafts(root: &Path, dir: &Path, variant: Variant) -> Result<()> {
    let rows = queued(std::io::stdin().lock())?;
    ensure!(dir.is_absolute() && fs::read_dir(dir)?.next().is_none());
    for (r, _) in &rows {
        check_reference(&r.wav)?;
    }
    let _lock = single_lock(root)?;
    ensure!(fs2::available_space(dir)? > 500_000_000);
    memory(18)?;
    Python::attach(|py| -> Result<()> {
        let mut engine =
            guarded(|| Engine::load(py, root, variant)).inspect_err(|e| e.print(py))?;
        for (i, (row, seed)) in rows.iter().enumerate() {
            memory(2)?;
            let temp = tempfile::tempdir_in(dir)?;
            guarded(|| engine.generate(&[row], &[row], *seed, false, temp.path()))
                .inspect_err(|e| e.print(py))?;
            publish(&temp.path().join("0.wav"), &dir.join(format!("{i}.wav")))?;
        }
        Ok(())
    })
}

#[test]
fn draft_bounds() {
    for s in ["", "1\tfile.wav\ttext", "1\t", "bad"] {
        assert!(queued(s.as_bytes()).is_err());
    }
    let path = std::env::current_dir().unwrap().join("sample.wav");
    let row = format!("52\t{}\tРеплика.\n", path.display());
    assert_eq!(queued(row.repeat(16).as_bytes()).unwrap().len(), 16);
    assert!(queued(row.repeat(17).as_bytes()).is_err());
}

// The studio owns the scripts and the approval state. Keep the model warm
// across small, independently recoverable groups, on CPU unless explicitly selected.
fn retakes(root: &Path, dir: &Path, variant: Variant) -> Result<()> {
    let mut input = String::new();
    std::io::stdin()
        .lock()
        .take(2_097_153)
        .read_to_string(&mut input)?;
    ensure!(input.len() <= 2_097_152 && dir.is_absolute() && dir.is_dir());
    let mut rows = vec![];
    let mut names = HashSet::new();
    for line in input.lines() {
        let (key, rest) = line.split_once('\t').context("Нет номера записи")?;
        ensure!(
            key.len() <= 80
                && !key.is_empty()
                && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                && names.insert(key)
        );
        let dest = dir.join(format!("{key}.wav"));
        ensure!(!dest.try_exists()?);
        let (row, seed) = queued(rest.as_bytes())?.pop().context("Нет задания")?;
        check_reference(&row.wav)?;
        rows.push((row, seed, dest));
    }
    ensure!((1..=1000).contains(&rows.len()) && fs2::available_space(dir)? > 1_500_000_000);
    let _lock = single_lock(root)?;
    memory(if variant.large { 18 } else { 10 })?;
    Python::attach(|py| -> Result<()> {
        let mut engine =
            guarded(|| Engine::load(py, root, variant)).inspect_err(|e| e.print(py))?;
        if !variant.cuda {
            engine.torch.call_method1("set_num_threads", (3,))?;
        }
        let mut count = 0;
        for batch in rows.chunks(if variant.cuda { 4 } else { 8 }) {
            if dir.join("stop").is_file() {
                break;
            }
            memory(3)?;
            let tmp = tempfile::tempdir_in(dir)?;
            let start = Instant::now();
            let group = batch.iter().map(|(r, _, _)| r).collect::<Vec<_>>();
            guarded(|| engine.generate(&group, &group, batch[0].1, false, tmp.path()))
                .inspect_err(|e| e.print(py))?;
            for (i, (_, _, dest)) in batch.iter().enumerate() {
                if let Err(e) = publish(&tmp.path().join(format!("{i}.wav")), dest) {
                    eprintln!("Отклонён WAV {i}: {e}");
                }
                count += 1;
            }
            println!(
                "{count}/{} · {} мс",
                rows.len(),
                start.elapsed().as_millis()
            );
        }
        Ok(())
    })
}

fn main() -> Result<()> {
    let a: Vec<_> = std::env::args().skip(1).collect();
    let queue = a.get(1).is_some_and(|s| s == "--draft-17-cuda");
    let retake = a
        .get(1)
        .is_some_and(|s| matches!(s.as_str(), "--retake-cpu" | "--retake-17-cuda"));
    let single_mode = a.get(1).and_then(|s| {
        Variant::single(if queue || s == "--retake-17-cuda" {
            "--single-17-cuda"
        } else if retake {
            "--single"
        } else {
            s
        })
    });
    let is_single = single_mode.is_some();
    let variant = single_mode.unwrap_or_default();
    ensure!(
        !a.is_empty()
            && ((is_single && a.len() == if queue || retake { 3 } else { 5 })
                || a[1..]
                    .iter()
                    .all(|s| ["--dry-run", "--first", "--fixed"].contains(&s.as_str()))),
        "qwen-batch <voice-studio> [--dry-run] [--first] [--fixed] | --single[-17][-cuda] <reference.wav> <output.wav> <seed u32>"
    );
    let dry = a.iter().any(|s| s == "--dry-run");
    let only_first = a.iter().any(|s| s == "--first");
    let only_fixed = a.iter().any(|s| s == "--fixed");
    let data = Path::new(&a[0]);
    let root = data.join("qwen");
    let bench = data.join("cast100");
    let weights = variant.weights(&root);
    let bytes = if variant.large {
        3_857_413_744
    } else {
        1_829_344_272
    };
    ensure!(
        data.is_absolute()
            && weights.join("model.safetensors").metadata()?.len() == bytes
            && weights
                .join("speech_tokenizer/model.safetensors")
                .metadata()?
                .len()
                == 682293092,
        "Invalid Qwen weights"
    );
    ensure!(
        std::env::var("CUDA_VISIBLE_DEVICES").as_deref()
            == Ok(if variant.cuda { "0" } else { "-1" })
            && std::env::var("HF_HUB_OFFLINE").as_deref() == Ok("1"),
        "Check CUDA_VISIBLE_DEVICES and HF_HUB_OFFLINE"
    );
    if retake {
        return retakes(&root, Path::new(&a[2]), variant);
    }
    if queue {
        return drafts(&root, Path::new(&a[2]), variant);
    }
    if is_single {
        let seed = a[4]
            .parse::<u32>()
            .context("Нужен seed от 0 до 4294967295")?;
        return single(&root, Path::new(&a[2]), Path::new(&a[3]), seed, variant);
    }
    let tests = read(&bench.join("sources/test.tsv"))?;
    let refs = read(&bench.join("sources/refs.tsv"))?;
    let mut fixed = HashMap::new();
    for r in &refs {
        fixed.entry(&r.actor).or_insert(r);
    }
    let mut actors = BTreeMap::new();
    for r in &tests {
        actors.entry(&r.actor).or_insert_with(Vec::new).push(r);
    }
    ensure!(
        actors.len() == 5
            && actors
                .iter()
                .all(|(k, v)| v.len() == 20 && fixed.contains_key(k)),
        "Expected 5 x 20 sources with references"
    );
    let mut jobs = vec![];
    let mut skipped = 0;
    for mode in ["fixed", "line"] {
        if mode == "line" && (only_fixed || only_first) {
            break;
        }
        let folder = bench.join("qwen").join(mode);
        for i in 0..if only_first { 1 } else { 20 } {
            let rows = actors.values().map(|v| v[i]).collect::<Vec<_>>();
            let prompts = rows
                .iter()
                .map(|&r| if mode == "line" { r } else { fixed[&r.actor] })
                .collect::<Vec<_>>();
            let mut ids = blake3::Hasher::new();
            for row in &rows {
                ids.update(row.id.as_bytes());
            }
            let seed = number(&ids.finalize());
            let mut hasher = blake3::Hasher::new();
            hasher.update(format!("qwen-tts-0.1.1/cpu-bf16/ru/xvec/240/{mode}/{seed}").as_bytes());
            for (r, p) in rows.iter().zip(&prompts) {
                hasher.update(format!("\n{}\n{}\n{}", r.id, r.text, p.id).as_bytes());
                hasher.update_reader(File::open(&p.wav)?)?;
            }
            let digest = hasher.finalize().to_hex().to_string();
            let marker = root.join(format!("{mode}-{i}.blake3"));
            if marker.exists() {
                ensure!(
                    fs::read_to_string(&marker)? == digest,
                    "Changed reference or text in {mode} group {i}"
                );
            }
            let mut pending = false;
            for r in &rows {
                let dest = folder.join(format!("{}.wav", r.id));
                if dest.exists() {
                    ensure!(marker.is_file(), "Unknown existing output");
                    verify(&dest)?;
                    skipped += 1;
                } else {
                    pending = true;
                }
            }
            if pending {
                jobs.push((mode, folder.clone(), i, rows, prompts, seed, marker, digest));
            }
        }
    }
    println!("pending groups={} verified={skipped}", jobs.len());
    if dry || jobs.is_empty() {
        return Ok(());
    }
    ensure!(fs2::available_space(&root)? > 1_000_000_000, "Low disk");
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("batch.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock)?;
    ensure!(!root.join("STOP").exists(), "Stopped before loading");
    memory(14)?;
    let started = Instant::now();
    Python::attach(|py| -> Result<()> {
        let mut engine =
            guarded(|| Engine::load(py, &root, Variant::default())).inspect_err(|e| e.print(py))?;
        println!("Loaded in {:.3}s", started.elapsed().as_secs_f64());
        let mut log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join("timings.tsv"))?;
        if log.metadata()?.len() == 0 {
            writeln!(
                log,
                "mode\tactor\tid\treference\tseed\tsamples\tgroup\tgroup_ms"
            )?;
        }
        for (mode, folder, i, rows, prompts, seed, marker, digest) in jobs {
            ensure!(!root.join("STOP").exists(), "Stopped before group");
            memory(2)?;
            fs::create_dir_all(&folder)?;
            ensure!(
                folder.canonicalize()?.starts_with(data.canonicalize()?),
                "Unsafe output"
            );
            let temp = tempfile::tempdir_in(&root)?;
            let timer = Instant::now();
            println!("Starting {mode} group {}", i + 1);
            guarded(|| engine.generate(&rows, &prompts, seed, mode == "fixed", temp.path()))
                .inspect_err(|e| e.print(py))?;
            let group_ms = timer.elapsed().as_millis();
            if !marker.exists() {
                File::create_new(marker)?.write_all(digest.as_bytes())?;
            }
            for (j, (r, p)) in rows.iter().zip(&prompts).enumerate() {
                let file = temp.path().join(format!("{j}.wav"));
                let dest = folder.join(format!("{}.wav", r.id));
                if dest.exists() {
                    continue;
                }
                let n = verify(&file)?;
                fs::hard_link(file, dest)?;
                writeln!(
                    log,
                    "{mode}\t{}\t{}\t{}\t{seed}\t{n}\t{i}\t{group_ms}",
                    r.actor, r.id, p.id
                )?;
            }
            println!(
                "{mode} {}/20 group_ms={group_ms} total={:.1}s",
                i + 1,
                started.elapsed().as_secs_f64()
            );
            std::io::stdout().flush()?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stdin_is_bounded_and_utf8_only() -> Result<()> {
        assert_eq!(single_text("\u{feff}  Ого!  \r\n".as_bytes())?, "Ого!");
        assert_eq!(single_text("я".repeat(4096).as_bytes())?.len(), 8192);
        assert!(single_text("я".repeat(4097).as_bytes()).is_err());
        assert!(single_text(&[0xff, 0x80][..]).is_err());
        assert!(single_text(&b" \n"[..]).is_err());
        assert!(single_text(&b"x\0y"[..]).is_err());
        Ok(())
    }

    #[test]
    fn single_requests_are_independent_of_batch_lock() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let batch = File::create(dir.path().join("batch.lock"))?;
        fs2::FileExt::try_lock_exclusive(&batch)?;
        let first = single_lock(dir.path())?;
        assert!(single_lock(dir.path()).is_err());
        drop(first);
        single_lock(dir.path())?;
        Ok(())
    }

    #[test]
    fn reject_empty_audio_and_preserve_existing_output() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let audio = dir.path().join("reference.wav");
        let output = dir.path().join("take.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 24_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        for value in [0i16, 200i16] {
            let mut wav = hound::WavWriter::create(&audio, spec)?;
            for _ in 0..5250 {
                wav.write_sample(value)?;
            }
            wav.finalize()?;
            if value == 0 {
                assert!(check_reference(&audio).is_err());
                assert!(publish(&audio, &output).is_err());
                assert!(!output.exists());
            }
        }
        check_reference(&audio)?;
        fs::write(&output, b"keep")?;
        assert!(publish(&audio, &output).is_err());
        assert_eq!(fs::read(&output)?, b"keep");
        assert_eq!(publish(&audio, &dir.path().join("new.wav"))?, 5250);
        Ok(())
    }
    #[test]
    fn guard_releases_when_call_returns() {
        assert_eq!(guarded(|| Ok(42)).unwrap(), 42);
    }
    #[test]
    fn check_header_ids_and_wav() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.tsv");
        let audio = dir.path().join("sound.wav");
        let mut w = hound::WavWriter::create(
            &audio,
            hound::WavSpec {
                channels: 1,
                sample_rate: 24000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for _ in 0..5200 {
            w.write_sample(150i16)?;
        }
        w.finalize()?;
        assert_eq!(verify(&audio)?, 5200);
        let s = "actor\tid\ttext\twav\n";
        let row = format!(
            "VC_A\tabcdef012345abcdef012345\tПривет!\t{}\n",
            audio.display()
        );
        fs::write(&path, format!("{s}{row}"))?;
        assert_eq!(read(&path)?[0].text, "Привет!");
        fs::write(&path, format!("{s}{row}{row}"))?;
        assert!(read(&path).is_err());
        fs::write(
            &path,
            format!("{s}{}", row.replace("abcdef012345abcdef012345", "../bad")),
        )?;
        assert!(read(&path).is_err());
        Ok(())
    }
}
