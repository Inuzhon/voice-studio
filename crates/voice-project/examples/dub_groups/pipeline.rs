//! Run the source-based Studio tools side by side with a running editor.
use super::*;
use std::process::Command;

fn check(mut cmd: Command) -> Result<()> {
    let code = cmd
        .status()
        .with_context(|| cmd.get_program().to_string_lossy().to_string())?;
    ensure!(
        code.success(),
        "Ошибка {} · {code}",
        cmd.get_program().to_string_lossy()
    );
    Ok(())
}
fn exe(dir: &Path, name: &str) -> Result<PathBuf> {
    let binary = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    ensure!(
        binary.is_file() && !binary.is_symlink(),
        "Сначала соберите {name}"
    );
    Ok(binary)
}
pub(super) fn scan(args: &[String], dry: bool) -> Result<()> {
    let [name, edition, rest @ ..] = args else {
        bail!(
            "--dedup voice-dedup-<имя> <отчёт> [--trial номер] [--infer N] [--report] [--dry-run]"
        )
    };
    ensure!(
        name.starts_with("voice-dedup-")
            && key(name)
            && key(edition)
            && !name.bytes().any(|b| b.is_ascii_uppercase())
    );
    let mut trial = None;
    let mut infer = None;
    let mut report_only = false;
    let mut it = rest.iter();
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--trial" if trial.is_none() => {
                trial = Some(it.next().context("Укажите номер")?.as_str())
            }
            "--infer" if infer.is_none() => {
                infer = Some(
                    it.next()
                        .context("Ограничьте число слепков")?
                        .parse::<usize>()?,
                )
            }
            "--report" if !report_only => report_only = true,
            _ => bail!("Неизвестный или повторный аргумент {flag}"),
        }
    }
    ensure!(!(report_only && infer.is_some()));
    let infer = infer.unwrap_or(0);
    ensure!(infer <= 30000);
    let paths = Paths::load()?;
    let bench = paths.bench.canonicalize()?;
    let root = root_file(&bench, "voice-studio")?;
    let dir = bench.join(name);
    if let Some(t) = trial {
        ensure!(
            t.len() == 16
                && t.bytes().all(|b| b.is_ascii_hexdigit())
                && bench
                    .join(format!("voice-retake-trials/{t}/routes.json"))
                    .is_file(),
            "Нет выбранной пробы"
        );
    }
    if report_only {
        return run(name, edition, trial, dry);
    }
    ensure!(
        !dir.is_symlink() && (!dir.try_exists()? || dir.canonicalize()? == dir),
        "Проверьте выходной каталог"
    );
    ensure!(dry || !dir.join(edition).try_exists()?, "Имя отчёта занято");
    let app = std::env::current_exe()?;
    let examples = app.parent().context("Папка утилит")?;
    let opus = exe(examples.parent().context("Папка сборки")?, "opus-index")?;
    let police = exe(examples, "police_text")?;
    let voice = exe(examples, "voice_prints")?;
    ensure!(
        root.join("chase/speechmap/events.tsv").is_file()
            && root.join("chase/index/ambient-map.tsv").is_file(),
        "Нет исходной карты реплик и грамматики переговоров"
    );
    println!("Результат {name}/{edition} · новых слепков до {infer} · синтез отключён");
    if dry {
        return Ok(());
    }
    ensure!(
        fs2::available_space(&bench)?
            > if infer > 0 {
                10_000_000_000
            } else {
                2_000_000_000
            },
        "Проверьте свободное место"
    );
    fs::create_dir_all(&dir)?;
    let guard = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("pipeline.lock"))?;
    guard
        .try_lock()
        .context("Расчёт в этом каталоге уже запущен")?;
    let audio = |stage: &str| {
        let mut c = Command::new(&opus);
        c.args(["--audio-hashes", name, stage]);
        check(c)
    };
    audio("all")?;
    let mut c = Command::new(police);
    c.arg(root.join("chase"))
        .arg(&dir)
        .arg("--audio")
        .arg(dir.join("audio-ambient.tsv"));
    if dir.join("heli-text-0-fuzzy32.tsv").is_file() {
        c.arg("--heli-fuzzy")
            .arg(dir.join("heli-text-0-fuzzy32.tsv"));
    }
    if dir.join("police.json").is_file() {
        c.arg("--replace");
    }
    check(c)?;
    let mut c = Command::new(voice);
    c.arg(&root).arg(&dir);
    if infer > 0 {
        compare::prepare(name, false)?;
        audio("voices")?;
        c.env("CUDA_VISIBLE_DEVICES", "-1")
            .env("HF_HUB_OFFLINE", "1")
            .env("OMP_NUM_THREADS", "2")
            .env("MKL_NUM_THREADS", "2");
        c.arg("--manifest").arg(dir.join("voice-ready.tsv"));
        c.arg("--infer")
            .arg(infer.to_string())
            .arg("--priority")
            .arg(dir.join("voice-needed.tsv"))
            .arg("--extra")
            .arg(dir.join("voice-wav"));
    }
    check(c)?;
    run(name, edition, trial, false)
}
