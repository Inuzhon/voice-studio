//! Compare original dialogue with the local cast before committing any credits.
use super::*;
use batch::Trial;
use voice_analysis::similarity;
use voice_project::catalog::Line;
use voice_providers::{Tuning, eleven};

// Some scripted conversations (e.g. greetings between missions) have no
// chapter number. Require the exact catalogue label in addition to the ID.
fn unplaced(row: &Line) -> bool {
    row.story.is_none()
        && row.ambient.is_none()
        && row.archive == "pack/story000/story000.rpf"
        && row.bank.starts_with("audio/sfx/story000.speech.scripted.")
        && !row.label.is_empty()
}

pub(super) fn allowed(row: &Line, t: &Trial) -> bool {
    row.status == "single"
        && ((row.story.is_some() && t.mode == "story") || (unplaced(row) && t.mode == "scripted"))
        && !police::chase(row)
        && row.id == t.id
        && (t.profile.starts_with("profile:") || t.profile.starts_with("stock:"))
}
// Use an existing paid comparison take without changing its mode, key or
// receipt. Only the offline checker and explicit release picks accept these.
pub(super) fn recorded(row: &Line, t: &Trial) -> bool {
    allowed(row, t)
        || (row.status == "single"
            && row.id == t.id
            && (row.story.is_some() || unplaced(row))
            && !police::chase(row)
            && t.profile.starts_with("profile:")
            && matches!(
                t.mode.as_str(),
                "base" | "match" | "express" | "steady" | "plain"
            )
            && t.tuning
                .seed
                .is_some_and(|seed| t.key == format!("{}-{}-{}-{seed}", t.role, t.id, t.mode)))
}
// An alternate line with the same reading needs its own timing. The original
// receipt stays byte-for-byte intact. Both IDs are explicit in the new key.
pub(super) fn receipt_matches(t: &Trial, paid: &Value) -> bool {
    let mut expected = json!(t);
    if paid == &expected {
        return true;
    }
    let Some(source) = paid["id"].as_str() else {
        return false;
    };
    if !matches!(t.mode.as_str(), "story" | "scripted")
        || !t.profile.starts_with("profile:")
        || !voice_live::hex(source, 24)
        || source == t.id
    {
        return false;
    }
    let original = format!("{}-{source}-{}", t.role, t.mode);
    if t.key != format!("{original}-for-{}", t.id) {
        return false;
    }
    expected["id"] = json!(source);
    expected["key"] = json!(original);
    paid == &expected
}

#[test]
fn unplaced_stock_needs_a_unique_scripted_line() -> Result<()> {
    let id = "a".repeat(24);
    let mut t: Trial = serde_json::from_value(json!({
        "id":id,"key":format!("guest-{id}-scripted"),"role":"guest","mode":"scripted",
        "profile":"stock:Alex","voice":"test","text":"Да.","tag":"calm",
        "tuning":{"similarity":90,"stability":50,"seed":5}
    }))?;
    let mut row = Line {
        id,
        label: "GREETING_1".into(),
        archive: "pack/story000/story000.rpf".into(),
        bank: "audio/sfx/story000.speech.scripted.greetings".into(),
        status: "single".into(),
        samples: 48000,
        ambient: None,
        story: None,
        original_text: Default::default(),
        wave: String::new(),
        stream: String::new(),
        hint: String::new(),
        ru: String::new(),
        en: String::new(),
        container: String::new(),
        selector: String::new(),
        search: String::new(),
    };
    assert!(allowed(&row, &t));
    t.mode = "story".into();
    assert!(!allowed(&row, &t));
    t.mode = "scripted".into();
    row.status = "ambiguous".into();
    assert!(!allowed(&row, &t));
    row.status = "single".into();
    row.ambient = Some("pedestrian".into());
    assert!(!allowed(&row, &t));
    row.ambient = None;
    row.bank = "audio/sfx/story000.speech.other".into();
    assert!(!allowed(&row, &t));
    Ok(())
}

#[test]
fn reuse_requires_both_ids_and_the_identical_performance() -> Result<()> {
    let src = "a".repeat(24);
    let dst = "b".repeat(24);
    let mut t: Trial = serde_json::from_value(json!({
        "id":src,"key":format!("role-{src}-story"),"role":"role","mode":"story",
        "profile":"profile:role","voice":"test","text":"Да.","tag":"calm",
        "tuning":{"similarity":95,"stability":50,"seed":5}
    }))?;
    let paid = json!(t);
    assert!(receipt_matches(&t, &paid));
    t.id = dst.clone();
    assert!(!receipt_matches(&t, &paid));
    t.key = format!("role-{src}-story-for-{dst}");
    assert!(receipt_matches(&t, &paid));
    for field in [
        "text", "role", "tag", "tuning", "voice", "profile", "id", "key", "mode",
    ] {
        let mut other = paid.clone();
        other[field] = json!("changed");
        assert!(!receipt_matches(&t, &other), "{field}");
    }
    Ok(())
}
pub(super) fn stock(v: &Value, name: &str) -> bool {
    v["category"] == "premade"
        && v["name"].as_str().and_then(|s| s.split_whitespace().next()) == Some(name)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    id: String,
    role: String,
    scripted_label: Option<String>,
    text: Option<String>,
    tag: Option<String>,
    stock: Option<String>,
    tuning: Tuning,
}
pub(super) fn plan(st: &Studio, dir: &Path) -> Result<()> {
    ensure!(
        !dir.join("takes").try_exists()? && !dir.join("locked-plan.json").try_exists()?,
        "Подборка уже записывается"
    );
    let parts: Vec<Part> = serde_json::from_slice(&fs::read(dir.join("selection.json"))?)?;
    let account = eleven::list()?;
    let voices = account["voices"].as_array().context("Нет голосов")?;
    let mut seen = HashSet::new();
    let mut cast = BTreeMap::new();
    let mut jobs = vec![];
    for p in parts {
        let row = st.catalog.get(&p.id)?;
        let mode = if let Some(label) = p.scripted_label {
            ensure!(unplaced(row) && row.label == label, "Проверь метку {label}");
            "scripted"
        } else {
            ensure!(row.story.is_some(), "Нет главы для {}", row.label);
            "story"
        };
        ensure!(valid_role(&p.role) && seen.insert(p.id.clone()) && row.status == "single");
        let (profile, voice) = if let Some(name) = p.stock {
            let v = voices
                .iter()
                .find(|v| stock(v, &name))
                .with_context(|| format!("Нет голоса {name}"))?;
            (format!("stock:{name}"), crate::arg(v, "id")?.to_owned())
        } else {
            let r: Value = serde_json::from_slice(&fs::read(
                st.config
                    .root
                    .join(format!("lead-cast/{}-eleven.json", p.role)),
            )?)?;
            if !cast.contains_key(&p.role) {
                eleven::check_receipt(&r)?;
            }
            ensure!(
                voices
                    .iter()
                    .any(|v| v["category"] == "cloned" && v["id"] == r["id"])
            );
            (
                crate::arg(&r, "profile")?.to_owned(),
                crate::arg(&r, "id")?.to_owned(),
            )
        };
        ensure!(
            cast.insert(p.role.clone(), voice.clone())
                .is_none_or(|old| old == voice),
            "Смена голоса {}",
            p.role
        );
        let text = p.text.unwrap_or_else(|| Draft::new(row).text);
        ensure!(
            !text.trim().is_empty() && !text.contains(['[', ']', '~']),
            "Проверь текст {}",
            row.label
        );
        let tag = match p.tag {
            Some(tag) => tag,
            None => {
                let info = emotion::inspect(st, &p.id)?;
                match info["tag"].as_str().unwrap_or("") {
                    "" if text.ends_with('?') => "curious",
                    "" if text.ends_with('!') => "urgent",
                    "" => "calm",
                    s => s,
                }
                .to_owned()
            }
        };
        let job = Trial {
            key: format!("{}-{}-{mode}", p.role, p.id),
            role: p.role,
            id: p.id,
            profile,
            voice,
            text,
            tag,
            mode: mode.into(),
            tuning: p.tuning,
        };
        ensure!(allowed(row, &job));
        jobs.push(job);
    }
    ensure!(!jobs.is_empty());
    println!(
        "Ролей {} · реплик {} · символов {}",
        cast.len(),
        jobs.len(),
        jobs.iter()
            .map(|t| voice_providers::prompt(&t.text, &t.tag).chars().count())
            .sum::<usize>()
    );
    save(&dir.join("plan.json"), &jobs)
}

pub(super) fn scan(st: &Studio, dir: &Path, chapter: u8, first: u16, last: u16) -> Result<()> {
    ensure!(
        (1..=5).contains(&chapter) && first <= last,
        "Проверь диапазон миссий"
    );
    let root = &st.config.root;
    let mut roles = BTreeMap::new();
    for file in fs::read_dir(root.join("lead-cast"))? {
        let file = file?;
        let name = file.file_name();
        let Some(slug) = name.to_str().and_then(|n| n.strip_suffix("-eleven.json")) else {
            continue;
        };
        let r: Value = serde_json::from_slice(&fs::read(file.path())?)?;
        let key = crate::arg(&r, "profile")?
            .strip_prefix("profile:")
            .context("Нет профиля")?;
        ensure!(valid_role(slug) && key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()));
        let p: Value =
            serde_json::from_slice(&fs::read(root.join(format!("profiles/{key}.json")))?)?;
        let center: Vec<f32> = serde_json::from_value(p["center"].clone())?;
        ensure!(p["id"] == key && center.len() == 256);
        roles.insert(slug.to_owned(), center);
    }
    ensure!(roles.len() >= 2, "Нужны профили персонажей");
    let dest = dir.join("casting");
    fs::create_dir_all(&dest)?;
    let mut n = 0;
    for &i in &st.catalog.story.order {
        let row = &st.catalog.rows[i];
        let Some(place) = row.story else { continue };
        if place.chapter != chapter
            || !(first..=last).contains(&place.number)
            || row.status != "single"
            || row.samples > 576000
        {
            continue;
        }
        let path = dest.join(format!("{}.json", row.id));
        if path.is_file() {
            continue;
        }
        let source = match st.original(&row.id) {
            Ok(src) => src,
            Err(e) => {
                eprintln!("{} · {e}", row.label);
                continue;
            }
        };
        let Ok((vec, ms, _)) = similarity::embedding(root, &source) else {
            continue;
        };
        let mut scores = roles
            .iter()
            .map(|(role, center)| Ok((role, similarity::cosine(&vec, center)?)))
            .collect::<Result<Vec<_>>>()?;
        scores.sort_by(|a, b| b.1.total_cmp(&a.1));
        let (role, top) = scores[0];
        let margin = top - scores[1].1;
        save(
            &path,
            &json!({"id":row.id,"label":row.label,"text":Draft::new(row).text,"role":role,"score":top,"margin":margin,"active_ms":ms,"scores":scores,"samples":row.samples}),
        )?;
        n += 1;
        if n % 50 == 0 {
            println!("Проверено {n} · {}", row.label);
        }
    }
    println!("Новых сравнений {n}");
    Ok(())
}
