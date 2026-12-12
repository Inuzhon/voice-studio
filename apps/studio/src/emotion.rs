//! CPU emotion classification. Retain the full distribution for comparisons.
use crate::{catalog::Draft, leads, profiles, studio::Studio};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Mutex, mpsc},
    time::Duration,
};

struct Worker {
    child: Child,
    rx: mpsc::Receiver<String>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Worker {
    fn start(dir: &Path) -> Result<Self> {
        let mut cmd = Command::new(
            crate::models::bundled("emotion/Emotion.exe")
                .unwrap_or_else(|| dir.join("bin/Emotion.exe")),
        );
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .arg(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Установи emotion2vec+ по инструкции студии")?;
        let out = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, rx })
    }
    fn analyze(&mut self, path: &Path) -> Result<Value> {
        writeln!(self.child.stdin.as_mut().unwrap(), "{}", path.display())?;
        let data: Value = serde_json::from_str(
            &self
                .rx
                .recv_timeout(Duration::from_secs(60))
                .context("Нет ответа emotion2vec+")?,
        )?;
        ensure!(
            data.as_object().is_some_and(|o| o.len() == 9),
            "Не удалось определить эмоцию"
        );
        Ok(data)
    }
}
static WORKER: Mutex<Option<Worker>> = Mutex::new(None);
fn write(path: &Path, data: &Value) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    serde_json::to_writer_pretty(&mut tmp, data)?;
    tmp.persist(path)?;
    Ok(())
}
pub fn detect(st: &Studio, path: &Path) -> Result<Value> {
    let dir = st.config.root.join("emotion");
    let cache = dir.join("scores-v1");
    fs::create_dir_all(&cache)?;
    let dest = cache.join(format!("{}.json", blake3::hash(&fs::read(path)?).to_hex()));
    if let Ok(bytes) = fs::read(&dest) {
        return Ok(serde_json::from_slice(&bytes)?);
    }
    let mut guard = WORKER.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = Some(Worker::start(&dir)?)
    }
    let data = match guard.as_mut().unwrap().analyze(path) {
        Ok(d) => d,
        Err(e) => {
            *guard = None;
            return Err(e);
        }
    };
    write(&dest, &data)?;
    Ok(data)
}
fn top(data: &Value) -> (&str, f64) {
    data.as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_f64().unwrap_or_default()))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap()
}
pub fn inspect(st: &Studio, id: &str) -> Result<Value> {
    let line = st.catalog.get(id)?;
    ensure!(
        line.status == "single" && line.samples <= 30 * 48000,
        "Для анализа нужна отдельная реплика до 30 секунд"
    );
    let data = detect(st, &st.original(id)?)?;
    let (label, p) = top(&data);
    Ok(
        json!({"label":label,"score":p,"tag":direction(&line.label,label,p),"scores":data,"short":line.samples<48000}),
    )
}
fn scan(st: &Studio) -> Result<()> {
    let roles = leads::prepared(st)?;
    let mut items = vec![];
    let dir = st.config.root.join("prologue");
    fs::create_dir_all(&dir)?;
    for line in &st.catalog.rows {
        if line.status != "single" || line.samples < 12000 || line.samples > 480000 {
            continue;
        }
        let (character, suffix) = if let Some(s) = line.label.strip_prefix("INT_PROLO_") {
            (0, s)
        } else if let Some(s) = line.label.strip_prefix("INT_CHASE_") {
            (1, s)
        } else {
            continue;
        };
        if character == 0
            && !suffix.contains("_L_")
            && ![
                "CIV_GRAB",
                "CINE_",
                "COMMON",
                "C_EXIT",
                "THREATEN",
                "FILL",
                "LI_",
                "NO_VISION",
                "PLYR",
                "IG26",
                "INSPT",
                "GIVEUP",
                "COPSPOT",
                "IG14",
                "INT_",
                "OPENING",
                "BRAID",
                "STEF",
                "TLR",
                "CPLF",
                "CPLM",
                "TELLER",
            ]
            .iter()
            .any(|s| suffix.starts_with(s))
        {
            continue;
        }
        if character == 1 && !suffix.contains("_J_") {
            continue;
        }
        let text = Draft::new(line).text;
        if text.is_empty() || text.contains('[') {
            continue;
        }
        let result = (|| -> Result<Value> {
            let path = st.original(&line.id)?;
            let score = profiles::assess(st, crate::arg(&roles[character], "profile")?, &path)?;
            let emotion = detect(st, &path)?;
            let (category, confidence) = top(&emotion);
            Ok(
                json!({"label":line.label,"id":line.id,"role":character,"text":text,"ms":line.samples/48,"score":score.percent,"mood":category,"p":confidence,"distribution":emotion}),
            )
        })();
        match result {
            Ok(v) => items.push(v),
            Err(e) => {
                eprintln!("{} {e}", line.label);
                if items.is_empty() {
                    return Err(e);
                }
            }
        }
        if items.len() % 15 == 0 {
            write(&dir.join("candidates.json"), &json!(items))?;
            println!("{}", items.len())
        }
    }
    println!("{} записей", items.len());
    write(&dir.join("candidates.json"), &json!(items))
}
pub fn run(st: &Studio) -> Result<()> {
    match std::env::args().nth(2).as_deref() {
        Some("scan") => scan(st),
        Some("opening") => crate::live::opening::run(st),
        Some("render") => render(st),
        Some("check") => evaluate(st),
        Some("recut") => recut(st),
        Some(mode @ ("publish" | "restore" | "verify")) => crate::live::pilot::run(
            st,
            mode,
            std::env::args().nth(3).as_deref() == Some("--activate"),
        ),
        _ => anyhow::bail!("Укажи режим пролога"),
    }
}
// The classifier sees arousal but can confuse a panicked shout with laughter.
pub fn direction(label: &str, mood: &str, p: f64) -> &'static str {
    let scene = label.strip_prefix("INT_PROLO_").unwrap_or(label);
    if scene.starts_with("INT_CHASE_") {
        if scene.contains("TIGER") || scene.contains("GOTOPOS2_S") {
            return "whispers";
        }
        return if mood == "angry" && p >= 0.65 {
            "shouts"
        } else {
            "urgent"
        };
    }
    if scene.starts_with("CIV_NO_")
        || scene.starts_with("THREATEN_")
        || scene.starts_with("CARJACK")
        || scene == "LI_STICKUP_1"
    {
        return if scene.ends_with("L_09") || scene.ends_with("L_10") {
            "nervous"
        } else if mood == "angry" && p >= 0.65 {
            "shouts"
        } else {
            "angry"
        };
    }
    if scene.starts_with("DYE_") || scene.starts_with("NO_VISION") {
        return "panicked";
    }
    if scene.starts_with("VEH_CRASH") || scene.starts_with("TRY_RTRN") {
        return "frustrated";
    }
    if scene.starts_with("ES_REACT") || scene.starts_with("SEECOP") || scene == "COPSPOT2_L_1" {
        return if scene.ends_with("REACT1_L_03") {
            "sarcastic"
        } else if mood == "angry" {
            "frustrated"
        } else {
            "anxious"
        };
    }
    if scene.starts_with("CINE_COP_") {
        return if matches!(
            scene,
            "CINE_COP_PICKUP1_1"
                | "CINE_COP_PICKUP1_3"
                | "CINE_COP_PICKUP2_2"
                | "CINE_COP_PICKUP2_4"
        ) {
            "out of breath"
        } else {
            "stern"
        };
    }
    if scene.starts_with("LI_MCS4_") || scene.contains("SIT_L_") {
        return "calm";
    }
    if scene.starts_with("COMMON") && scene.contains("_NEG_") && mood == "happy" {
        return "sarcastic";
    }
    if p < 0.58 {
        return "";
    }
    match mood {
        "angry" => "angry",
        "sad" => "sad",
        "fearful" => "scared",
        "happy" => "happy",
        "surprised" => "surprised",
        "disgusted" => "disgusted",
        _ => "",
    }
}

fn casting(label: &str, score: f64) -> Option<&'static str> {
    if label.starts_with("INT_CHASE_") {
        return (score >= 39. || label == "INT_CHASE_TIGER_J_1").then_some("jason");
    }
    let s = label.strip_prefix("INT_PROLO_")?;
    if s.starts_with("STEF_ILO_") && s.ends_with("_1")
        || matches!(
            s,
            "LI_INTERVIEW_2"
                | "LI_STICKUP_1"
                | "CINE_COP_PICKUP1_1"
                | "CINE_COP_PICKUP1_3"
                | "CINE_COP_PICKUP2_2"
                | "CINE_COP_PICKUP2_4"
                | "NO_VISION_1"
                | "PLYR_PICKUP_1"
                | "INT_LEADOUT_STRE_2"
                | "COPSPOT1_L_01_2"
                | "INSPT_PICK_L_1"
                | "IG26_BOOK_GREET_1"
                | "IG26_BOOK_ANTAG_1"
                | "COP_PASS_VO_S_L_2"
        )
        || [
            "CIV_NO_",
            "C_EXIT_",
            "THREATEN_",
            "CARJACK",
            "DYE_",
            "ES_REACT",
            "SEECOP",
            "COPSPOT2_L",
            "VEH_CRASH",
            "TRY_RTRN",
            "CHASE_FOOT",
        ]
        .iter()
        .any(|k| s.starts_with(k))
        || (s.starts_with("COMMON") && score >= 45.)
    {
        return Some("lucia");
    }
    if s.starts_with("LI_MCS4_")
        || s.starts_with("LI_INTERVIEW_")
        || s.starts_with("S_CALL_OUT")
        || s.starts_with("STEF_")
        || s.starts_with("COPSPOT1_")
        || s == "COP_PASS_VO_S_L_1"
    {
        return Some("Alice");
    }
    if s.starts_with("INT_LEADOUT_STRE_") {
        return Some("Laura");
    }
    if s.starts_with("IG26_BOOK_") {
        return Some("Bella");
    }
    if s.starts_with("CINE_COP_") {
        return Some("George");
    }
    None
}
pub fn prompt(text: &str, tag: &str) -> String {
    if tag.is_empty() {
        text.to_owned()
    } else {
        format!("[{tag}] {text}")
    }
}
fn render(st: &Studio) -> Result<()> {
    use crate::{arg, cloud, team::Author};
    let limit = std::env::args()
        .nth(3)
        .and_then(|v| v.strip_prefix("--max-credits=")?.parse::<u32>().ok())
        .unwrap_or_default();
    let dir = st.config.root.join("prologue");
    let runs = dir.join("raw");
    fs::create_dir_all(&runs)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("run.lock"))?;
    lock.try_lock().context("Уже идёт синтез")?;
    let list: Vec<Value> = serde_json::from_slice(&fs::read(dir.join("candidates.json"))?)?;
    let owner = Author {
        id: "owner".into(),
        name: "Студия".into(),
        role: "owner".into(),
    };
    let account = cloud::actors::api(st, &owner, &json!({"action":"list"}), None)?;
    let mut budget = 0u32;
    let mut jobs = vec![];
    let mut plan = vec![];
    for item in list {
        let id = arg(&item, "id")?;
        let line = st.catalog.get(id)?;
        ensure!(item["label"] == line.label && item["text"] == Draft::new(line).text);
        let Some(role) = casting(&line.label, item["score"].as_f64().context("Нет тембра")?)
        else {
            continue;
        };
        let tag = direction(
            &line.label,
            arg(&item, "mood")?,
            item["p"].as_f64().unwrap_or_default(),
        );
        let text = prompt(arg(&item, "text")?, tag);
        let voice = if matches!(role, "lucia" | "jason") {
            let receipt: Value = serde_json::from_slice(&fs::read(
                st.config
                    .root
                    .join("lead-cast")
                    .join(format!("{role}-eleven.json")),
            )?)?;
            let voice = arg(&receipt, "id")?;
            ensure!(
                receipt["verification"] == false
                    && account["voices"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|v| v["category"] == "cloned" && v["id"] == voice)
            );
            voice.to_owned()
        } else {
            let v = account["voices"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| {
                    v["category"] == "premade"
                        && v["name"]
                            .as_str()
                            .is_some_and(|n| n.starts_with(&format!("{role} - ")))
                })
                .context("Нет голоса второго плана")?;
            arg(v, "id")?.to_owned()
        };
        let request = json!({"id":id,"voice":voice,"tag":tag,"role":role,"text":text,"label":line.label,"model":"eleven_v4"});
        plan.push(request.clone());
        let base = runs.join(id);
        let receipt = base.with_extension("json");
        let chars = u32::try_from(text.chars().count())?;
        if receipt.is_file() {
            let done: Value = serde_json::from_slice(&fs::read(receipt)?)?;
            ensure!(
                done["request"] == request && base.with_extension("wav").is_file(),
                "Изменился план {id}"
            );
            budget = budget
                .checked_add(chars.max(u32::try_from(
                    done["cost"].as_u64().unwrap_or(chars as u64),
                )?))
                .context("Лимит")?;
        } else {
            ensure!(
                !base.with_extension("pending").exists() && !base.with_extension("wav").exists(),
                "Проверь предыдущую попытку {id}"
            );
            budget = budget.checked_add(chars).context("Лимит")?;
            jobs.push((base, request));
        }
    }
    println!(
        "{} строк, {} новых, резерв {budget}",
        plan.len(),
        jobs.len()
    );
    write(&dir.join("plan.json"), &json!(plan))?;
    if limit == 0 {
        return Ok(());
    }
    ensure!(limit <= 5000 && budget <= limit, "Недостаточный лимит");
    for (n, (base, req)) in jobs.iter().enumerate() {
        let text = arg(req, "text")?;
        let order=cloud::prepare(&owner,"ElevenLabs",&json!({"confirmed":true,"cloud":{"model":req["model"],"voice":req["voice"],"format":"mp3"}}),text)?.context("Нет доступа к синтезу")?;
        let marker = base.with_extension("pending");
        fs::File::create_new(&marker)?;
        let cost = order.render_inner(text, &base.with_extension("wav"), true)?;
        write(
            &base.with_extension("json"),
            &json!({"request":req,"cost":cost}),
        )?;
        fs::remove_file(marker)?;
        if let Some(c) = cost {
            budget = budget
                .checked_add(c.saturating_sub(text.chars().count() as u32))
                .context("Лимит")?;
            ensure!(budget <= limit, "Остановка по стоимости");
        }
        if n % 10 == 0 {
            println!("{}/{}", n + 1, jobs.len())
        }
    }
    Ok(())
}
fn fit(st: &Studio, roles: &[Value; 2], job: &Value, raw: &Path, folder: &Path) -> Result<Value> {
    use crate::{arg, asr, audio, delivery};
    let id = arg(job, "id")?;
    let line = st.catalog.get(id)?;
    let target = st.original(id)?;
    let input = audio::measure(&audio::read(raw)?);
    let original = audio::measure(&audio::read(&target)?);
    let temp = tempfile::tempdir_in(folder)?;
    let active = input
        .samples
        .saturating_sub((input.lead_ms.saturating_sub(40) + input.tail_ms.saturating_sub(70)) * 48);
    let offset = (original.lead_ms.saturating_sub(35) * 48)
        .min(original.samples.saturating_sub(active * 5 / 6))
        .min(original.samples / 3);
    let ratio = active as f64 / (original.samples - offset) as f64;
    let result = audio::align(
        temp.path(),
        raw,
        &target,
        audio::Settings {
            trim: true,
            offset: (offset / 48) as u32,
            fit: ratio > 1.,
            ..Default::default()
        },
    )?;
    let wav = temp.path().join("ready.wav");
    let text = job["adapted"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| Draft::new(line).text);
    let words = asr::words(&text);
    let transcript = asr::transcribe(&st.config.root.join("gigaam"), &wav, &text)?;
    let errors = delivery::edits(&words, &asr::words(&transcript.text));
    let before = detect(st, &target)?;
    let after = detect(st, &wav)?;
    let role = arg(job, "role")?;
    let profile = if matches!(role, "lucia" | "jason") {
        let key = arg(&roles[usize::from(role == "jason")], "profile")?;
        Some(profiles::assess(st, key, &wav)?.percent)
    } else {
        None
    };
    let bytes = fs::read(&wav)?;
    let digest = blake3::hash(&bytes).to_hex().to_string();
    let dest = folder.join(format!("{digest}.wav"));
    if !dest.exists() {
        fs::hard_link(&wav, &dest)?
    }
    let accept = errors == 0 && result.ratio <= 1.38 && ratio >= 0.44;
    Ok(
        json!({"id":id,"role":role,"label":line.label,"text":text,"asr":transcript.text,"errors":errors,"words":words.len(),
        "ratio":ratio,"profile":profile,"mood":top(&before),"output":top(&after),"tag":job["tag"],"hash":digest,
        "rms":result.metrics.rms,"peak":result.metrics.peak,"accept":accept}),
    )
}
fn evaluate(st: &Studio) -> Result<()> {
    let dir = st.config.root.join("prologue");
    let runs = dir.join("raw");
    let out = dir.join("ready");
    fs::create_dir_all(&out)?;
    let roles = leads::prepared(st)?;
    let plan: Vec<Value> = serde_json::from_slice(&fs::read(dir.join("plan.json"))?)?;
    let mut list = vec![];
    let mut pending = 0;
    for job in &plan {
        let id = crate::arg(job, "id")?;
        let receipt = runs.join(format!("{id}.json"));
        if !receipt.is_file() {
            pending += 1;
            continue;
        }
        let meta: Value = serde_json::from_slice(&fs::read(&receipt)?)?;
        ensure!(meta["request"] == *job);
        let raw = runs.join(format!("{id}.wav"));
        let hash = blake3::hash(&fs::read(&raw)?).to_hex().to_string();
        let cache = out.join(format!("{id}.json"));
        let item = if let Ok(bytes) = fs::read(&cache)
            && let Ok(v) = serde_json::from_slice::<Value>(&bytes)
            && v["raw"] == hash
        {
            v
        } else {
            let mut item=fit(st,&roles,job,&raw,&out).unwrap_or_else(|e|json!({"id":id,"role":job["role"],"label":job["label"],"accept":false,"error":e.to_string()}));
            item["raw"] = json!(hash);
            write(&cache, &item)?;
            item
        };
        list.push(item);
        if list.len() % 10 == 0 {
            println!("Обработано {}", list.len())
        }
    }
    ensure!(pending == 0, "Не все дубли получены");
    write(&dir.join("checks.json"), &json!(list))?;
    println!(
        "Готовы {} из {}, прошли {}",
        list.len(),
        plan.len(),
        list.iter().filter(|v| v["accept"] == true).count()
    );
    Ok(())
}
#[test]
fn acting_cues_follow_context() {
    assert_eq!(direction("INT_PROLO_LI_STICKUP_1", "angry", 0.9), "shouts");
    assert_eq!(
        direction("INT_PROLO_DYE_ALARM2_L_1", "happy", 0.9),
        "panicked"
    );
    assert_eq!(direction("SOME_LINE", "happy", 0.4), "");
    assert_eq!(prompt("Тихо.", "whispers"), "[whispers] Тихо.");
    assert_eq!(prompt("Тихо.", ""), "Тихо.");
}
fn adaptation(label: &str) -> Option<(&'static str, &'static str)> {
    Some(match label.strip_prefix("INT_")? {
        "CHASE_ATPOS8_S_J_1" => ("urgent", "Ещё чуть-чуть!"),
        "CHASE_CMBFOCUS_START_J_1" => ("shouts", "Донни, живо!"),
        "CHASE_ESC_SHTOUT_RSP_J_01" => ("shouts", "Донни!"),
        "CHASE_ESC_SHTOUT_RSP_J_03" => ("urgent", "Пошли!"),
        "CHASE_GOTCASH_J_1" => ("urgent", "Взял! Валим!"),
        "CHASE_TIGER_J_1" => ("whispers", "Тихо."),
        "PROLO_C_EXIT_L_1" => ("annoyed", "Ты где был? Я заждалась!"),
        "PROLO_CARJACK1_L_01" => ("shouts", "Вылезай!"),
        "PROLO_CINE_COP_PICKUP1_3" => ("out of breath", "Сдаюсь! Чёрт, ничего не вижу!"),
        "PROLO_CINE_COP_PICKUP2_1" => ("stern", "Подъём!"),
        "PROLO_CINE_COP_PICKUP2_2" => ("tired", "Ладно."),
        "PROLO_CINE_COP_PICKUP2_3" => ("stern", "Задержана."),
        "PROLO_CINE_COP_PICKUP2_4" => (
            "out of breath",
            "Мне надо в кафе. Тут рядом. Мне надо обратно...",
        ),
        "PROLO_CIV_NO_01_L_02" => ("angry", "Я не шучу!"),
        "PROLO_CIV_NO_01_L_03" => ("angry", "Не беси!"),
        "PROLO_CIV_NO_01_L_05" => ("stern", "Не смотри!"),
        "PROLO_COMMON01_POS_1" => ("curious", "Что там?"),
        "PROLO_COMMON04_POS_1" => ("friendly", "Что нового?"),
        "PROLO_COMMON05_NEG_1" => ("sarcastic", "Так и будешь сидеть?"),
        "PROLO_COMMON06_POS_1" => ("serious", "С ней лучше не связываться."),
        "PROLO_COMMON09_NEG_1" => ("stern", "Я помню, ты мне пятнашку должна."),
        "PROLO_COMMON09_POS_1" => ("surprised", "Чарли, ты-то как здесь?"),
        "PROLO_COMMON11_NEG_1" => ("sarcastic", "Над губой тоже пусть пройдётся."),
        "PROLO_COMMON20_POS_1" => ("friendly", "Скажи, когда освободишься."),
        "PROLO_COMMON24_NEG_1" => ("annoyed", "Хватит всем всё выбалтывать."),
        "PROLO_COPSPOT2_L_1" => ("nervous", "Нет, нет!"),
        "PROLO_COPSPOT1_L_01_1" => ("curious", "Тогда вас арестовали?"),
        "PROLO_DYE_ALARM1_L_1" => ("surprised", "Что это?"),
        "PROLO_ES_REACT1_L_03" => ("sarcastic", "Вот чёрт! Как вовремя!"),
        "PROLO_ES_REACT2_L_02" => ("anxious", "Они повсюду!"),
        "PROLO_ES_REACT2_L_03" => ("urgent", "Надо оторваться!"),
        "PROLO_LI_INTERVIEW_2" => ("hesitant", "Да."),
        "PROLO_LI_INTERVIEW_3" => ("", "Садитесь."),
        "PROLO_LI_MCS4_Q10_1" => ("", "Вас сбили."),
        "PROLO_LI_MCS4_Q11_1" => ("", "Ого!"),
        "PROLO_PLYR_PICKUP_1" => ("nervous", "Надеюсь, тут всё."),
        "PROLO_STEF_SIT_L_03" => ("calm", "Садись, и начнём."),
        "PROLO_THREATEN_COUPLE3_1" => ("stern", "Слушайся, и всё будет хорошо!"),
        "PROLO_THREATEN_WOMAN1_1" => ("shouts", "Назад!"),
        "PROLO_TRY_RTRN_CAFE_L_01" => ("angry", "Чёрт!"),
        "PROLO_TRY_RTRN_CAFE_L_03" => ("angry", "Сука!"),
        "PROLO_TRY_RTRN_CAFE_L_05" => ("angry", "Чёрт!"),
        "PROLO_TRY_RTRN_CAFE_L_06" => ("urgent", "Давай, живей!"),
        "PROLO_VEH_CRASH_L_01" => ("shouts", "Блядь!"),
        "PROLO_VEH_CRASH_L_02" => ("shouts", "С дороги!"),
        "PROLO_VEH_CRASH_L_03" => ("shouts", "Свали!"),
        "PROLO_VEH_CRASH_L_04" => ("urgent", "Ну же!"),
        _ => return None,
    })
}
fn recut(st: &Studio) -> Result<()> {
    use crate::{arg, cloud};
    let limit = std::env::args()
        .nth(3)
        .and_then(|v| v.strip_prefix("--max-credits=")?.parse::<u64>().ok())
        .unwrap_or_default();
    let dir = st.config.root.join("prologue");
    let retakes = dir.join("retakes");
    fs::create_dir_all(&retakes)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("run.lock"))?;
    lock.try_lock().context("Уже идёт синтез")?;
    let checks: Vec<Value> = serde_json::from_slice(&fs::read(dir.join("checks.json"))?)?;
    let plan: Vec<Value> = serde_json::from_slice(&fs::read(dir.join("plan.json"))?)?;
    ensure!(checks.len() == plan.len());
    let mut budget = 0u64;
    let mut jobs = vec![];
    for (first, check) in plan.iter().zip(&checks) {
        let id = arg(first, "id")?;
        let line = st.catalog.get(id)?;
        let prior: Value =
            serde_json::from_slice(&fs::read(dir.join("raw").join(format!("{id}.json")))?)?;
        ensure!(prior["request"] == *first && check["id"] == id && check["label"] == line.label);
        budget += prior["cost"]
            .as_u64()
            .unwrap_or(arg(first, "text")?.chars().count() as u64);
        if check["accept"] == true {
            continue;
        }
        let Some((tag, adapted)) = adaptation(&line.label) else {
            continue;
        };
        let text = prompt(adapted, tag);
        let mut job = first.clone();
        job["adapted"] = json!(adapted);
        job["tag"] = json!(tag);
        job["text"] = json!(text);
        let base = retakes.join(id);
        if base.with_extension("json").exists() {
            let meta: Value = serde_json::from_slice(&fs::read(base.with_extension("json"))?)?;
            ensure!(meta["request"] == job);
            budget += meta["cost"].as_u64().unwrap_or(text.chars().count() as u64)
        } else {
            ensure!(
                !base.with_extension("pending").exists() && !base.with_extension("wav").exists()
            );
            budget += text.chars().count() as u64;
            jobs.push((base, job))
        }
    }
    println!(
        "Новых дублей {}, резерв с первым проходом {budget}",
        jobs.len()
    );
    if limit == 0 {
        return Ok(());
    }
    ensure!(limit <= 5000 && budget <= limit, "Недостаточный лимит");
    let owner = crate::team::Author {
        id: "owner".into(),
        name: "Студия".into(),
        role: "owner".into(),
    };
    let roles = leads::prepared(st)?;
    for (base, req) in jobs {
        let text = arg(&req, "text")?;
        let order=cloud::prepare(&owner,"ElevenLabs",&json!({"confirmed":true,"cloud":{"model":"eleven_v4","voice":req["voice"],"format":"mp3"}}),text)?.context("Нет провайдера")?;
        let marker = base.with_extension("pending");
        fs::File::create_new(&marker)?;
        let raw = base.with_extension("wav");
        let cost = order.render_inner(text, &raw, true)?;
        write(
            &base.with_extension("json"),
            &json!({"request":req,"cost":cost}),
        )?;
        fs::remove_file(marker)?;
        budget += u64::from(cost.unwrap_or(0)).saturating_sub(text.chars().count() as u64);
        ensure!(budget <= limit, "Превышение лимита");
        if let Ok(result) = fit(st, &roles, &req, &raw, &dir.join("ready")) {
            write(&base.with_extension("check"), &result)?;
        }
    }
    Ok(())
}
