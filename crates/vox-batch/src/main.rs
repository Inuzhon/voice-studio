//! Offline comparison of two VoxCPM2 reference strategies. Only this process
//! owns the model. The studio, its project and the source WAVs remain untouched.
use anyhow::{Context, Result, anyhow, ensure};
use pyo3::{prelude::*, types::PyDict};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};
use voice_speech::asr;

#[derive(Debug)]
struct Line {
    actor: String,
    id: String,
    text: String,
    wav: PathBuf,
}

struct Continuation {
    prompt: Line,
    source: &'static str,
    targets: Vec<String>,
}

// The last three test lines stay out of prompt selection, even when a
// previous experiment happened to score them well.
fn continuation(
    bench: &Path,
    rows: &[&Line],
    asr_root: Option<&Path>,
) -> Result<Option<Continuation>> {
    ensure!(rows.len() == 20, "Expected exactly 20 lines per role");
    for source in ["line", "fixed"] {
        for row in &rows[..17] {
            let wav = bench
                .join("vox")
                .join(source)
                .join(format!("{}.wav", row.id));
            let samples =
                verify(&wav).with_context(|| format!("Missing or invalid {}", wav.display()))?;
            if !(72_000..=288_000).contains(&samples) {
                continue;
            }
            let result = bench
                .join("metrics/vox")
                .join(source)
                .join(&row.id)
                .join("result.json");
            let heard = if let Some(root) = asr_root
                && !result.exists()
            {
                let transcript = asr::transcribe(root, &wav, &row.text)?;
                println!("GigaAM · {source}/{} · exact={}", row.id, transcript.exact);
                transcript.text
            } else {
                let data: serde_json::Value = serde_json::from_slice(
                    &fs::read(&result)
                        .with_context(|| format!("Waiting for {}", result.display()))?,
                )?;
                data["heard"].as_str().unwrap_or_default().to_owned()
            };
            if heard.is_empty() || asr::words(&heard) != asr::words(&row.text) {
                continue;
            }
            return Ok(Some(Continuation {
                prompt: Line {
                    actor: row.actor.clone(),
                    id: row.id.clone(),
                    text: row.text.clone(),
                    wav,
                },
                source,
                targets: rows[17..].iter().map(|r| r.id.clone()).collect(),
            }));
        }
    }
    Ok(None)
}

fn read_tsv(path: &Path) -> Result<Vec<Line>> {
    let source = fs::read_to_string(path).with_context(|| path.display().to_string())?;
    let mut rows = source.trim_start_matches('\u{feff}').lines();
    ensure!(
        rows.next() == Some("actor\tid\ttext\twav"),
        "Expected actor/id/text/wav in {}",
        path.display()
    );
    let mut seen = HashSet::new();
    let mut result = vec![];
    for (i, row) in rows.enumerate() {
        let fields = row.split('\t').collect::<Vec<_>>();
        let [actor, id, text, file] = fields.as_slice() else {
            return Err(anyhow!("Invalid TSV row {}", i + 2));
        };
        ensure!(
            id.len() == 24
                && id.bytes().all(|b| b.is_ascii_hexdigit())
                && seen.insert(id.to_ascii_lowercase()),
            "Bad or duplicate id at row {}",
            i + 2
        );
        let wav = PathBuf::from(file);
        ensure!(wav.is_absolute() && wav.is_file(), "Missing WAV for {id}");
        ensure!(
            !actor.is_empty() && !text.trim().is_empty() && text.chars().count() <= 1500,
            "Invalid line {id}"
        );
        result.push(Line {
            actor: actor.to_string(),
            id: id.to_string(),
            text: text.split_whitespace().collect::<Vec<_>>().join(" "),
            wav,
        });
    }
    ensure!(
        (1..=500).contains(&result.len()),
        "Unexpected row count {}",
        result.len()
    );
    Ok(result)
}

fn seed(id: &str) -> u32 {
    let mut bytes = [0; 4];
    bytes.copy_from_slice(&blake3::hash(id.as_bytes()).as_bytes()[..4]);
    u32::from_le_bytes(bytes) & 0x7fff_ffff
}

fn verify(wav: &Path) -> Result<u32> {
    let mut f = hound::WavReader::open(wav)?;
    let spec = f.spec();
    let n = f.duration();
    ensure!(
        spec.sample_format == hound::SampleFormat::Int
            && spec.channels == 1
            && spec.sample_rate == 48000
            && spec.bits_per_sample == 16
            && (4800..=48_000 * 90).contains(&n),
        "Unexpected WAV {wav:?}"
    );
    let mut peak = 0;
    for s in f.samples::<i16>() {
        peak = peak.max(s?.unsigned_abs());
    }
    ensure!(peak >= 100, "Silent output {wav:?}");
    Ok(n)
}

struct Engine<'py> {
    net: Bound<'py, PyAny>,
    torch: Bound<'py, PyModule>,
    sound: Bound<'py, PyModule>,
    cache: HashMap<PathBuf, Bound<'py, PyAny>>,
}

impl<'py> Engine<'py> {
    fn load(py: Python<'py>, root: &Path, device: &str) -> PyResult<Self> {
        let torch = py.import("torch")?;
        torch.call_method1("set_num_threads", (4,))?;
        let options = PyDict::new(py);
        options.set_item("device", device)?;
        options.set_item("voxcpm_model_path", root.join("weights").to_string_lossy())?;
        options.set_item("enable_denoiser", false)?;
        options.set_item("optimize", false)?;
        let model = py
            .import("voxcpm")?
            .getattr("VoxCPM")?
            .call((), Some(&options))?;
        Ok(Self {
            net: model.getattr("tts_model")?,
            torch,
            sound: py.import("soundfile")?,
            cache: HashMap::new(),
        })
    }

    fn generate(
        &mut self,
        line: &Line,
        reference: &Path,
        continuation: Option<&Continuation>,
        wav: &Path,
        cache_reference: bool,
        steps: usize,
    ) -> PyResult<()> {
        let py = self.net.py();
        let prompt = if let Some(tensor) = self.cache.get(reference) {
            tensor.clone()
        } else {
            let kwargs = PyDict::new(py);
            kwargs.set_item("reference_wav_path", reference.to_string_lossy())?;
            if let Some(ru) = continuation {
                kwargs.set_item("prompt_wav_path", ru.prompt.wav.to_string_lossy())?;
                // The model concatenates prompt_text + target_text verbatim.
                kwargs.set_item("prompt_text", format!("{} ", ru.prompt.text))?;
            }
            let tensor = self
                .net
                .call_method("build_prompt_cache", (), Some(&kwargs))?;
            if cache_reference {
                self.cache.insert(reference.into(), tensor.clone());
            }
            tensor
        };
        // The same diffusion seed is applied after encoding either reference.
        self.torch.call_method1("manual_seed", (seed(&line.id),))?;
        let args = PyDict::new(py);
        args.set_item("target_text", &line.text)?;
        args.set_item("prompt_cache", prompt)?;
        args.set_item("inference_timesteps", steps)?;
        args.set_item("cfg_value", 2.)?;
        args.set_item("max_len", 4096)?;
        args.set_item("retry_badcase", true)?;
        let result = self
            .net
            .call_method("generate_with_prompt_cache", (), Some(&args))?;
        let data = result
            .get_item(0)?
            .call_method1("squeeze", (0,))?
            .call_method0("cpu")?
            .call_method0("numpy")?;
        self.sound
            .call_method1("write", (wav.to_string_lossy(), data, 48000, "PCM_16"))?;
        Ok(())
    }
}

#[cfg(windows)]
fn check_resources(device: &str, loading: bool) -> Result<()> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        },
    };
    // SAFETY: All buffers are owned and the snapshot is closed before returning.
    unsafe {
        let mut mem = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        ensure!(GlobalMemoryStatusEx(&mut mem) != 0, "Cannot check memory");
        let gib = mem.ullAvailPageFile >> 30;
        ensure!(
            gib >= if loading { 22 } else { 2 },
            "Low commit headroom ({gib} GiB)"
        );
        if device == "cuda" {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            ensure!(snap != INVALID_HANDLE_VALUE, "Cannot check game activity");
            let mut item = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let first = Process32FirstW(snap, &mut item);
            let mut ok = first;
            let mut running = false;
            while ok != 0 {
                let end = item
                    .szExeFile
                    .iter()
                    .position(|&x| x == 0)
                    .unwrap_or(item.szExeFile.len());
                let name = String::from_utf16_lossy(&item.szExeFile[..end]);
                if name.eq_ignore_ascii_case("victory.exe")
                    || name.eq_ignore_ascii_case("vodka.exe")
                {
                    running = true;
                    break;
                }
                ok = Process32NextW(snap, &mut item);
            }
            CloseHandle(snap);
            ensure!(first != 0 && !running, "GPU reserved for the game");
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    ensure!(
        args.len() >= 3,
        "vox-batch <voice-studio data> cuda|cpu both|line|fixed [--group ACTOR] [--limit N] [--steps N] [--trial LABEL | --ru-continuation [--recognize-missing]] [--dry-run]"
    );
    let root = Path::new(&args[0]);
    ensure!(
        root.is_absolute()
            && root.join("vox/weights/model.safetensors").metadata()?.len() == 4_580_080_592,
        "Wrong data root"
    );
    let device = &args[1];
    let mode = &args[2];
    ensure!(
        ["cuda", "cpu"].contains(&device.as_str())
            && ["both", "line", "fixed"].contains(&mode.as_str()),
        "Unknown device or mode"
    );
    let mut dry = false;
    let mut steps = 10;
    let mut limit = 100;
    let bench = root.join("cast100");
    let mut source = bench.join("sources");
    let mut out = bench.join("vox");
    let mut ru_mode = false;
    let mut recognize = false;
    let mut rest = args[3..].iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--dry-run" => dry = true,
            "--ru-continuation" => ru_mode = true,
            "--recognize-missing" => recognize = true,
            "--trial" => {
                let label = rest.next().context("Missing trial label")?;
                ensure!(
                    !label.eq_ignore_ascii_case("ru")
                        && (1..=48).contains(&label.len())
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
                    "Bad trial label"
                );
                out = bench.join(format!("vox-{label}"));
            }
            "--group" => {
                let name = rest.next().context("Missing actor")?;
                ensure!(
                    name.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
                    "Bad actor code"
                );
                source.push(name);
            }
            "--limit" => limit = rest.next().context("Missing limit")?.parse::<usize>()?,
            "--steps" => steps = rest.next().context("Missing steps")?.parse::<usize>()?,
            _ => return Err(anyhow!("Unknown argument {arg}")),
        }
    }
    ensure!(
        (1..=100).contains(&limit) && (4..=30).contains(&steps),
        "Invalid limit or steps"
    );
    let test = read_tsv(&source.join("test.tsv"))?;
    let refs = read_tsv(&source.join("refs.tsv"))?;
    let mut prompts = HashMap::new();
    ensure!(
        !recognize || ru_mode,
        "Recognition is only for Russian prompts"
    );
    let asr_root = (recognize && !dry).then(|| root.join("gigaam"));
    #[cfg(windows)]
    if asr_root.is_some() {
        check_resources(device, true)?;
    }
    if ru_mode {
        ensure!(
            out == bench.join("vox") && steps == 10 && limit == 100,
            "Russian experiment requires default settings and no trial label"
        );
        out = bench.join("vox-ru");
        let mut roles = std::collections::BTreeMap::new();
        for row in &test {
            roles.entry(&row.actor).or_insert_with(Vec::new).push(row);
        }
        let mut waiting = false;
        for (actor, rows) in roles {
            match continuation(&bench, &rows, asr_root.as_deref()) {
                Ok(Some(ru)) => {
                    println!(
                        "{actor} · prompt {}/{} · targets {}",
                        ru.source,
                        ru.prompt.id,
                        ru.targets.join(",")
                    );
                    prompts.insert(actor, ru);
                }
                Ok(None) => println!("{actor} · no eligible Russian prompt"),
                Err(e) => {
                    eprintln!("{actor} · {e:#}");
                    waiting = true;
                }
            }
        }
        ensure!(
            !waiting,
            "Missing inputs, rerun when measurements are complete"
        );
        ensure!(!prompts.is_empty(), "No eligible Russian prompt");
    }
    let mut actors = HashMap::new();
    for row in &refs {
        actors.entry(&row.actor).or_insert(row);
    }
    let mut tasks = vec![];
    let mut skipped = 0;
    for line in test.iter().take(limit) {
        let ru = prompts.get(&line.actor);
        if ru_mode && !ru.is_some_and(|p| p.targets.contains(&line.id)) {
            continue;
        }
        let fixed = if let Some(p) = ru {
            &p.prompt
        } else {
            *actors
                .get(&line.actor)
                .context("Actor missing from refs.tsv")?
        };
        for (strategy, reference) in [("line", line), ("fixed", fixed)] {
            if mode != "both" && mode != strategy {
                continue;
            }
            let folder = out.join(strategy);
            let dest = folder.join(format!("{}.wav", line.id));
            let marker = folder.join(format!("{}.blake3", line.id));
            let mut hasher = blake3::Hasher::new();
            hasher.update(
                format!(
                    "vox-2.0.3\n{steps}\n{}\n{}\n{}",
                    line.id, line.text, reference.id
                )
                .as_bytes(),
            );
            hasher.update_reader(File::open(&reference.wav)?)?;
            if let Some(p) = ru {
                hasher.update(
                    format!("\nru-v1\n{}\n{}\n{}", p.source, p.prompt.id, p.prompt.text).as_bytes(),
                );
                hasher.update_reader(File::open(&p.prompt.wav)?)?;
            }
            let digest = hasher.finalize().to_hex().to_string();
            if marker.exists() {
                ensure!(
                    fs::read_to_string(&marker)? == digest,
                    "Changed settings or reference for {dest:?}"
                );
            }
            if dest.exists() {
                ensure!(marker.is_file(), "Unidentified output {dest:?}");
                verify(&dest)?;
                skipped += 1;
            } else {
                tasks.push((line, strategy, reference, dest, marker, digest));
            }
        }
    }
    let n = tasks.len();
    println!(
        "{device} · steps={steps} · cfg=2 · actors={} · pending={n} · verified={skipped}",
        actors.len()
    );
    if dry || n == 0 {
        return Ok(());
    }
    ensure!(
        fs2::available_space(root)? > 1_000_000_000,
        "Need 1 GB free disk"
    );
    fs::create_dir_all(&out)?;
    ensure!(
        out.canonicalize()?.starts_with(root.canonicalize()?),
        "Unsafe output path"
    );
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(out.join("batch.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock).context("Another batch is active")?;
    #[cfg(windows)]
    check_resources(device, true)?;
    let start = Instant::now();
    Python::attach(|py| -> Result<()> {
        let mut engine =
            Engine::load(py, &root.join("vox"), device).inspect_err(|e| e.print(py))?;
        let mut timings = OpenOptions::new()
            .create(true)
            .append(true)
            .open(out.join("timings.tsv"))?;
        if timings.metadata()?.len() == 0 {
            writeln!(
                timings,
                "mode\tactor\tid\treference\tseed\tsteps\tsamples\telapsed_ms\tdevice{}",
                if ru_mode {
                    "\tprompt\tprompt_source"
                } else {
                    ""
                }
            )?;
        }
        println!("Loaded in {:.2}s", start.elapsed().as_secs_f64());
        let mut failed = 0;
        for (i, (line, strategy, reference, dest, marker, digest)) in tasks.into_iter().enumerate()
        {
            ensure!(!out.join("STOP").exists(), "Stopped by STOP marker");
            if strategy == "line" && device == "cpu" && out.join("TO_CUDA").is_file() {
                println!("Switch requested at pair boundary");
                return Ok(());
            }
            #[cfg(windows)]
            check_resources(device, false)?;
            let folder = dest.parent().context("Missing output folder")?;
            fs::create_dir_all(folder)?;
            ensure!(
                folder.canonicalize()?.starts_with(out.canonicalize()?),
                "Unsafe folder"
            );
            let tmp = tempfile::tempdir_in(folder)?;
            let wav = tmp.path().join("audio.wav");
            let since = Instant::now();
            let ru = prompts.get(&line.actor);
            let generated = engine
                .generate(line, &reference.wav, ru, &wav, strategy == "fixed", steps)
                .inspect_err(|e| e.print(py))
                .map_err(anyhow::Error::from)
                .and_then(|_| verify(&wav));
            let samples = match generated {
                Ok(n) => n,
                Err(err) => {
                    failed += 1;
                    eprintln!("Failed {strategy}/{} · {err:#}", line.id);
                    ensure!(failed < 3, "Three failed syntheses");
                    continue;
                }
            };
            if !marker.exists() {
                File::create_new(marker)?.write_all(digest.as_bytes())?;
            }
            fs::hard_link(wav, &dest)?;
            let ms = since.elapsed().as_millis();
            writeln!(
                timings,
                "{strategy}\t{}\t{}\t{}\t{}\t{steps}\t{samples}\t{ms}\t{device}{}",
                line.actor,
                line.id,
                reference.id,
                seed(&line.id),
                ru.map(|p| format!("\t{}\t{}", p.prompt.id, p.source))
                    .unwrap_or_default()
            )?;
            println!(
                "{}/{n} · {strategy} · {} · {} · {samples} samples · {ms} ms",
                i + 1,
                line.actor,
                line.id
            );
            std::io::stdout().flush()?;
        }
        ensure!(failed == 0, "Failed {failed} outputs, rerun to fill gaps");
        println!("Done in {:.2}s", start.elapsed().as_secs_f64());
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_selection_waits_for_earlier_results_and_holds_out_last_three() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let rows: Vec<_> = (1..=20)
            .map(|i| Line {
                actor: "actor".to_string(),
                id: format!("{i:024x}"),
                text: "Ёж, уже здесь?".to_string(),
                wav: PathBuf::new(),
            })
            .collect();
        let selected: Vec<_> = rows.iter().collect();
        let folder = dir.path().join("vox/line");
        fs::create_dir_all(&folder)?;
        let source = folder.join("example.wav");
        let mut wav = hound::WavWriter::create(
            &source,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for _ in 0..72_000 {
            wav.write_sample(150i16)?;
        }
        wav.finalize()?;
        for row in &rows[..2] {
            fs::copy(&source, folder.join(format!("{}.wav", row.id)))?;
        }
        let metric = |n: usize, heard: &str| -> Result<()> {
            let path = dir.path().join("metrics/vox/line").join(&rows[n].id);
            fs::create_dir_all(&path)?;
            fs::write(
                path.join("result.json"),
                serde_json::json!({"heard":heard}).to_string(),
            )?;
            Ok(())
        };
        metric(1, "еж уже здесь")?;
        assert!(continuation(dir.path(), &selected, None).is_err());
        metric(0, "пропуск слов")?;
        let ru = continuation(dir.path(), &selected, None)?.unwrap();
        assert_eq!(ru.prompt.id, rows[1].id);
        assert_eq!(ru.source, "line");
        assert_eq!(
            ru.targets,
            [
                rows[17].id.clone(),
                rows[18].id.clone(),
                rows[19].id.clone()
            ]
        );
        Ok(())
    }

    #[test]
    fn tsv_preserves_russian_and_rejects_repeated_or_malformed_ids() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.tsv");
        let header = "\u{feff}actor\tid\ttext\twav\r\n";
        let id = "a00000000000000000000000";
        let row = format!("LC_AA\t{id}\t  Ёж   уже здесь? \t{}\r\n", path.display());
        fs::write(&path, format!("{header}{row}"))?;
        let data = read_tsv(&path)?;
        assert_eq!(data[0].text, "Ёж уже здесь?");
        assert_eq!(seed(&data[0].id), seed(id));
        assert_ne!(seed(id), seed("b00000000000000000000000"));
        fs::write(&path, format!("{header}{row}{}", row.to_uppercase()))?;
        assert!(read_tsv(&path).is_err());
        fs::write(&path, format!("{header}{}", row.replace(id, "../invalid")))?;
        assert!(read_tsv(&path).is_err());
        Ok(())
    }

    #[test]
    fn wav_validation_checks_format_signal_and_length() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for (i, (hz, samples, amplitude, expected)) in [
            (48_000, 4800, 100i16, true),
            (24_000, 4800, 100, false),
            (48_000, 4799, 100, false),
            (48_000, 4800, 0, false),
        ]
        .into_iter()
        .enumerate()
        {
            let path = dir.path().join(format!("{i}.wav"));
            let mut wav = hound::WavWriter::create(
                &path,
                hound::WavSpec {
                    channels: 1,
                    sample_rate: hz,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                },
            )?;
            for _ in 0..samples {
                wav.write_sample(amplitude)?;
            }
            wav.finalize()?;
            assert_eq!(verify(&path).is_ok(), expected);
        }
        Ok(())
    }
}
