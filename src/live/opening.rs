//! Private cue sheets and recorded takes live outside the source tree.
use super::*;
use crate::{cloud, emotion};
#[derive(Serialize, Deserialize, Debug)]
struct Cue {
    bank: String,
    start: usize,
    end: usize,
    role: String,
    tag: String,
    text: String,
}
impl Cue {
    fn key(&self) -> String {
        blake3::hash(&serde_json::to_vec(self).expect("serializable cue")).to_string()[..24]
            .to_owned()
    }
    fn prompt(&self) -> String {
        emotion::prompt(&self.text, &self.tag)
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
                && start >= ends.insert(p[0], end).unwrap_or_default(),
            "Проверь время {line}"
        );
        cues.push(Cue {
            bank: p[0].into(),
            start,
            end,
            role: p[3].into(),
            tag: if p[4] == "-" {
                String::new()
            } else {
                p[4].into()
            },
            text: p[5].into(),
        });
    }
    ensure!(!cues.is_empty());
    Ok(cues)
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
    let cues = parse(&fs::read_to_string(root.join("lines.txt"))?)?;
    let arg = std::env::args().nth(3).unwrap_or_default();
    if arg == "playback" {
        return tracks::playback(&root);
    }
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
    ensure!(limit <= 2401, "Превышен остаток лимита");
    let raw = root.join("raw");
    fs::create_dir_all(&raw)?;
    let mut spent = 0u64;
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
        }
    }
    for c in &cues {
        let base = raw.join(c.key());
        if base.with_extension("json").exists() {
            let r: Value = serde_json::from_slice(&fs::read(base.with_extension("json"))?)?;
            ensure!(r["cue"] == json!(c) && base.with_extension("wav").is_file());
            continue;
        }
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
    for c in pending {
        let role = c.role.as_str();
        let voice = if matches!(role, "lucia" | "jason") {
            let r: Value = serde_json::from_slice(&fs::read(
                st.config.root.join(format!("lead-cast/{role}-eleven.json")),
            )?)?;
            let key = crate::arg(&r, "id")?;
            ensure!(
                r["verification"] == false
                    && voices
                        .iter()
                        .any(|v| v["category"] == "cloned" && v["id"] == key)
            );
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
    let mut recorded = BTreeMap::new();
    for (c, order) in jobs {
        let text = c.prompt();
        let base = raw.join(c.key());
        if let Some(first) = recorded.insert((&c.role, text.clone()), base.with_extension("wav")) {
            fs::hard_link(&first, base.with_extension("wav"))?;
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
fn cue_bounds_and_order_are_per_track() {
    let cues = parse("intro 100 200 Actor - text\ncafe 0 300 Actor calm two words").unwrap();
    assert_eq!(cues[0].prompt(), "text");
    assert_eq!(cues[1].prompt(), "[calm] two words");
    assert!(parse("intro 100 200 Actor - first\nintro 190 300 Actor - second").is_err());
    assert!(parse("intro 100 100 Actor - empty").is_err());
    assert!(parse("../outside 0 200 Actor - invalid").is_err());
}
