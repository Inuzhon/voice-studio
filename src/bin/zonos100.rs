//! Paired CPU renders for cast100. The Studio database stays closed and no take is overwritten.
#[path = "../asr.rs"]
mod asr;
#[path = "zonos100/retry.rs"]
mod retry;
#[path = "../zonos.rs"]
#[allow(dead_code)]
mod zonos;

use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const SEED: &str = "7";
const THREADS: &str = "4";
const HEADROOM: &str = "6";

struct Row {
    actor: String,
    id: String,
    text: String,
    wav: PathBuf,
}

fn rows(root: &Path, name: &str) -> Result<Vec<Row>> {
    let data = fs::read_to_string(root.join(name))?;
    let mut lines = data.trim_start_matches('\u{feff}').lines();
    ensure!(
        lines.next() == Some("actor\tid\ttext\twav"),
        "{name}: заголовок"
    );
    let mut result = Vec::new();
    let mut ids = HashSet::new();
    for line in lines {
        let fields = line.split('\t').collect::<Vec<_>>();
        let [actor, id, text, file] = fields.as_slice() else {
            bail!("{name}: число полей")
        };
        ensure!(
            id.len() == 24 && id.bytes().all(|c| c.is_ascii_hexdigit()) && ids.insert(*id),
            "{name}: ID {id}"
        );
        let text = text.trim();
        ensure!(
            !actor.is_empty() && !text.is_empty() && text != "--request",
            "{name}: {id}"
        );
        let wav = root.join(file);
        ensure!(wav.is_file(), "{id}: {}", wav.display());
        result.push(Row {
            actor: actor.to_string(),
            id: id.to_string(),
            text: text.into(),
            wav,
        });
    }
    Ok(result)
}

fn publish(file: &Path, data: &[u8]) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(file.parent().unwrap())?;
    tmp.write_all(data)?;
    tmp.persist_noclobber(file)?;
    Ok(())
}

struct Settings<'a> {
    name: &'a str,
    seed: &'a str,
    cfg: &'a str,
    embedding: Option<PathBuf>,
}

fn render(
    model: &Path,
    output: &Path,
    settings: Settings<'_>,
    row: &Row,
    reference: &Row,
) -> Result<()> {
    let Settings {
        name: mode,
        seed,
        cfg,
        embedding,
    } = settings;
    let start = Instant::now();
    let stem = format!("{mode}/{}", row.id);
    let file = output.join(format!("{stem}.wav"));
    let meta = output.join("info").join(format!("{stem}.json"));
    let source = blake3::hash(&fs::read(&reference.wav)?).to_string();
    let mut request = serde_json::json!({"seed": seed, "headroom_db":HEADROOM,"ref":reference.id,
        "ref_hash":source,"text_hash":blake3::hash(row.text.as_bytes()).to_string()});
    let speaker = if let Some(path) = embedding {
        request["speaker_hash"] = serde_json::json!(blake3::hash(&fs::read(&path)?).to_string());
        request["cfg"] = serde_json::json!(cfg);
        path
    } else {
        output.join("emb").join(format!("{source}.npy"))
    };
    if file.try_exists()? {
        let record: serde_json::Value = serde_json::from_slice(&fs::read(&meta)?)?;
        ensure!(
            record["request"] == request
                && record["digest"] == blake3::hash(&fs::read(&file)?).to_string(),
            "Уже существует другой дубль"
        );
        println!("skip {stem}");
        return Ok(());
    }
    let temp = tempfile::tempdir_in(output)?;
    let dir = temp.path();
    let wav = dir.join("out.wav");
    let emb = dir.join("out.npy");
    let mut cmd = Command::new(model.join("build/Release/zonos3-cli.exe"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.arg(model.join("model/gguf/backbone-ptq.gguf"))
        .args(["--cpu", "--tts", &row.text])
        .arg(&wav)
        .args(["--seed", seed, "--headroom-db", HEADROOM])
        .env("SPK_THREADS", THREADS)
        .env("ZAC_THREADS", THREADS)
        .env("OMP_NUM_THREADS", THREADS);
    if cfg != "1" {
        cmd.args(["--cfg-scale", cfg]);
    }
    let cached = speaker.is_file();
    if cached {
        cmd.arg("--speaker-embedding").arg(&speaker);
    } else {
        cmd.arg("--clone")
            .arg(&reference.wav)
            .arg("--save-speaker-embedding")
            .arg(&emb);
    }
    let log = dir.join("stdout");
    let err = dir.join("stderr");
    let mut process = cmd
        .stdin(Stdio::null())
        .stdout(fs::File::create(&log)?)
        .stderr(fs::File::create(&err)?)
        .spawn()?;
    loop {
        if let Some(status) = process.try_wait()? {
            if !status.success() {
                bail!(
                    "{status}: {}",
                    String::from_utf8_lossy(&fs::read(err)?)
                        .lines()
                        .last()
                        .unwrap_or("")
                );
            }
            break;
        }
        if start.elapsed() > Duration::from_secs(180) {
            let _ = process.kill();
            let _ = process.wait();
            bail!("Превышено время ожидания");
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let log = fs::read_to_string(log)?;
    ensure!(
        log.contains(&format!("tts: \"{}\" -> prompt", row.text))
            && log.contains("speaker_rows=1,"),
        "Текст или голос не принят"
    );
    let eos = log
        .rsplit_once("eos_frame=")
        .and_then(|(_, value)| value.lines().next())
        .context("Нет eos_frame")?
        .trim()
        .parse::<i32>()?;
    let mut reader = hound::WavReader::open(&wav)?;
    let spec = reader.spec();
    ensure!(
        spec.channels == 1
            && spec.sample_rate == 44100
            && spec.bits_per_sample == 16
            && spec.sample_format == hound::SampleFormat::Int
            && reader.duration() > 0,
        "Некорректный WAV"
    );
    let seconds = f64::from(reader.duration()) / 44100.;
    let peak = reader
        .samples::<i16>()
        .try_fold(0u16, |peak, s| s.map(|x| peak.max(x.unsigned_abs())))?;
    if !cached {
        let vector = fs::read(&emb)?;
        ensure!(
            vector.len() == 896 && vector.starts_with(b"\x93NUMPY"),
            "Ошибка отпечатка"
        );
        publish(&speaker, &vector)?;
    }
    let bytes = fs::read(&wav)?;
    let elapsed = start.elapsed().as_secs_f64();
    let suspect = eos < 0
        || peak < 100
        || seconds * 30. < row.text.chars().filter(|c| c.is_alphabetic()).count() as f64;
    let record = serde_json::json!({"request":request, "seconds":seconds,"elapsed":elapsed,"peak":peak,
        "eos":eos,"suspect":suspect,"cached":cached,"digest":blake3::hash(&bytes).to_string()});
    if meta.try_exists()? {
        let old: serde_json::Value = serde_json::from_slice(&fs::read(&meta)?)?;
        ensure!(
            old["request"] == request && old["digest"] == record["digest"],
            "Не совпала предыдущая незавершённая запись"
        );
    } else {
        publish(&meta, &serde_json::to_vec(&record)?)?;
    }
    publish(&file, &bytes)?;
    println!(
        "{stem} {} ref={} {seconds:.2}s in {elapsed:.2}s eos={eos} suspect={suspect}",
        row.actor, reference.id
    );
    Ok(())
}

fn main() -> Result<()> {
    let root = std::path::absolute(
        std::env::args_os()
            .nth(1)
            .context("Укажите корневой каталог студии")?,
    )?;
    let model = root.join("zonos");
    let status = zonos::status(&model);
    ensure!(status.starts_with("OK"), "{status}");
    let inputs = root.join("cast100/sources");
    let output = root.join("cast100/zonos");
    let tests = rows(&inputs, "test.tsv")?;
    let refs = rows(&inputs, "refs.tsv")?;
    let mut fixed = HashMap::new();
    for item in &refs {
        fixed.entry(&item.actor).or_insert(item);
    }
    ensure!(
        tests.len() == 100 && tests.iter().all(|item| fixed.contains_key(&item.actor)),
        "Нужны 100 строк и образцы для каждого голоса"
    );
    for sub in ["line", "fixed", "info/line", "info/fixed", "emb"] {
        fs::create_dir_all(output.join(sub))?;
    }
    let lock = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(output.join("render.lock"))?;
    lock.try_lock().context("Уже идёт синтез")?;
    if let Some(arg) = std::env::args_os().nth(2) {
        ensure!(arg == "--retry", "Ожидается --retry");
        return retry::experiment(&root, &tests);
    }
    let mut failures = 0;
    for row in &tests {
        for (mode, reference) in [("line", row), ("fixed", fixed[&row.actor])] {
            let settings = Settings {
                name: mode,
                seed: SEED,
                cfg: "1",
                embedding: None,
            };
            if let Err(e) = render(&model, &output, settings, row, reference) {
                eprintln!("{mode}/{}: {e:#}", row.id);
                failures += 1;
            }
        }
    }
    ensure!(failures == 0, "Ошибок: {failures}");
    Ok(())
}
