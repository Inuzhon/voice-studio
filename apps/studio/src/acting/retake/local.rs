use super::*;
use std::io::Write;
use std::process::Stdio;

fn reference(s: &Session, line: &Line, round: u32) -> Result<PathBuf> {
    let root = &s.st.config.root;
    let dir = root.join("pause-sync").join(&s.base).join(&line.id);
    if round >= 2 && valid_role(&line.speaker) {
        let profile = root.join(format!("lead-cast/qwen/{}-prompt.wav", line.speaker));
        if profile.is_file()
            && (round == 3
                || (round == 2
                    && (line.neighbour
                        || dir
                            .join("original.wav")
                            .metadata()
                            .is_ok_and(|f| f.len() < 144_000))))
        {
            return Ok(profile);
        }
    }
    let original = if line.neighbour {
        root.join("clips").join(&line.id).join("original.wav")
    } else {
        dir.join("original.wav")
    };
    // The third, manually requested pass can help when both the old dub and
    // the untrimmed source sounded unlike the actor. Keep the game WAV intact.
    if round == 3 && original.is_file() {
        let pcm = voice_core::audio::read(&original)?;
        let active = select::speaker_audio(&pcm);
        if active.len() < pcm.len() && voice_analysis::similarity::active(&active).is_ok() {
            let file = s.dir.join(format!("local/references/{}-q3.wav", line.id));
            let bytes = voice_core::audio::encoded(&active)?;
            voice_live::atomic(&file, &bytes, true)?;
            return Ok(file);
        }
    }
    Ok(if !line.neighbour && round % 2 == 1 {
        dir.join("before.wav")
    } else {
        original
    })
}

pub(super) fn run(
    s: &Session,
    scope: &str,
    round: u32,
    limit: usize,
    stop: &dyn Fn() -> bool,
    progress: &dyn Fn(&str),
) -> Result<()> {
    ensure!(
        (1..=8).contains(&round)
            && limit > 0
            && matches!(scope, "near" | "other" | "story" | "all")
    );
    let root = &s.st.config.root;
    let folder = s.dir.join("local");
    fs::create_dir_all(&folder)?;
    ensure!(
        !folder.join("stop").exists(),
        "Локальная запись остановлена"
    );
    let mut list = vec![];
    let mut done = HashSet::new();
    if s.dir.join("results.json").exists() {
        let v = read(&s.dir.join("results.json"))?;
        ensure!(v["run"] == s.run && v["base"] == s.base);
        for r in v["rows"].as_array().into_iter().flatten() {
            if r["status"] == "ready" {
                done.insert(text(r, "id").to_owned());
            }
        }
    }
    for line in &s.lines {
        if !line.eligible(scope)
            || done.contains(&line.id)
            || (!line.neighbour
                && line.alternate.is_empty()
                && s.dir.join("alternatives.json").is_file())
        {
            continue;
        }
        let key = format!("{}-q{round}", line.id);
        let base = folder.join(&key);
        if base.with_extension("wav").exists() {
            ensure!(
                base.with_extension("json").is_file(),
                "Запись без текста {key}"
            );
            continue;
        }
        let job = line.job(round, String::new(), String::new());
        let reference = reference(s, line, round)?;
        if !reference.is_file() {
            continue;
        }
        let text = job.text.replace(['\t', '\r', '\n'], " ");
        let priority =
            if line.neighbour && (line.label.contains("SHIRT") || line.label.contains("PANTS")) {
                0
            } else if line.kind == "story" && !line.neighbour {
                1
            } else if line.neighbour {
                2
            } else {
                3
            };
        list.push((
            priority,
            text.chars().count(),
            key,
            text,
            reference,
            job.tuning.seed.unwrap(),
        ));
    }
    list.sort_by_key(|r| (r.0, r.1));
    list.truncate(limit.min(1000));
    if list.is_empty() {
        return Ok(());
    }
    let mut data = Vec::new();
    for (index, (_, _, key, text, reference, seed)) in list.iter().enumerate() {
        let record = folder.join(format!("{key}.json"));
        // Candle samples each line independently. PyTorch seeds a group of eight.
        let group = if voice_inference::enabled() { 1 } else { 8 };
        let meta = json!({"text":text,"seed":seed,"batchSeed":list[index/group*group].5,"batchIndex":index%group,
            "reference":blake3::hash(&fs::read(reference)?).to_string(),"model":"Qwen3-TTS 0.6B CPU"});
        save(&record, &meta)?;
        writeln!(data, "{key}\t{seed}\t{}\t{text}", reference.display())?;
    }
    let keys = list.iter().map(|r| r.2.as_str()).collect::<Vec<_>>();
    worker(root, &folder, &keys, data, stop, progress)
}

pub(super) fn scenes(s: &Session) -> Result<()> {
    let folder = s.dir.join("scenes-qwen");
    let raw = voice_live::bounded(&folder.join("queue.tsv"), 2 << 20)?;
    let mut keys = vec![];
    let mut data = Vec::new();
    for row in std::str::from_utf8(&raw)?
        .trim_start_matches('\u{feff}')
        .lines()
    {
        let (key, _) = row.split_once('\t').context("В очереди сцены нет ключа")?;
        ensure!(valid_role(key));
        if folder.join(format!("{key}.wav")).exists() {
            continue;
        }
        keys.push(key);
        writeln!(data, "{row}")?;
    }
    if keys.is_empty() {
        return Ok(());
    }
    worker(&s.st.config.root, &folder, &keys, data, &|| false, &|_| {})
}

fn worker(
    root: &Path,
    folder: &Path,
    list: &[&str],
    data: Vec<u8>,
    stop: &dyn Fn() -> bool,
    progress: &dyn Fn(&str),
) -> Result<()> {
    let mut cmd = voice_engine::qwen::generator(root, true)?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08004000);
    }
    println!("Qwen CPU · очередь {}", list.len());
    progress(&format!("Qwen · 0 из {}", list.len()));
    ensure!(!stop(), "Запись остановлена");
    let mut child = cmd
        .arg("--retake-cpu")
        .arg(folder)
        .env("CUDA_VISIBLE_DEVICES", "-1")
        .env("OMP_NUM_THREADS", "3")
        .env("MKL_NUM_THREADS", "3")
        .stdin(Stdio::piped())
        .spawn()?;
    let mut pipe = child.stdin.take().context("Qwen stdin")?;
    let written = std::thread::spawn(move || pipe.write_all(&data));
    let mut done = 0;
    loop {
        if stop() || folder.join("stop").is_file() {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Qwen остановлен");
        }
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "Qwen завершился с кодом {status}");
            written
                .join()
                .map_err(|_| anyhow::anyhow!("Поток Qwen прерван"))??;
            let missing = list
                .iter()
                .filter(|row| !folder.join(format!("{row}.wav")).is_file())
                .count();
            ensure!(
                missing == 0,
                "Qwen не вернул {missing} записей. Сохранил успешные дубли"
            );
            return Ok(());
        }
        let count = list
            .iter()
            .filter(|row| folder.join(format!("{row}.wav")).is_file())
            .count();
        if count != done {
            done = count;
            progress(&format!("Qwen · {done} из {}", list.len()));
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}
