//! Local-only worker. A process owns all model memory until a bounded idle timeout.
mod analysis;
mod audio;
mod gigaam;
mod synth;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read, Write},
    path::Path,
    sync::mpsc,
};
use voice_inference::{Model, Request};

#[derive(Default)]
struct Models {
    analysis: analysis::Analysis,
    synth: synth::Synth,
}

impl Models {
    fn execute(&mut self, root: &Path, request: &Request) -> Result<Value> {
        match request {
            Request::Speech { path } => self.analysis.speech(root, path),
            Request::Speaker { path } => self.analysis.speaker(root, path),
            Request::Emotion { path } => self.analysis.emotion(root, path),
            Request::Synth { model, .. } => {
                let _lock = if *model != Model::Vox {
                    Some(lock(root)?)
                } else {
                    None
                };
                self.synth.render(root, request)
            }
        }
    }
}

fn lock(root: &Path) -> Result<std::fs::File> {
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("qwen/single.lock"))?;
    fs2::FileExt::try_lock_exclusive(&f).context("Уже идёт синтез Qwen")?;
    Ok(f)
}

fn serve(root: &Path) -> Result<()> {
    const LIMIT: u64 = 128 * 1024;
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        loop {
            let mut line = String::new();
            match input.by_ref().take(LIMIT + 1).read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(n) if n as u64 > LIMIT => break,
                _ => {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut models = Models::default();
    while let Ok(line) = rx.recv_timeout(voice_inference::IDLE_TIMEOUT) {
        let result = serde_json::from_str(&line)
            .map_err(anyhow::Error::from)
            .and_then(|r| models.execute(root, &r));
        let response = result.unwrap_or_else(|e| json!({"error":format!("{e:#}")}));
        println!("VOICE1\t{response}");
        io::stdout().flush()?;
    }
    Ok(())
}

// Preserve the studio's cancellable draft and retake protocols. Only publish
// complete takes; keys never select a path outside the supplied directory.
fn queued(input: impl Read, dir: &Path, draft: bool) -> Result<Vec<Request>> {
    ensure!(dir.is_absolute() && dir.is_dir());
    if draft {
        ensure!(std::fs::read_dir(dir)?.next().is_none());
    }
    let limit = if draft { 65536 } else { 2097152 };
    let mut data = String::new();
    input.take(limit + 1).read_to_string(&mut data)?;
    ensure!(data.len() <= limit as usize && !data.is_empty());
    ensure!(data.lines().count() <= if draft { 16 } else { 1000 });
    let mut names = std::collections::BTreeSet::new();
    let mut requests = vec![];
    for (i, line) in data.lines().enumerate() {
        let mut fields = line.splitn(if draft { 3 } else { 4 }, '\t');
        let key = if draft {
            i.to_string()
        } else {
            fields.next().context("Нет ключа")?.to_owned()
        };
        ensure!(
            !key.is_empty()
                && key.len() <= 80
                && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                && names.insert(key.to_ascii_lowercase())
        );
        let seed = fields.next().context("Нет seed")?.parse()?;
        let path = Path::new(fields.next().context("Нет образца")?);
        let text = fields
            .next()
            .context("Нет текста")?
            .trim_start_matches('\u{feff}')
            .trim();
        ensure!(
            !text.is_empty() && text.len() <= 8192 && !text.contains('\0'),
            "Проверь текст реплики"
        );
        let output = dir.join(format!("{key}.wav"));
        ensure!(path.is_absolute() && path.is_file() && !output.try_exists()?);
        audio::check_reference(path)?;
        requests.push(Request::Synth {
            model: if draft { Model::Qwen17 } else { Model::Qwen },
            cuda: draft,
            reference: Some(path.into()),
            text: text.to_owned(),
            style: String::new(),
            seed,
            output,
        });
    }
    Ok(requests)
}

fn batch(root: &Path, dir: &Path, draft: bool) -> Result<()> {
    let requests = queued(io::stdin().lock(), dir, draft)?;
    let disk = if draft { 500_000_000 } else { 1_500_000_000 };
    ensure!(
        fs2::available_space(dir)? > disk,
        "Недостаточно места для серии"
    );
    let _lock = lock(root)?;
    #[cfg(windows)]
    ensure!(
        voice_inference::available_memory()? > (if draft { 18 } else { 10 }) << 30,
        "Недостаточно памяти для загрузки Qwen"
    );
    let mut engine = synth::Synth::default();
    for req in requests {
        if dir.join("stop").is_file() {
            break;
        }
        #[cfg(windows)]
        ensure!(
            voice_inference::available_memory()? > 3 << 30,
            "Для продолжения серии нужно 3 ГиБ памяти"
        );
        engine.render(root, &req)?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--check" {
        let _env = analysis::environment()?;
        println!(
            "voice-inference {} CUDA={}",
            env!("CARGO_PKG_VERSION"),
            cfg!(feature = "cuda")
        );
        return Ok(());
    }
    let root = Path::new(args.first().context("Нужен каталог данных")?);
    ensure!(
        root.is_absolute() && root.is_dir(),
        "Проверь каталог данных"
    );
    match (args.get(1).and_then(|s| s.to_str()), args.len()) {
        (Some("--serve"), 2) => serve(root),
        (Some("--draft-17-cuda"), 3) => batch(root, Path::new(&args[2]), true),
        (Some("--retake-cpu"), 3) => batch(root, Path::new(&args[2]), false),
        _ => bail!("voice-inference <data> --serve | --check"),
    }
}

#[test]
fn validate_whole_queue_before_synthesis() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let sample = temp.path().join("voice.wav");
    audio::publish(&sample, 24000, &[0.1; 8000])?;
    let dest = temp.path().join("out");
    std::fs::create_dir(&dest)?;
    let row = format!("42\t{}\tДобрый день.\n", sample.display());
    let valid = format!("take-1\t{row}");
    for bad in [
        format!("../out\t{row}"),
        format!("{valid}TAKE-1\t{row}"),
        format!("{valid}take-2\t1\t{}\t \n", sample.display()),
        valid.repeat(1001),
    ] {
        assert!(queued(bad.as_bytes(), &dest, false).is_err());
    }
    let jobs = queued(valid.as_bytes(), &dest, false)?;
    assert!(matches!(&jobs[..], [Request::Synth {
        model: Model::Qwen, cuda: false, seed: 42, output, ..
    }] if output == &dest.join("take-1.wav")));
    assert!(queued(row.repeat(17).as_bytes(), &dest, true).is_err());
    let jobs = queued(row.repeat(16).as_bytes(), &dest, true)?;
    assert!(matches!(&jobs[15], Request::Synth {
        model: Model::Qwen17, cuda: true, seed: 42, output, ..
    } if output == &dest.join("15.wav")));
    assert!(std::fs::read_dir(&dest)?.next().is_none());
    std::fs::write(dest.join("take-1.wav"), b"keep")?;
    assert!(queued(valid.as_bytes(), &dest, false).is_err());
    assert!(queued(row.as_bytes(), &dest, true).is_err());
    assert_eq!(std::fs::read(dest.join("take-1.wav"))?, b"keep");
    Ok(())
}
