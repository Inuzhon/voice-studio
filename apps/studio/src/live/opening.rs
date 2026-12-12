//! Private cue sheets and recorded takes live outside the source tree.
use super::*;
use crate::{cloud, emotion};
mod script;

#[derive(Serialize, Deserialize, Debug, Clone)]
struct Cue {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trim: Option<(usize, usize)>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    version: String,
    bank: String,
    start: usize,
    end: usize,
    role: String,
    tag: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    changes: Vec<(usize, String)>,
    text: String,
}
impl Cue {
    // An edit creates a new clip but never changes or reorders the raw take.
    fn recording(&self) -> Self {
        Self {
            trim: None,
            ..self.clone()
        }
    }
    fn key(&self) -> String {
        blake3::hash(&serde_json::to_vec(self).expect("serializable cue")).to_string()[..24]
            .to_owned()
    }
    fn prompt(&self) -> String {
        if self.changes.is_empty() {
            return emotion::prompt(&self.text, &self.tag);
        }
        let mut line = String::new();
        let mut changes = self.changes.iter().peekable();
        let mut index = 0;
        let mut space = true;
        for ch in self.text.chars() {
            if space && !ch.is_whitespace() {
                if let Some((_, direction)) = changes.next_if(|(at, _)| *at == index) {
                    line.push_str(&format!("[{direction}] "));
                }
                index += 1;
            }
            line.push(ch);
            space = ch.is_whitespace();
        }
        emotion::prompt(&line, &self.tag)
    }
}
fn parse(s: &str) -> Result<Vec<Cue>> {
    let mut ends = BTreeMap::new();
    let mut cues = Vec::new();
    for line in s.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let p: Vec<_> = line.splitn(6, ' ').collect();
        ensure!(
            p.len() == 6
                && (hex(p[0], 24)
                    || matches!(
                        p[0],
                        "intro" | "cafe" | "interview" | "fail" | "back" | "ext"
                    ))
                && !p[5].trim().is_empty(),
            "Неверная строка {line}"
        );
        let start = p[1].parse::<usize>()?;
        let end = p[2].parse::<usize>()?;
        ensure!(
            end > start
                && end <= 600000
                && end - start <= 30000
                && start >= ends.insert((p[0], p[3]), end).unwrap_or_default(),
            "Проверь время {line}"
        );
        let (delivery, trim) = if let Some((delivery, range)) = p[4].split_once('@') {
            let (a, b) = range.split_once('-').context("Укажи границы записи в мс")?;
            let (a, b) = (a.parse::<usize>()?, b.parse::<usize>()?);
            ensure!(a < b && b <= 600000);
            (delivery, Some((a, b)))
        } else {
            (p[4], None)
        };
        let (tag, version) = delivery.split_once('#').unwrap_or((delivery, ""));
        ensure!(version.bytes().all(|b| b.is_ascii_alphanumeric()) && version.len() <= 16);
        let mut marks = tag.split('+');
        let tag = marks.next().unwrap_or_default();
        let mut changes = Vec::new();
        let mut last = 0;
        for mark in marks {
            let (index, direction) = mark.split_once(':').context("Укажи номер слова и подачу")?;
            let index: usize = index.parse()?;
            ensure!(
                index > last
                    && index < p[5].split_whitespace().count()
                    && changes.len() < 8
                    && (1..=32).contains(&direction.len())
                    && direction
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b == b'_')
                    && direction.bytes().any(|b| b.is_ascii_lowercase()),
                "Проверь смену подачи {mark}"
            );
            changes.push((index, direction.replace('_', " ")));
            last = index;
        }
        cues.push(Cue {
            trim,
            changes,
            version: version.to_owned(),
            bank: p[0].into(),
            start,
            end,
            role: p[3].into(),
            tag: if tag == "-" {
                String::new()
            } else {
                tag.replace('_', " ")
            },
            text: p[5].into(),
        });
    }
    ensure!(!cues.is_empty());
    Ok(cues)
}
fn gaps(st: &Studio, root: &Path, extract: bool) -> Result<()> {
    let dir = st.config.root.join("live");
    let book = Table::load(&dir)?.0;
    let mut ids = HashSet::new();
    let mut rows = Vec::new();
    for name in ["missing.1.jsonl", "missing.jsonl"] {
        let path = dir.join(name);
        if !path.try_exists()? {
            continue;
        }
        let data = bounded(&path, 2 << 20)?;
        for line in data
            .split_inclusive(|&b| b == b'\n')
            .filter(|l| l.ends_with(b"\n"))
        {
            let Ok(hit) = serde_json::from_slice::<Miss>(line) else {
                continue;
            };
            if !ids.insert(hit.id.clone())
                || !book
                    .entries
                    .iter()
                    .any(|e| e.id == hit.id && e.take.is_none())
            {
                continue;
            }
            let Ok(row) = st.catalog.get(&hit.id) else {
                continue;
            };
            rows.push(json!({"id":row.id,"label":row.label,"ms":row.samples/48,"hint":row.hint,"text":row.ru,"en":row.en,"wave":row.wave,"container":row.container,"pid":hit.pid,"at_ms":hit.at_ms}));
        }
    }
    let output = root.join("revision");
    fs::create_dir_all(&output)?;
    atomic(
        &output.join("gaps.json"),
        &serde_json::to_vec_pretty(&rows)?,
        true,
    )?;
    println!("Опознанных пропусков без дубля: {}", rows.len());
    if extract {
        for item in rows {
            st.original(arg(&item, "id")?)?;
        }
    }
    Ok(())
}
// A playthrough only encounters one side of most optional conversations.
// Eligible unplayed branches are included, without changing the historical journal.
fn branches(st: &Studio, root: &Path, extract: bool) -> Result<()> {
    let table = Table::load(&st.config.root.join("live"))?.0;
    let routes = table
        .entries
        .iter()
        .map(|r| (r.id.as_str(), r))
        .collect::<BTreeMap<_, _>>();
    let mut list = Vec::new();
    for row in &st.catalog.rows {
        if !row.label.starts_with("INT_PROLO_IG")
            || row.ru.trim().is_empty()
            || routes
                .get(row.id.as_str())
                .is_some_and(|r| r.take.is_some())
        {
            continue;
        }
        let ready = index(st, &row.id).is_ok();
        list.push(
            json!({"label":row.label,"id":row.id,"wave":row.wave,"ms":row.samples/48,
            "text":row.ru,"en":row.en,"ready":ready}),
        );
        if ready && extract {
            st.original(&row.id)?;
        }
    }
    println!(
        "Варианты с текстом без дубля: {}, из них с индексом: {}",
        list.len(),
        list.iter().filter(|v| v["ready"] == true).count()
    );
    atomic(
        &root.join("revision/branches.json"),
        &serde_json::to_vec_pretty(&list)?,
        true,
    )
}

pub(crate) fn run(st: &Studio) -> Result<()> {
    let root = st.config.root.join("opening");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("run.lock"))?;
    lock.try_lock()
        .context("Уже выполняется сборка вступления")?;
    let arg = std::env::args().nth(3).unwrap_or_default();
    if matches!(arg.as_str(), "gaps" | "extract-gaps") {
        return gaps(st, &root, arg == "extract-gaps");
    }
    if matches!(arg.as_str(), "branches" | "extract-branches") {
        return branches(st, &root, arg == "extract-branches");
    }
    if arg == "playback" {
        return tracks::playback(&root);
    }
    let sheet = std::env::args()
        .skip(4)
        .find_map(|s| s.strip_prefix("--sheet=").map(str::to_owned));
    let cues = if let Some(name) = sheet {
        if arg == "subtitles" {
            return script::check(st, &root, &name);
        }
        ensure!(
            arg == "plan" || arg == "adopt" || arg.starts_with("--max-credits="),
            "Частичный план нельзя публиковать"
        );
        let revision = script::read(&root, &name)?;
        let data = script::lines(&revision)?;
        let list = parse(&data)?;
        if arg == "adopt" || arg.starts_with("--max-credits=") {
            script::validate(st, &root, &name, &revision)?;
        }
        if arg == "adopt" {
            let path = root.join("lines.txt");
            let old = bounded(&path, 4 << 20)?;
            let previous = parse(std::str::from_utf8(&old)?)?;
            let banks = list.iter().map(|c| &c.bank).collect::<HashSet<_>>();
            ensure!(
                previous.iter().all(|c| banks.contains(&c.bank)),
                "Нельзя потерять сцену или отдельную реплику"
            );
            for c in &list {
                let base = root.join("raw").join(c.recording().key());
                let receipt: Value =
                    serde_json::from_slice(&bounded(&base.with_extension("json"), 1 << 20)?)?;
                let saved: Cue = serde_json::from_value(receipt["cue"].clone())?;
                ensure!(
                    saved.key() == c.recording().key() && base.with_extension("wav").is_file(),
                    "Нет готовой записи {}",
                    c.key()
                );
            }
            // Every checked revision is retained even if the working TSV is edited.
            let approved = root.join("revision/approved.tsv");
            let copy = root
                .join("revision")
                .join(format!("sheet-{}.tsv", blake3::hash(revision.as_bytes())));
            tracks::generation(&copy, revision.as_bytes())?;
            atomic(&approved, revision.as_bytes(), true)?;
            if old != data.as_bytes() {
                let saved = root
                    .join("revision")
                    .join(format!("lines-{}.txt", blake3::hash(&old)));
                if saved.try_exists()? {
                    ensure!(bounded(&saved, 4 << 20)? == old)
                } else {
                    atomic(&saved, &old, false)?;
                }
                atomic(&path, data.as_bytes(), true)?;
            }
            return Ok(());
        }
        list
    } else {
        let data = fs::read_to_string(root.join("lines.txt"))?;
        if (matches!(arg.as_str(), "publish" | "verify") || arg.starts_with("--max-credits="))
            && root.join("revision/approved.tsv").try_exists()?
        {
            let approved = script::read(&root, "approved")?;
            ensure!(
                script::lines(&approved)? == data,
                "Текст изменён после сверки. Проверь и прими новый план через adopt."
            );
            script::validate(st, &root, "approved", &approved)?;
        }
        parse(&data)?
    };
    for c in cues.iter().filter(|c| hex(&c.bank, 24)) {
        let line = index(st, &c.bank)?;
        ensure!(
            c.start == 0 && c.end == line.samples as usize / 48,
            "Неверная длина отдельной реплики"
        );
    }
    if matches!(
        arg.as_str(),
        "mix" | "publish" | "verify" | "restore" | "audit"
    ) {
        return mix(st, &root, &cues, &arg);
    }
    let limit = arg
        .strip_prefix("--max-credits=")
        .map(str::parse::<u64>)
        .transpose()?
        .unwrap_or_default();
    let raw = root.join("raw");
    fs::create_dir_all(&raw)?;
    let mut spent = 0u64;
    let mut recorded = BTreeMap::new();
    let mut pending = Vec::new();
    for f in fs::read_dir(&raw)? {
        let path = f?.path();
        ensure!(
            path.extension().is_none_or(|x| x != "pending"),
            "Проверь исход незавершённого запроса"
        );
        if path.extension().is_some_and(|x| x == "json") {
            let r: Value = serde_json::from_slice(&fs::read(&path)?)?;
            spent += r["cost"].as_u64().context("Нет стоимости")?;
            let previous: Cue = serde_json::from_value(r["cue"].clone())?;
            if path.file_stem().and_then(|v| v.to_str()) == Some(&previous.key())
                && path.with_extension("wav").is_file()
            {
                recorded.insert(
                    (
                        previous.role.clone(),
                        previous.prompt(),
                        previous.version.clone(),
                    ),
                    path.with_extension("wav"),
                );
            }
        }
    }
    for c in &cues {
        let recording = c.recording();
        let base = raw.join(recording.key());
        if base.with_extension("json").exists() {
            let r: Value = serde_json::from_slice(&fs::read(base.with_extension("json"))?)?;
            ensure!(r["cue"] == json!(recording) && base.with_extension("wav").is_file());
            continue;
        }
        ensure!(c.trim.is_none(), "Для монтажа нужен готовый дубль");
        ensure!(!base.with_extension("wav").exists());
        pending.push(c)
    }
    println!(
        "{} строк, {} новых, {} символов, списано {spent}",
        cues.len(),
        pending.len(),
        pending
            .iter()
            .map(|c| c.prompt().chars().count())
            .sum::<usize>()
    );
    if limit == 0 || pending.is_empty() {
        return Ok(());
    }
    let owner = Author {
        id: "owner".into(),
        name: "Студия".into(),
        role: "owner".into(),
    };
    let account = cloud::actors::api(st, &owner, &json!({"action":"list"}), None)?;
    let voices = account["voices"].as_array().context("Нет списка")?;
    let mut jobs = vec![];
    let mut checked = std::collections::HashMap::<String, String>::new();
    for c in pending {
        let role = c.role.as_str();
        let voice = if let Some(key) = checked.get(role) {
            key.clone()
        } else if matches!(role, "lucia" | "jason" | "cal" | "donnie" | "brian") {
            let r: Value = serde_json::from_slice(&fs::read(
                st.config.root.join(format!("lead-cast/{role}-eleven.json")),
            )?)?;
            let key = crate::arg(&r, "id")?;
            voice_providers::eleven::check_receipt(&r)
                .with_context(|| format!("Проверь голос для роли {role}"))?;
            ensure!(
                voices
                    .iter()
                    .any(|v| v["category"] == "cloned" && v["id"] == key)
            );
            checked.insert(role.to_owned(), key.to_owned());
            key.to_owned()
        } else {
            let v = voices
                .iter()
                .find(|v| {
                    v["category"] == "premade"
                        && v["name"]
                            .as_str()
                            .is_some_and(|n| n.starts_with(&format!("{role} - ")))
                })
                .with_context(|| format!("Нет голоса {role}"))?;
            crate::arg(v, "id")?.to_owned()
        };
        let order = cloud::prepare(
            &owner,
            "ElevenLabs",
            &json!({"cloud":{"model":"eleven_v4","voice":voice,"format":"mp3"},"confirmed":true}),
            &c.prompt(),
        )?
        .context("Нет подключения")?;
        jobs.push((c, order))
    }
    for (c, order) in jobs {
        let text = c.prompt();
        let base = raw.join(c.key());
        if let Some(first) = recorded.insert(
            (c.role.clone(), text.clone(), c.version.clone()),
            base.with_extension("wav"),
        ) {
            atomic(
                &base.with_extension("wav"),
                &bounded(&first, 16 << 20)?,
                false,
            )?;
            atomic(
                &base.with_extension("json"),
                &serde_json::to_vec(&json!({"cue":c,"cost":0,"reused":true}))?,
                false,
            )?;
            continue;
        }
        let reserve = text.chars().count() as u64;
        ensure!(spent + reserve <= limit, "Остаток меньше резерва");
        let marker = base.with_extension("pending");
        atomic(&marker, &serde_json::to_vec(c)?, false)?;
        let cost = order
            .render_inner(&text, &base.with_extension("wav"), true)?
            .map(u64::from)
            .unwrap_or(reserve);
        atomic(
            &base.with_extension("json"),
            &serde_json::to_vec(&json!({"cue":c,"cost":cost}))?,
            false,
        )?;
        fs::remove_file(marker)?;
        spent += cost;
        println!("{} {} {spent}", c.bank, c.start);
        ensure!(spent <= limit, "Стоп по стоимости");
    }
    Ok(())
}

mod tracks;
use tracks::mix;

#[test]
fn delivery_changes_preserve_subtitle_and_spacing() -> Result<()> {
    let c =
        parse("intro 0 2000 donnie shouts+2:catches_breath+4:mutters#2 Ну да!  Снова здесь. Да…")?;
    assert_eq!(c[0].text, "Ну да!  Снова здесь. Да…");
    assert_eq!(
        c[0].prompt(),
        "[shouts] Ну да!  [catches breath] Снова здесь. [mutters] Да…"
    );
    for spec in ["-+0:angry", "-+2:angry", "-+1:a+1:b", "-+1:[]", "-+1:___"] {
        assert!(parse(&format!("intro 0 1000 donnie {spec} Снова здесь.")).is_err());
    }
    Ok(())
}

#[test]
fn cue_bounds_and_order_are_per_track() {
    let cues = parse("intro 100 200 Actor - text\ncafe 0 300 Actor calm two words").unwrap();
    assert_eq!(cues[0].prompt(), "text");
    assert_eq!(cues[1].prompt(), "[calm] two words");
    assert!(parse("intro 100 200 Actor - first\nintro 190 300 Actor - second").is_err());
    assert!(parse("intro 100 100 Actor - empty").is_err());
    assert!(parse("../outside 0 200 Actor - invalid").is_err());
    let c = parse("intro 100 200 Actor whispers#2 text\nintro 190 300 Officer - stop").unwrap();
    assert_eq!(c[0].prompt(), "[whispers] text");
    let first = parse("intro 100 200 Actor whispers text").unwrap();
    assert_ne!(first[0].key(), c[0].key());
    let edit = parse("intro 100 200 Actor whispers#2@0-900 text").unwrap();
    assert_eq!(edit[0].recording().key(), c[0].key());
    assert_ne!(edit[0].key(), c[0].key());
    assert_eq!(edit[0].prompt(), c[0].prompt());
    assert!(parse("intro 100 200 Actor -@500-400 text").is_err());
    assert!(parse("intro 100 200 Actor whispers#../x text").is_err());
}
