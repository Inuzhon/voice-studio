//! Offline casting on original mission audio. Names are supplied by the editor.
use crate::{catalog::Line, studio::Studio};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs};
use voice_project::profiles::gallery::Print;

#[derive(Default, serde::Serialize)]
struct Role {
    lead: bool,
    slug: String,
    eleven: bool,
    missions: BTreeMap<String, [usize; 2]>,
}

/// Only publish editorial metadata. Provider IDs and account responses stay local.
pub fn roster(st: &Studio, view: &voice_project::profiles::gallery::View) -> Result<Value> {
    let dir = st.config.root.join("lead-cast");
    let mut roles = BTreeMap::<String, Role>::new();
    if dir.is_dir() {
        for item in fs::read_dir(dir)? {
            let path = item?.path();
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let lead = name == "profiles.json";
            let eleven = name.ends_with("-eleven.json");
            if !lead && !eleven && !name.ends_with("-story.json") {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else { continue };
            let Ok(data) = serde_json::from_slice::<Value>(&bytes) else {
                continue;
            };
            let entries = data
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_else(|| std::slice::from_ref(&data));
            for record in entries {
                let Some(actor) = record["profile"]
                    .as_str()
                    .and_then(|k| view.profile_names.get(k))
                else {
                    continue;
                };
                let role = roles.entry(actor.clone()).or_default();
                role.lead |= lead;
                role.eleven |= eleven && record["id"].is_string();
                if let Some((slug, _)) = name.rsplit_once('-')
                    && valid_role(slug)
                {
                    role.slug = slug.to_string();
                }
            }
        }
    }
    for (id, label) in &view.labels {
        if label.name.is_empty() {
            continue;
        }
        let Some(place) = st.catalog.get(id).ok().and_then(|r| r.story) else {
            continue;
        };
        let role = roles.entry(label.name.clone()).or_default();
        let counts = role.missions.entry(place.group.to_string()).or_default();
        counts[usize::from(label.source == "guess")] += 1;
    }
    Ok(json!(roles))
}

fn report(st: &Studio) -> Result<()> {
    let g = st.gallery(&json!({}))?;
    println!("Проверено {}", g["analyzed"]);
    for (name, role) in g["cast"].as_object().context("Нет актёров")? {
        let counts = &g["voices"][name];
        let missions = role["missions"].as_object().context("Нет миссий")?;
        let known = missions
            .iter()
            .filter(|(_, pair)| pair[0].as_u64().unwrap_or_default() > 0)
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        println!(
            "{name}: {} + {} · {} из {} групп с эталоном или назначением · {}",
            counts["examples"],
            counts["guessed"],
            known.len(),
            missions.len(),
            known.join(", ")
        );
    }
    Ok(())
}

pub(crate) fn unpack(st: &Studio, rows: &[&Line]) -> Result<()> {
    let clips = rows.iter().map(|l| l.clip()).collect::<Result<Vec<_>>>()?;
    let tmp = tempfile::tempdir_in(&st.config.root)?;
    let paths =
        voice_core::archive::extract_bank(&st.config.tools, &clips, &tmp.path().join("source"))?;
    for (row, wav) in rows.iter().zip(paths) {
        let dir = st.folder(&row.id)?;
        fs::create_dir_all(&dir)?;
        let dest = dir.join("original.wav");
        if !dest.exists() {
            fs::hard_link(wav, dest)?;
        }
    }
    Ok(())
}

fn scan(st: &Studio, pattern: &str, max: usize, min_ms: u32) -> Result<()> {
    ensure!((1000..=12000).contains(&min_ms), "Минимум 1000–12000 мс");
    ensure!((1..=5000).contains(&max), "Нужен предел от 1 до 5000");
    let re = regex::Regex::new(pattern)?;
    let root = &st.config.root;
    let mut groups = BTreeMap::<_, Vec<&Line>>::new();
    let mut todo = vec![];
    let gallery = st.speakers.lock().unwrap();
    let mut bytes = 0;
    for &i in &st.catalog.story.order {
        let row = &st.catalog.rows[i];
        if row.story.is_none()
            || row.status != "single"
            || !(48 * min_ms..=576000).contains(&row.samples)
            || !re.is_match(&row.label)
            || gallery.duration(&row.id).is_some()
        {
            continue;
        }
        if !st.folder(&row.id)?.join("original.wav").is_file() {
            groups
                .entry((&row.archive, &row.selector))
                .or_default()
                .push(row);
            bytes += u64::from(row.samples) * 2;
        }
        todo.push(row);
        if todo.len() == max {
            break;
        }
    }
    drop(gallery);
    ensure!(
        fs2::available_space(root)? > bytes + 1_000_000_000,
        "Недостаточно места"
    );
    println!("Оригиналов {} · контейнеров {}", todo.len(), groups.len());
    let mut skipped = 0;
    for rows in groups.values() {
        if let Err(e) = unpack(st, rows) {
            eprintln!("{} · пропущено {} · {e:#}", rows[0].label, rows.len());
        }
    }
    let mut count = 0;
    for part in todo.chunks(64) {
        let mut batch = vec![];
        for row in part {
            let path = st.folder(&row.id)?.join("original.wav");
            if !path.try_exists()? {
                skipped += 1;
                continue;
            }
            let pcm = crate::audio::read(&path)?;
            ensure!(pcm.len() == row.samples as usize, "Длительность изменилась");
            if crate::similarity::active(&pcm).is_err() {
                continue;
            }
            batch.push((row.id.clone(), Print::read(root, &path)?));
        }
        count += batch.len();
        st.speakers.lock().unwrap().save(root, batch)?;
        println!("Сохранено {count}");
    }
    ensure!(
        skipped == 0,
        "Не извлечено {skipped} оригиналов, остальные результаты сохранены"
    );
    Ok(())
}
fn line<'a>(st: &'a Studio, key: &str) -> Result<&'a Line> {
    let mut matches = st
        .catalog
        .rows
        .iter()
        .filter(|l| l.status == "single" && (l.label == key || l.id == key));
    let row = matches
        .next()
        .with_context(|| format!("Нет реплики {key}"))?;
    ensure!(
        matches.next().is_none(),
        "Неоднозначная метка {key}, укажи ID"
    );
    Ok(row)
}
fn rank(st: &Studio, keys: &[String]) -> Result<()> {
    let p = st.project.lock().unwrap();
    let mut gallery = st.speakers.lock().unwrap();
    let labels = gallery.view(&p);
    let mut ids = vec![];
    for key in keys {
        let row = line(st, key)?;
        ensure!(
            gallery.duration(&row.id).is_some(),
            "Сначала обработай {key} командой scan"
        );
        ids.push(row.id.clone());
    }
    for (id, score, ms) in gallery.neighbors(&ids)?.into_iter().take(100) {
        let row = st.catalog.get(id)?;
        let name = labels.labels.get(id).map_or("", |s| &s.name);
        println!("{score:4.1} {ms:4} {name} {} {}", row.label, row.ru);
    }
    Ok(())
}
pub fn valid_role(role: &str) -> bool {
    (1..=48).contains(&role.len())
        && role
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}
#[test]
fn role_is_a_single_local_key() {
    assert!(valid_role("actor-12_test"));
    for bad in ["", "../actor", "a/b", "a\\b", "x.json", "a b"] {
        assert!(!valid_role(bad));
    }
}
fn discover(st: &Studio, pattern: &str) -> Result<()> {
    let re = regex::Regex::new(pattern)?;
    let p = st.project.lock().unwrap();
    let mut gallery = st.speakers.lock().unwrap();
    let view = gallery.view(&p);
    drop(p);
    let mut items: Vec<_> = st
        .catalog
        .rows
        .iter()
        .filter(|r| {
            r.story.is_some() && view.matches(&r.id, "", "uncertain") && re.is_match(&r.label)
        })
        .collect();
    items.sort_by_key(|r| std::cmp::Reverse(r.samples));
    let ids: Vec<_> = items.iter().map(|r| r.id.as_str()).collect();
    for group in gallery.discover(&ids)?.iter().take(40) {
        let keys = group
            .iter()
            .take(4)
            .map(|id| st.catalog.get(id).map(|r| r.label.as_str()))
            .collect::<Result<Vec<_>>>()?;
        let ms: usize = group.iter().filter_map(|id| gallery.duration(id)).sum();
        println!("{} · {} с · {}", group.len(), ms / 1000, keys.join(" "));
    }
    Ok(())
}
fn verify(st: &Studio) -> Result<()> {
    let list = voice_providers::eleven::list()?;
    ensure!(list["more"] != true, "Сверь полный список голосов");
    let voices = list["voices"].as_array().context("Нет голосов")?;
    let mut ok = 0;
    let mut total = 0;
    for item in fs::read_dir(st.config.root.join("lead-cast"))? {
        let path = item?.path();
        let Some(slug) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix("-eleven.json"))
        else {
            continue;
        };
        if !valid_role(slug) {
            continue;
        }
        let r: Value = serde_json::from_slice(&fs::read(path.as_path())?)?;
        total += 1;
        if !voices
            .iter()
            .any(|v| v["category"] == "cloned" && v["id"] == r["id"])
        {
            println!("{slug} · нет в аккаунте");
        } else if let Err(e) = voice_providers::eleven::check_receipt(&r) {
            println!("{slug} · {e}");
        } else {
            ok += 1;
            println!("{slug} · в аккаунте, подтверждение не требуется");
        }
    }
    println!("Готово {ok} из {total}");
    ensure!(ok == total, "Проверь статусы ролей");
    Ok(())
}
pub fn run(st: &Studio, args: &[String]) -> Result<()> {
    let _lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(st.config.root.join("story-cast.lock"))?;
    if !args
        .first()
        .is_some_and(|s| matches!(s.as_str(), "rank" | "report" | "discover"))
    {
        _lock.try_lock().context("Другой подбор уже работает")?;
    }
    match args {
        [cmd, pat] if cmd == "discover" => discover(st, pat),
        [cmd] if cmd == "verify" => verify(st),
        [cmd] if cmd == "report" => report(st),
        [cmd, slug, actor, keys @ ..]
            if matches!(cmd.as_str(), "check" | "prepare") && valid_role(slug) =>
        {
            let rows = keys
                .iter()
                .map(|k| line(st, k))
                .collect::<Result<Vec<_>>>()?;
            crate::leads::prepare_story(st, slug, actor, &rows, cmd == "prepare")
        }
        [cmd, slug, confirm]
            if cmd == "upload" && valid_role(slug) && confirm == "--confirm-rights-and-upload" =>
        {
            crate::leads::upload_story(st, slug)
        }
        [cmd, keys @ ..] if cmd == "rank" => rank(st, keys),
        [cmd, pat, max] if cmd == "scan" => scan(st, pat, max.parse()?, 1500),
        [cmd, pat, max, ms] if cmd == "scan" => scan(st, pat, max.parse()?, ms.parse()?),
        _ => bail!(
            "--story-cast scan <выражение> <предел> [минимум мс] | discover <выражение> | rank <метки> | check/prepare <код> <имя> <метки> | upload <код> --confirm-rights-and-upload | report | verify"
        ),
    }
}
