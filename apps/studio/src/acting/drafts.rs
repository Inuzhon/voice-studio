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
use voice_project::catalog::Entry;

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
const IMPORT_HEADER: &str =
    "priority\tmission\torder\tid\tms\tgroup\tlabel\tspeaker\ttext\treplace";

// An old local.tsv must never gain permission to replace a newly imported take.
pub(super) fn replacements(data: &str) -> Result<BTreeMap<&str, &str>> {
    let mut rows = data.lines();
    let mut imports = BTreeMap::new();
    match rows.next() {
        Some(HEADER) => return Ok(imports),
        Some(IMPORT_HEADER) => (),
        _ => bail!("Неверный заголовок очереди"),
    }
    for row in rows {
        let fields: Vec<_> = row.split('\t').collect();
        ensure!(
            fields.len() == 10 && voice_live::hex(fields[3], 24),
            "Неверная строка очереди"
        );
        if fields[9] != "-" {
            ensure!(
                voice_live::hex(fields[9], 32) && imports.insert(fields[3], fields[9]).is_none(),
                "Неверный или повторный импорт в очереди"
            );
        }
    }
    Ok(imports)
}

pub(super) fn current(entry: Option<&Entry>, expected: Option<&&str>, text: &str) -> bool {
    match (entry, expected) {
        (None, None) => true,
        (Some(e), Some(&id)) => e.replaceable_import() == Some(id) && e.draft.text.trim() == text,
        _ => false,
    }
}

fn locked_lines(root: &Path) -> Result<HashSet<String>> {
    let mut locked = HashSet::new();
    for entry in fs::read_dir(root.join("acting"))? {
        let file = entry?.path().join("locked-plan.json");
        if file.try_exists()? {
            let data: Vec<Value> = serde_json::from_slice(&fs::read(file)?)?;
            locked.extend(
                data.iter()
                    .filter_map(|v| v["id"].as_str().map(str::to_owned)),
            );
        }
    }
    Ok(locked)
}

/// Never overwrite a curated queue. Priority is a journal hit, then the
/// selected chapter, then the rest of the translated catalogue in story order.
pub(super) fn queue(st: &Studio, dir: &Path, chapter: u8, imported: bool) -> Result<()> {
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
    let live: HashSet<_> = book
        .entries
        .into_iter()
        .filter(|r| r.take.is_some())
        .map(|r| r.id)
        .collect();
    // Pending studio work and previous provider attempts stay on their original route.
    let locked = locked_lines(&st.config.root)?;
    let project = st.project.lock().unwrap();
    let view = st.speakers.lock().unwrap().view(&project);
    let cast = roster(st, &view)?;
    let mut rows = vec![];
    for (pos, r) in st.catalog.rows.iter().enumerate() {
        if r.status != "single" || locked.contains(&r.id) {
            continue;
        }
        let entry = project.get(&r.id);
        let replace = entry
            .and_then(Entry::replaceable_import)
            .filter(|_| imported);
        if live.contains(&r.id) || (entry.is_some() && replace.is_none()) {
            continue;
        }
        let name = view.labels.get(&r.id).map_or("", |s| s.name.as_str());
        if cast[name]["eleven"] == true {
            continue;
        }
        let text = Draft::new(r).text;
        let ms = r.samples / 48;
        if !current(entry, replace.as_ref(), &text)
            || !suitable(&text, ms)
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
            replace,
        ));
    }
    rows.sort_unstable_by_key(|r| (r.0, r.1, r.2));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    {
        let mut writer = std::io::BufWriter::new(tmp.as_file_mut());
        writeln!(writer, "{}", if imported { IMPORT_HEADER } else { HEADER })?;
        for r in &rows {
            if imported {
                writeln!(writer, "{}\t{}", r.3, r.4.unwrap_or("-"))?;
            } else {
                writeln!(writer, "{}", r.3)?;
            }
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
        "Проверь модуль синтеза Qwen и доступную память"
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
    let replacements = replacements(&data)?;
    let mut lines = data.lines();
    let columns = if lines.next() == Some(IMPORT_HEADER) {
        10
    } else {
        9
    };
    let folder = dir.join("drafts");
    let (book, _) = Table::load(&st.config.root.join("live"))?;
    let mut skip: HashSet<_> = book
        .entries
        .iter()
        .filter(|r| r.take.is_some())
        .map(|r| r.id.clone())
        .collect();
    skip.extend(locked_lines(&st.config.root)?);
    let project = st.project.lock().unwrap();
    let view = st.speakers.lock().unwrap().view(&project);
    let cast = roster(st, &view)?;
    for (id, s) in &view.labels {
        if cast[s.name.as_str()]["eleven"] == true {
            skip.insert(id.clone());
        }
    }
    let mut total = 0u64;
    let mut rows = vec![];
    for line in lines {
        let f: Vec<_> = line.split('\t').collect();
        ensure!(
            f.len() == columns && voice_live::hex(f[3], 24),
            "Неверная строка очереди"
        );
        let (id, t) = (f[3], f[8]);
        if !current(project.get(id), replacements.get(id), t) || !skip.insert(id.to_owned()) {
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
    drop(project);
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
    fn only_a_pinned_queue_can_replace_an_import() -> Result<()> {
        let line = "1".repeat(24);
        let take = "a".repeat(32);
        let row = format!("1\t1\t1\t{line}\t1000\tgroup\tlabel\tactor\tТекст");
        let old = format!("{HEADER}\n{row}\n");
        assert!(replacements(&old)?.is_empty());
        let data = format!("{IMPORT_HEADER}\n{row}\t{take}\n");
        let pins = replacements(&data)?;
        assert_eq!(pins.get(line.as_str()), Some(&take.as_str()));
        assert!(replacements(&format!("{data}{row}\t{take}")).is_err());
        assert!(replacements(&format!("{IMPORT_HEADER}\n{row}\t../bad")).is_err());
        let mut entry: Entry = serde_json::from_value(json!({
            "draft":{"text":"Текст"}, "selected":take,
            "takes":[{"id":take,"source":"test","draft":{},"metrics":{"samples":1,"peak":0.0,"rms":0.0,"lead_ms":0,"tail_ms":0},
            "created":1,"raw_ms":1,"ratio":1,"gain":0,"offset":0,"reference":"",
            "imported":{"pack":"pack","archive":"audio.rpf","selector":"a/b","stream":"1","at":1}}]
        }))?;
        let expected = pins.get(line.as_str());
        assert!(!current(None, expected, "Текст"));
        assert!(!current(Some(&entry), None, "Текст"));
        assert!(current(Some(&entry), expected, "Текст"));
        assert!(!current(Some(&entry), expected, "Правка"));
        entry.hidden = true;
        assert!(!current(Some(&entry), expected, "Текст"));
        entry.hidden = false;
        entry.takes[0].imported = None;
        assert!(!current(Some(&entry), expected, "Текст"));
        Ok(())
    }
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
