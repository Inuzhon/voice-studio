//! Local, resumable rough cuts. No paid calls or writes to the live manifest.
use super::*;
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};
use voice_analysis::similarity;
use voice_core::audio;
use voice_engine::qwen;
use voice_live::{Table, index, index_path};

fn idle() -> Result<()> {
    let mut cmd = Command::new("tasklist.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd.args(["/fo", "csv", "/nh"]).output()?;
    let list = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
    ensure!(
        out.status.success() && list.contains(".exe\""),
        "Не удалось проверить запущенные игры"
    );
    ensure!(!playing(&list), "Игра запущена. Qwen приостановлен.");
    Ok(())
}
fn playing(list: &str) -> bool {
    list.lines()
        .any(|s| s.starts_with("\"vodka.exe\"") || s.starts_with("\"victory.exe\""))
}
fn suitable(t: &str, ms: u32) -> bool {
    (500..=15000).contains(&ms)
        && (2..=190).contains(&t.chars().count())
        && t.chars().any(|c| matches!(c, 'А'..='я' | 'ё' | 'Ё'))
        && !t
            .chars()
            .any(|c| c.is_ascii_alphanumeric() || c.is_control() || "~[]{}<>%#".contains(c))
        && t.chars().count() as u32 * 1000 <= ms * 22 + 4000
}

const HEADER: &str = "priority\tmission\torder\tid\tms\tgroup\tlabel\tspeaker\ttext";

/// Never overwrite a curated queue. Priority is a journal hit, then the
/// selected chapter, then the rest of the translated catalogue in story order.
pub(super) fn queue(st: &Studio, dir: &Path, chapter: u8) -> Result<()> {
    let path = dir.join("local.tsv");
    ensure!(
        !path.try_exists()?,
        "Очередь уже есть. Укажи новую подборку."
    );
    let heard: HashSet<_> = voice_live::unresolved_misses(st)?
        .into_iter()
        .map(|m| m.id)
        .collect();
    let (book, _) = Table::load(&st.config.root.join("live"))?;
    let mut skip: HashSet<_> = book
        .entries
        .into_iter()
        .filter(|r| r.take.is_some())
        .map(|r| r.id)
        .collect();
    // Pending studio work and previous provider attempts stay on their original route.
    for entry in fs::read_dir(st.config.root.join("acting"))? {
        let file = entry?.path().join("locked-plan.json");
        if !file.try_exists()? {
            continue;
        }
        let data: Vec<Value> = serde_json::from_slice(&fs::read(file)?)?;
        skip.extend(
            data.iter()
                .filter_map(|v| v["id"].as_str().map(str::to_owned)),
        );
    }
    let project = st.project.lock().unwrap();
    let view = st.speakers.lock().unwrap().view(&project);
    let cast = roster(st, &view)?;
    let mut rows = vec![];
    for (pos, r) in st.catalog.rows.iter().enumerate() {
        if r.status != "single" || skip.contains(&r.id) || project.contains_key(&r.id) {
            continue;
        }
        let name = view.labels.get(&r.id).map_or("", |s| s.name.as_str());
        if cast[name]["eleven"] == true {
            continue;
        }
        let text = Draft::new(r).text;
        let ms = r.samples / 48;
        if !suitable(&text, ms)
            || name.contains(['\n', '\r', '\t'])
            || r.label.contains(['\t', '\n', '\r'])
        {
            continue;
        }
        let (rank, mission, group) = r.story.as_ref().map_or((257, 999, "-"), |s| {
            (
                if s.chapter == chapter {
                    1
                } else {
                    u16::from(s.chapter) + 2
                },
                s.number,
                s.group,
            )
        });
        let priority = if heard.contains(&r.id) { 0 } else { rank };
        rows.push((
            priority,
            mission,
            pos,
            format!(
                "{priority}\t{mission}\t{pos}\t{}\t{ms}\t{group}\t{}\t{name}\t{text}",
                r.id, r.label
            ),
        ));
    }
    rows.sort_unstable_by_key(|r| (r.0, r.1, r.2));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    {
        let mut writer = std::io::BufWriter::new(tmp.as_file_mut());
        writeln!(writer, "{HEADER}")?;
        for r in &rows {
            writeln!(writer, "{}", r.3)?;
        }
        writer.flush()?;
    }
    tmp.persist_noclobber(path)?;
    println!("В локальной очереди {}", rows.len());
    Ok(())
}

struct Job {
    id: String,
    text: String,
    reference: PathBuf,
    key: String,
    seed: u32,
}

fn prepare(st: &Studio, id: &str, text: &str) -> Result<Job> {
    let reference = st.original(id)?;
    let row = st.catalog.get(id)?;
    let pcm = audio::read(&reference)?;
    ensure!(
        pcm.len() == row.samples as usize && similarity::active(&pcm)? >= 400,
        "Мало речи в образце"
    );
    if !index_path(st, id)?.try_exists()? && row.ambient.is_none() {
        voice_live::build_index(id)?;
    }
    ensure!(
        !pauses::windows(&index(st, id)?, &pcm).is_empty(),
        "Нет места для речи"
    );
    let hash = blake3::hash(&fs::read(&reference)?);
    let key = blake3::hash(format!("qwen-17-v1:{id}:{hash}:{text}").as_bytes())
        .to_hex()
        .to_string();
    let seed = u32::from_str_radix(&key[..8], 16)?;
    Ok(Job {
        id: id.to_owned(),
        text: text.to_owned(),
        reference,
        key,
        seed,
    })
}

fn record(st: &Studio, folder: &Path, jobs: &[&Job]) -> Result<()> {
    let tmp = tempfile::tempdir_in(folder)?;
    let mut lines = String::new();
    for j in jobs {
        let path = j.reference.to_str().context("Путь к WAV")?;
        ensure!(!path.contains(['\t', '\n', '\r']));
        lines.push_str(&format!("{}\t{}\t{}\n", j.seed, path, j.text));
    }
    idle()?;
    let mut child = qwen::draft_worker(&st.config.root, tmp.path())?
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()?;
    let send = child
        .stdin
        .take()
        .context("Нет входа Qwen")?
        .write_all(lines.as_bytes());
    let result = loop {
        if let Some(status) = child.try_wait()? {
            break Ok(status);
        }
        std::thread::sleep(Duration::from_secs(3));
        if let Err(e) = idle() {
            let _ = child.kill();
            let _ = child.wait();
            break Err(e);
        }
    };
    for (i, j) in jobs.iter().enumerate() {
        let src = tmp.path().join(format!("{i}.wav"));
        if src.try_exists()? {
            voice_live::atomic(
                &folder.join(format!("{}.wav", j.key)),
                &fs::read(src)?,
                false,
            )?;
        }
    }
    send?;
    ensure!(
        result?.success(),
        "Проверь модуль qwen-batch и доступную память"
    );
    Ok(())
}

fn validate(st: &Studio, folder: &Path, j: &Job) -> Result<bool> {
    let wav = folder.join(format!("{}.wav", j.key));
    let mut v = checked::fit(st, folder, &j.id, &j.text, &wav, "wav")?;
    v["key"] = json!(j.key);
    v["seed"] = json!(j.seed);
    v["engine"] = json!(qwen::Variant::LargeCuda.name());
    v["source"] = json!(blake3::hash(&fs::read(&wav)?).to_string());
    if v["ok"] == true {
        let scores = similarity::compare(
            &st.config.root,
            &j.reference,
            &folder.join(format!("listen/{}.wav", j.id)),
        )?;
        v["similarity"] = json!(scores);
        if scores.active_ms < 900 || scores.cosine < 0.45 || scores.second.is_some_and(|s| s < 0.30)
        {
            v["ok"] = json!(false);
            v["reason"] = json!("voice");
        }
    }
    save(&folder.join(format!("{}.json", j.key)), &v)?;
    Ok(v["ok"] == true)
}

pub(super) fn run(st: &Studio, dir: &Path, n: usize, start: bool) -> Result<()> {
    ensure!(n <= 1000 && (!start || n > 0), "Размер партии от 1 до 1000");
    if start {
        idle()?;
    }
    let data = fs::read_to_string(dir.join("local.tsv"))?;
    let mut lines = data.lines();
    ensure!(lines.next() == Some(HEADER));
    let folder = dir.join("drafts");
    let (book, _) = Table::load(&st.config.root.join("live"))?;
    let mut skip: HashSet<_> = book
        .entries
        .iter()
        .filter(|r| r.take.is_some())
        .map(|r| r.id.clone())
        .collect();
    let project = st.project.lock().unwrap();
    skip.extend(project.keys().cloned());
    let view = st.speakers.lock().unwrap().view(&project);
    let cast = roster(st, &view)?;
    for (id, s) in &view.labels {
        if cast[s.name.as_str()]["eleven"] == true {
            skip.insert(id.clone());
        }
    }
    drop(project);
    let mut total = 0u64;
    let mut rows = vec![];
    for line in lines {
        let f: Vec<_> = line.splitn(9, '\t').collect();
        ensure!(
            f.len() == 9 && voice_live::hex(f[3], 24),
            "Неверная строка очереди"
        );
        let (id, t) = (f[3], f[8]);
        if !skip.insert(id.to_owned()) {
            continue;
        }
        let r = st.catalog.get(id)?;
        let ms = r.samples / 48;
        if r.status != "single"
            || r.label != f[6]
            || Draft::new(r).text.trim() != t
            || !suitable(t, ms)
        {
            continue;
        }
        total += u64::from(ms);
        rows.push((id, t));
    }
    println!(
        "Кандидаты {} · {:.1} ч · {:.1} ГиБ PCM 48 кГц без исходников и дублей",
        rows.len(),
        total as f64 / 3600000.,
        total as f64 * 96. / 1073741824.
    );
    if n == 0 {
        return Ok(());
    }
    fs::create_dir_all(&folder)?;
    let mut jobs = vec![];
    let mut errors = 0;
    for (id, t) in rows {
        if jobs.len() >= n {
            break;
        }
        if folder.join(format!("{id}.done")).try_exists()? {
            let last: String =
                serde_json::from_slice(&fs::read(folder.join(format!("{id}.done")))?)?;
            ensure!(voice_live::hex(&last, 64));
            let report: Value =
                serde_json::from_slice(&fs::read(folder.join(format!("{last}.json")))?)?;
            if report["id"] == id && report["text"] == t && report["key"] == last {
                continue;
            }
        }
        ensure!(
            fs2::available_space(dir)? > 8_000_000_000,
            "Осталось меньше 8 ГБ"
        );
        match prepare(st, id, t) {
            Ok(j) => jobs.push(j),
            Err(e) => {
                eprintln!("{id} {e:#}");
                errors += 1;
                if errors >= 20 && jobs.is_empty() {
                    bail!("Проверь доступность игровых архивов и opus-index")
                }
            }
        }
    }
    println!("Подготовлено {}, требуют проверки {errors}", jobs.len());
    ensure!(
        errors == 0 || !jobs.is_empty(),
        "Не удалось подготовить образцы"
    );
    if !start {
        return Ok(());
    }
    let mut good = 0;
    for chunk in jobs.chunks(12) {
        idle()?;
        ensure!(fs2::available_space(dir)? > 8_000_000_000);
        let fresh: Vec<_> = chunk
            .iter()
            .filter(|j| !folder.join(format!("{}.wav", j.key)).exists())
            .collect();
        if !fresh.is_empty() {
            record(st, &folder, &fresh)?;
        }
        for j in chunk {
            if validate(st, &folder, j)? {
                good += 1;
            }
            save(&folder.join(format!("{}.done", j.id)), &j.key)?;
        }
        println!("Прошли проверку {good} из {} запланированных", jobs.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn block_game() {
        assert!(playing("\"vodka.exe\",\"1\""));
        assert!(playing("\"victory.exe\",\"2\""));
        assert!(!playing("\"voice-studio.exe\",\"3\""));
    }
    #[test]
    fn safe_text() {
        assert!(suitable("Привет!", 1100));
        for s in ["~a~ Привет", "Go", "[крик]", "Тест\tфразы", "Номер 2", "А"]
        {
            assert!(!suitable(s, 1400));
        }
        assert!(!suitable("Слишком длинная фраза", 500));
    }
}
