//! Rerecord failed lines under one cumulative budget. Input is a fixed pause
//! report. Checks, rendered speech and the game trial have separate lifetimes.
use super::{batch::Trial, *};
use std::{collections::HashMap, path::PathBuf};
use voice_live::hex;
use voice_providers::{Tuning, eleven};
mod local;
mod preview;
mod select;
mod words;

pub(crate) fn automatic(
    st: &Studio,
    key: &str,
    provider: &str,
    scope: &str,
    cap: u32,
    progress: &dyn Fn(&str),
    stopping: &dyn Fn() -> bool,
) -> Result<()> {
    ensure!(valid_role(key) && matches!(scope, "story" | "near" | "other" | "all"));
    ensure!(matches!(
        (provider, cap),
        ("qwen", 0) | ("eleven", 1..=25000)
    ));
    let dir = st.config.root.canonicalize()?.join("acting").join(key);
    fs::create_dir_all(&dir)?;
    ensure!(dir.is_dir() && dir.canonicalize()? == dir);
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("session.lock"))?;
    lock.try_lock().context("Подборка занята")?;
    let s = session(st, &dir)?;
    progress("Проверяю уже записанные варианты");
    select::check(&s, stopping, progress)?;
    for round in 1..=2 {
        ensure!(!stopping(), "Перезапись остановлена");
        progress(&format!("Перезапись · круг {round} из 2"));
        let recording = if provider == "qwen" {
            local::run(&s, scope, round, 1000, stopping, progress)
        } else {
            render(&s, scope, round, cap, 1000, true, stopping)
        };
        // Keep usable takes from a partially completed round. Never retry
        // an unknown payment or overwrite the result of an earlier round.
        if !stopping() {
            progress("Сравниваю текст, тембр, подачу и длительность");
            let check = select::check(&s, stopping, progress);
            recording?;
            check?;
        } else {
            bail!("Перезапись остановлена");
        }
    }
    Ok(())
}

fn read(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&voice_live::bounded(
        path,
        64 << 20,
    )?)?)
}

#[derive(Clone)]
struct Line {
    id: String,
    kind: String,
    label: String,
    speaker: String,
    text: String,
    previous: Option<String>,
    before: String,
    tag: String,
    alternate: Vec<String>,
    neighbour: bool,
    cast: Option<Trial>,
}

struct Session<'a> {
    st: &'a Studio,
    dir: &'a Path,
    base: String,
    run: String,
    lines: Vec<Line>,
}

fn read_trials(folder: &Path) -> Vec<Trial> {
    voice_live::bounded(&folder.join("locked-plan.json"), 32 << 20)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}

pub(crate) fn valid_text(s: &str) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= 500
        && s.chars().any(|c| ('А'..='я').contains(&c))
        && !s.contains(['[', ']', '~', '\n', '\r', '{', '}'])
}

fn session<'a>(st: &'a Studio, dir: &'a Path) -> Result<Session<'a>> {
    let root = &st.config.root;
    let frozen = dir.join("source");
    let report = read(&if frozen.is_dir() {
        frozen.join("report.json")
    } else {
        root.join("pause-sync/report.json")
    })?;
    let base = crate::arg(&report, "run")?.to_owned();
    ensure!(hex(&base, 16) && report["version"] == 1);
    let bind = dir.join("session.json");
    if !bind.is_file() {
        let run = format!("{:016x}", rand::random::<u64>());
        save(
            &bind,
            &json!({"run":run,"base":base,"revision":report["revision"]}),
        )?;
    }
    let bound = read(&bind)?;
    let run = crate::arg(&bound, "run")?.to_owned();
    ensure!(
        hex(&run, 16) && bound["base"] == base && bound["revision"] == report["revision"],
        "Другой отчёт по паузам, выбери новую подборку"
    );
    let (active, rev) = voice_live::Table::load(&if frozen.is_dir() {
        frozen
    } else {
        police_pack::live_path(st)?
    })?;
    ensure!(
        report["revision"] == rev,
        "Рабочая озвучка изменилась, сверь отчёт"
    );
    let installed: HashMap<_, _> = active
        .entries
        .iter()
        .filter_map(|r| Some((r.id.clone(), r.take.clone()?)))
        .collect();
    let mut list = report["rows"]
        .as_array()
        .context("Нет реплик")?
        .iter()
        .filter(|r| r["status"] != "ready")
        .cloned()
        .collect::<Vec<_>>();
    let n = dir.join("neighbours.json");
    if n.is_file() {
        let mut allowed = HashSet::new();
        for r in report["rows"].as_array().unwrap() {
            for a in r["neighbours"].as_array().into_iter().flatten() {
                if a["dubbed"] == false {
                    allowed.insert(crate::arg(a, "id")?);
                }
            }
        }
        for r in read(&n)?.as_array().context("Список соседей")? {
            let id = crate::arg(r, "id")?;
            ensure!(
                allowed.contains(id) && !installed.contains_key(id),
                "Соседняя строка изменилась"
            );
            let mut r = r.clone();
            r["neighbour"] = json!(true);
            list.push(r);
        }
    }
    let mut alts = HashMap::<String, Vec<String>>::new();
    if dir.join("alternatives.json").is_file() {
        alts = serde_json::from_value(read(&dir.join("alternatives.json"))?)?;
    }
    let mut casts: HashMap<String, Trial> = HashMap::new();
    let mut by_line: HashMap<String, Vec<Trial>> = HashMap::new();
    let mut dirs = fs::read_dir(root.join("acting"))?.collect::<Result<Vec<_>, _>>()?;
    dirs.sort_by_key(|e| e.file_name());
    for d in dirs {
        for job in read_trials(&d.path()) {
            if job.mode == "story" || job.mode == "police" || job.mode == "scripted" {
                casts.insert(job.role.clone(), job.clone());
                by_line.entry(job.id.clone()).or_default().push(job);
            }
        }
    }
    let mut cues = HashMap::new();
    for (p, key) in [("opening/mix.json", "bank"), ("prologue/plan.json", "id")] {
        if let Ok(v) = read(&root.join(p)) {
            for row in v.as_array().into_iter().flatten() {
                let id = text(row, key);
                if hex(id, 24) {
                    cues.insert(id.to_string(), row.clone());
                }
            }
        }
    }
    let mut ids = HashSet::new();
    let mut lines = vec![];
    for v in list {
        let id = crate::arg(&v, "id")?.to_string();
        ensure!(
            hex(&id, 24) && ids.insert(id.clone()),
            "Дважды выбрана реплика"
        );
        let neighbour = v["neighbour"] == true;
        let previous = v["previous"].as_str().map(str::to_owned);
        ensure!(previous.as_ref() == installed.get(&id));
        let kind = crate::arg(&v, "kind")?.to_owned();
        let label = crate::arg(&v, "label")?.to_owned();
        let mut speaker = text(&v, "speaker").to_owned();
        let mut script = text(&v, "text").trim().to_owned();
        let mut tag = String::new();
        if dir.join("alternatives.json").is_file()
            && let Some(cue) = cues.get(&id)
        {
            speaker = text(cue, "role").into();
            tag = text(cue, "tag").into();
            if cue["bank"] == id && cue["live"] == v["previous"] {
                script = text(cue, "text").into();
            }
        }
        let cast = by_line
            .get(&id)
            .and_then(|jobs| jobs.iter().rev().find(|j| j.role == speaker))
            .or_else(|| casts.get(&speaker))
            .cloned();
        if tag.is_empty()
            && let Some(t) = &cast
            && t.id == id
        {
            tag = t.tag.clone();
        }
        if let Some(t) = &cast
            && t.id == id
            && t.tag.is_empty()
        {
            tag.clear();
        }
        if neighbour
            && (v["confidence"].as_f64().unwrap_or_default() < 70.
                || v["hidden"] == true
                || !st.catalog.get(&id).is_ok_and(|r| {
                    r.label == label
                        && (r.status == "single"
                            || (v["resolved"] == true
                                && dir.join(format!("routes/{id}.json")).is_file()))
                }))
        {
            speaker.clear();
        }
        let alternate = alts
            .remove(&id)
            .unwrap_or_default()
            .into_iter()
            .filter(|s| valid_text(s) && *s != script)
            .take(4)
            .collect();
        lines.push(Line {
            id,
            kind,
            label,
            speaker,
            text: script,
            tag,
            previous,
            before: text(&v, "beforeGame").to_owned(),
            alternate,
            neighbour,
            cast,
        });
    }
    lines.sort_by_key(|l| {
        (
            l.kind != "story",
            !l.neighbour,
            !l.label.contains("IG8_SHIRT") && !l.label.contains("IG8_PANTS"),
            l.kind == "scene",
        )
    });
    Ok(Session {
        st,
        dir,
        run,
        base,
        lines,
    })
}

fn role_voice(
    root: &Path,
    line: &Line,
    voices: &[Value],
    checked: &mut HashSet<String>,
) -> Result<Option<(String, String)>> {
    let name = &line.speaker;
    if name.is_empty() || line.kind == "scene" {
        return Ok(None);
    }
    let existing = line.cast.as_ref();
    let slug = name.to_ascii_lowercase();
    let mut file = None;
    if super::valid_role(&slug) {
        let lead = root.join(format!("lead-cast/{slug}-eleven.json"));
        let patrol = root.join(format!("chase/jobs/{slug}/voice.json"));
        if existing.is_some_and(|j| j.profile.starts_with("chase:")) && patrol.is_file() {
            file = Some(patrol)
        } else if lead.is_file()
            && (existing.is_none() && name == &slug
                || existing.is_some_and(|j| j.profile.starts_with("profile:")))
        {
            file = Some(lead)
        }
    }
    if let Some(path) = file {
        let proof = read(&path)?;
        let voice = crate::arg(&proof, "id")?.to_owned();
        if !voices
            .iter()
            .any(|v| v["category"] == "cloned" && v["id"] == voice)
        {
            return Ok(None);
        }
        if !checked.contains(&voice) {
            if eleven::check_receipt(&proof).is_err() {
                return Ok(None);
            }
            checked.insert(voice.clone());
        }
        return Ok(Some((voice, crate::arg(&proof, "profile")?.into())));
    }
    let stock = existing
        .and_then(|t| t.profile.strip_prefix("stock:"))
        .unwrap_or(name);
    let choice = voices.iter().find(|v| {
        v["category"] == "premade"
            && (existing.is_some_and(|t| t.voice == v["id"])
                || text(v, "name")
                    .split_whitespace()
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case(stock)))
    });
    Ok(choice.map(|v| (text(v, "id").to_owned(), format!("stock:{stock}"))))
}

impl Line {
    fn eligible(&self, scope: &str) -> bool {
        self.kind != "scene"
            && !self.speaker.is_empty()
            && valid_text(&self.text)
            && match scope {
                "story" => self.kind == "story" && !self.neighbour,
                "near" => self.neighbour,
                "other" => self.kind != "story" && !self.neighbour,
                "all" => true,
                _ => false,
            }
    }
    fn job(&self, round: u32, voice: String, profile: String) -> Trial {
        let mut tuning = self.cast.as_ref().map(|j| j.tuning).unwrap_or(Tuning {
            stability: 50,
            similarity: 95,
            seed: None,
        });
        let key = format!("{}-r{round}", self.id);
        let seed = u32::from_str_radix(&blake3::hash(key.as_bytes()).to_hex()[..8], 16).unwrap();
        tuning.seed = Some(seed % 1_000_000);
        if round > 1 {
            tuning.stability = if round.is_multiple_of(2) { 70 } else { 50 };
        }
        let mut tag = self.tag.clone();
        if round.is_multiple_of(2) {
            tag.clear();
        }
        let script = self
            .alternate
            .get((round - 1) as usize)
            .or_else(|| self.alternate.iter().min_by_key(|x| x.len()))
            .unwrap_or(&self.text);
        Trial {
            key,
            id: self.id.clone(),
            role: self.speaker.clone(),
            profile,
            voice,
            text: script.clone(),
            tag,
            mode: "retake".into(),
            tuning,
        }
    }
}

pub(crate) fn total(folder: &Path) -> Result<u32> {
    if !folder.try_exists()? {
        return Ok(0);
    }
    let mut spent = 0u32;
    for f in fs::read_dir(folder)? {
        let p = f?.path();
        ensure!(
            !p.extension().is_some_and(|s| s == "pending"),
            "Есть незакрытая квитанция. Проверь списание перед продолжением"
        );
        if p.extension().is_some_and(|s| s == "mp3") {
            ensure!(p.with_extension("json").is_file(), "Аудио без квитанции");
        }
        if p.extension().is_some_and(|s| s == "json") {
            let m = read(&p)?;
            ensure!(p.with_extension("mp3").is_file(), "Нет оплаченной записи");
            spent = spent
                .checked_add(serde_json::from_value(m["cost"].clone())?)
                .context("Бюджет")?;
        }
    }
    Ok(spent)
}

fn render(
    s: &Session,
    scope: &str,
    round: u32,
    cap: u32,
    n: usize,
    send: bool,
    stopping: &dyn Fn() -> bool,
) -> Result<()> {
    ensure!((1..=8).contains(&round) && (1..=25000).contains(&cap) && n > 0);
    let dir = s.dir.join("takes");
    fs::create_dir_all(&dir)?;
    let mut spent = total(&dir)?;
    let results = s.dir.join("results.json");
    let mut passed = HashSet::new();
    if results.exists() {
        let data = read(&results)?;
        ensure!(data["run"] == s.run && data["base"] == s.base);
        for r in data["rows"].as_array().context("Нет результатов")? {
            if r["status"] == "ready" {
                passed.insert(crate::arg(r, "id")?.to_string());
            }
        }
    }
    if spent >= cap
        || !s
            .lines
            .iter()
            .any(|l| l.eligible(scope) && !passed.contains(&l.id))
    {
        return Ok(());
    }
    let details = eleven::list()?;
    let voices = details["voices"]
        .as_array()
        .context("Нет каталога голосов")?;
    let mut checked = HashSet::new();
    let mut orders = vec![];
    let mut missing = vec![];
    for line in &s.lines {
        if !line.eligible(scope) || passed.contains(&line.id) {
            continue;
        }
        let Some((voice, profile)) = role_voice(&s.st.config.root, line, voices, &mut checked)?
        else {
            missing.push(line.speaker.clone());
            continue;
        };
        let job = line.job(round, voice, profile);
        let base = dir.join(&job.key);
        if base.with_extension("json").exists() {
            continue;
        }
        ensure!(!base.with_extension("mp3").exists(), "Аудио без квитанции");
        if line.neighbour
            && !s.dir.join(format!("routes/{}.json", line.id)).is_file()
            && !s
                .st
                .config
                .root
                .join(format!("opuscatalog/{}.json", line.id))
                .is_file()
        {
            continue;
        }
        orders.push(job);
    }
    missing.sort();
    missing.dedup();
    let reserve = |job: &Trial| voice_providers::prompt(&job.text, &job.tag).len() + 8;
    println!(
        "{scope} · круг {round} · кандидатов {} · символов {} · списано {spent}/{cap} · без голоса {missing:?}",
        orders.len(),
        orders
            .iter()
            .map(|j| voice_providers::prompt(&j.text, &j.tag).chars().count())
            .sum::<usize>()
    );
    if !send {
        return Ok(());
    }
    for job in orders.iter().take(n) {
        ensure!(!stopping(), "Запись остановлена");
        let max = reserve(job);
        if max > cap.saturating_sub(spent) as usize {
            println!("Остаток меньше резерва {max}");
            continue;
        }
        let cost = batch::take(job, &dir)?;
        ensure!(cost as usize <= max, "Изменился тариф, проверь расход");
        spent += cost;
        println!("{} · {spent}/{cap}", job.key);
    }
    ensure!(spent == total(&dir)?);
    Ok(())
}

pub(super) fn run(st: &Studio, dir: &Path, args: &[String]) -> Result<()> {
    let s = session(st, dir)?;
    match args {
        [cmd] if cmd == "check" => select::run(&s),
        [cmd] if cmd == "listen" => preview::publish(&s),
        [cmd] if cmd == "scenes" => local::scenes(&s),
        [cmd, scope, round, n] if cmd == "local" => {
            local::run(&s, scope, round.parse()?, n.parse()?, &|| false, &|_| {})
        }
        [scope, r, c, n, mode]
            if matches!(mode.as_str(), "--dry-run" | "--send")
                && matches!(scope.as_str(), "near" | "other" | "story" | "all") =>
        {
            render(
                &s,
                scope,
                r.parse()?,
                c.parse()?,
                n.parse()?,
                mode == "--send",
                &|| false,
            )
        }
        _ => bail!(
            "retake check | retake <story|near|other|all> <круг> <общий лимит> <число> <--dry-run|--send>"
        ),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_rounds_share_cost_and_an_uncertain_payment_blocks_replay() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        assert_eq!(total(root)?, 0);
        for (f, cost) in [("first-r1", 20), ("second-r2", 7)] {
            save(&root.join(format!("{f}.json")), &json!({"cost":cost}))?;
            assert!(total(root).is_err());
            fs::write(root.join(format!("{f}.mp3")), b"fixture")?;
        }
        assert_eq!(total(root)?, 27);
        fs::write(root.join("third-r1.pending"), [])?;
        assert!(total(root).is_err());
        Ok(())
    }

    fn line() -> Line {
        Line {
            id: "a".repeat(24),
            kind: "story".into(),
            label: "DIALOGUE".into(),
            speaker: "actor".into(),
            text: "Слушай, до завтра!".into(),
            previous: Some("d".repeat(64)),
            before: String::new(),
            tag: "warm".into(),
            alternate: vec!["До завтра!".into(), "Пока!".into()],
            neighbour: false,
            cast: None,
        }
    }

    #[test]
    fn second_attempt_changes_script_seed_and_delivery() {
        let mut l = line();
        assert!(l.eligible("story") && !l.eligible("near") && !l.eligible("other"));
        let job = |n| l.job(n, String::new(), String::new());
        assert_eq!(job(1).text, "До завтра!");
        assert_eq!(job(2).text, "Пока!");
        assert_ne!(job(1).tuning.seed, job(2).tuning.seed);
        assert!(job(2).tag.is_empty());
        assert_eq!(job(1).tuning.seed, job(1).tuning.seed);
        l.neighbour = true;
        assert!(l.eligible("near") && !l.eligible("story"));
        l.speaker.clear();
        assert!(!l.eligible("all"));
        l = line();
        l.kind = "scene".into();
        assert!(!l.eligible("all"));
        l = line();
        l.text = "English only".into();
        assert!(!l.eligible("all"));
    }
}
