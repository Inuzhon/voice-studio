//! Offline direction library and metered, opt-in ElevenLabs comparisons.
use crate::{
    catalog::Draft,
    emotion,
    story_cast::{roster, valid_role},
    studio::Studio,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::Path,
};
use voice_analysis::emotion::top;
mod audit;
mod batch;
mod checked;
mod drafts;
mod measure;
mod pauses;
pub(crate) mod police;
mod police_pack;
mod recast;
mod report;
pub(crate) mod retake;
mod story;
pub(crate) mod sync;
mod wave;
use batch::{plan, render};
use police_pack::Scope::{Police, Story};

fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    let tmp = tempfile::NamedTempFile::new_in(path.parent().context("Нет папки")?)?;
    serde_json::to_writer_pretty(tmp.as_file(), value)?;
    tmp.persist(path)?;
    Ok(())
}
#[derive(Clone, Deserialize, Serialize)]
struct Cue {
    role: String,
    name: String,
    id: String,
    label: String,
    text: String,
    ms: u32,
    source: String,
    similarity: Option<f64>,
    mood: String,
    confidence: f64,
    tag: String,
    distribution: Value,
}
fn collect(st: &Studio, dir: &Path, focus: &str) -> Result<()> {
    ensure!(
        !dir.join("plan.json").try_exists()?,
        "Для повторного отбора создай новую подборку"
    );
    let project = st.project.lock().unwrap();
    let view = st.speakers.lock().unwrap().view(&project);
    drop(project);
    let roles = roster(st, &view)?;
    let mut cues = Vec::new();
    let mut sorted: Vec<_> = roles.as_object().context("Нет ролей")?.iter().collect();
    sorted.sort_by_key(|(_, r)| r["slug"] != focus);
    for (name, r) in sorted {
        let role = r["slug"].as_str().unwrap_or("");
        if !valid_role(role) {
            continue;
        }
        let mut candidates = vec![];
        for (id, s) in &view.labels {
            if &s.name != name
                || s.percent.is_some_and(|p| p < 68.)
                || s.margin.is_some_and(|p| p < 12.)
            {
                continue;
            }
            let row = st.catalog.get(id)?;
            let text = Draft::new(row).text;
            let len = text.chars().count();
            if !(12..=83).contains(&len)
                || !(60000..=408000).contains(&row.samples)
                || text.contains(['[', ']', '~'])
                || text.contains(|c: char| c.is_ascii_digit())
                || !text.chars().any(|c| ('А'..='я').contains(&c))
                || text.split_whitespace().count() < 3
            {
                continue;
            }
            let scene = if row.story.is_some() { 0 } else { 1 };
            let quality = s.percent.unwrap_or(84.);
            let weight = len.abs_diff(33) as i32 + (85. - quality) as i32 + scene * 6;
            candidates.push((weight, id, s, row, text));
        }
        candidates.sort_by_key(|c| (c.0, c.1));
        let mut seen = HashSet::new();
        let start = cues.len();
        for (_, id, s, row, text) in candidates {
            if !seen.insert(text.to_lowercase()) {
                continue;
            }
            let data = emotion::inspect(st, id)?;
            let distribution = data["scores"].clone();
            let (mood, confidence) = top(&distribution)?;
            let mut tag = data["tag"].as_str().unwrap_or("").to_string();
            if tag.is_empty() {
                tag = if text.ends_with('?') {
                    "curious"
                } else if text.ends_with('!') {
                    "urgent"
                } else {
                    "calm"
                }
                .into();
            }
            cues.push(Cue {
                role: role.to_owned(),
                name: name.clone(),
                id: id.clone(),
                label: row.label.clone(),
                text,
                ms: row.samples / 48,
                source: s.source.into(),
                similarity: s.percent,
                mood: mood.into(),
                confidence,
                tag,
                distribution,
            });
            if cues.len() - start >= if role == focus { 108 } else { 35 } {
                break;
            }
        }
        println!("{role} · {}", cues.len() - start);
        save(&dir.join("collection.json"), &cues)?;
    }
    Ok(())
}
pub fn run(st: &Studio, args: &[String]) -> Result<()> {
    let key = args.first().context("--acting <подборка> <действие>")?;
    ensure!(valid_role(key), "Недопустимое имя подборки");
    let dir = st.config.root.join("acting").join(key);
    fs::create_dir_all(&dir)?;
    if let [cmd, sub] = &args[1..]
        && cmd == "retake"
        && matches!(sub.as_str(), "check" | "listen")
        && dir.join("session.json").is_file()
    {
        return retake::run(st, &dir, &args[2..]);
    }
    if let [cmd, chapter, first, last] = &args[1..]
        && cmd == "story-scan"
    {
        return story::scan(st, &dir, chapter.parse()?, first.parse()?, last.parse()?);
    }
    if let [cmd] = &args[1..]
        && matches!(cmd.as_str(), "police-mix" | "story-mix")
    {
        return police_pack::mix(st, &dir, if cmd == "story-mix" { Story } else { Police });
    }
    if let [cmd, shard, total] = &args[1..]
        && cmd == "measure"
    {
        return measure::run(st, &dir, shard.parse()?, total.parse()?);
    }
    if let [cmd] = &args[1..]
        && matches!(cmd.as_str(), "check-dubs" | "check-tight")
    {
        return checked::check(st, &dir, cmd == "check-tight");
    }
    if let [cmd] = &args[1..]
        && cmd == "draft-audit"
    {
        return audit::audit(st, &dir);
    }
    let lock = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join("session.lock"))?;
    lock.try_lock().context("Подборка занята")?;
    if args.get(1).is_some_and(|s| s == "retake") {
        return retake::run(st, &dir, &args[2..]);
    }
    match &args[1..] {
        [cmd] if cmd == "compare-dubs" => recast::compare(st, &dir),
        [cmd, role] if cmd == "recast" => recast::run(st, &dir, Some(role), false, false),
        [cmd, role, flag] if cmd == "recast" && flag == "--activate" => {
            recast::run(st, &dir, Some(role), true, false)
        }
        [cmd] if cmd == "recast-all" => recast::run(st, &dir, None, false, false),
        [cmd, flag] if cmd == "recast-all" && flag == "--activate" => {
            recast::run(st, &dir, None, true, false)
        }
        [cmd] if cmd == "recast-stream" => recast::run(st, &dir, None, false, true),
        [cmd, flag] if cmd == "recast-stream" && flag == "--write" => {
            recast::run(st, &dir, None, true, true)
        }
        [cmd, rest @ ..] if cmd == "stream-export" => checked::export(st, &dir, rest),
        [cmd, chapter] if cmd == "draft-queue" => drafts::queue(st, &dir, chapter.parse()?, false),
        [cmd, chapter, flag] if cmd == "draft-queue" && flag == "--imported" => {
            drafts::queue(st, &dir, chapter.parse()?, true)
        }
        [cmd] if cmd == "draft-list" => drafts::run(st, &dir, 0, false),
        [cmd, n] if cmd == "draft-prepare" => drafts::run(st, &dir, n.parse()?, false),
        [cmd, n, flag] if cmd == "draft-run" && flag == "--start" => {
            drafts::run(st, &dir, n.parse()?, true)
        }
        [cmd] if cmd == "install-dubs" => checked::install(st, &dir, false),
        [cmd, flag] if cmd == "install-dubs" && flag == "--activate" => {
            checked::install(st, &dir, true)
        }
        [cmd] if cmd == "inventory" => wave::inventory(st, &dir),
        [cmd, prefix] if cmd == "story-splice" => wave::splice(st, &dir, prefix),
        [cmd, prefix] if cmd == "story-pauses" => pauses::run(st, &dir, prefix),
        [cmd, prefix] if cmd == "timing-publish" => pauses::publish(st, &dir, prefix, false),
        [cmd, prefix, flag] if cmd == "timing-publish" && flag == "--activate" => {
            pauses::publish(st, &dir, prefix, true)
        }
        [cmd, flag] if cmd == "timing-rollback" && flag == "--activate" => {
            police_pack::rollback(st, &dir.join("timing"))
        }
        [cmd] if cmd == "story-plan" => story::plan(st, &dir),
        [cmd] if cmd == "story-build" => police_pack::build(st, &dir, "", Story),
        [cmd] if cmd == "story-verify" => police_pack::publish(st, &dir, "verify", Story),
        [cmd] if cmd == "story-publish" => police_pack::publish(st, &dir, "preview", Story),
        [cmd, flag] if cmd == "story-publish" && flag == "--activate" => {
            police_pack::publish(st, &dir, "publish", Story)
        }
        [cmd, flag] if cmd == "story-rollback" && flag == "--activate" => {
            police_pack::rollback(st, &dir)
        }
        [cmd, dest] if cmd == "police-steady" && valid_role(dest) => {
            batch::steady(&dir, &st.config.root.join("acting").join(dest))
        }
        [cmd, dest] if cmd == "police-resume" && valid_role(dest) => {
            batch::resume(&dir, &st.config.root.join("acting").join(dest))
        }
        [cmd, alt] if cmd == "police-build" && valid_role(alt) => {
            police_pack::build(st, &dir, alt, Police)
        }
        [cmd] if cmd == "police-build" => police_pack::build(st, &dir, "", Police),
        [cmd] if cmd == "police-verify" => police_pack::publish(st, &dir, "verify", Police),
        [cmd, flag] if cmd == "police-publish" && flag == "--activate" => {
            police_pack::publish(st, &dir, "publish", Police)
        }
        [cmd] if cmd == "police-publish" => police_pack::publish(st, &dir, "preview", Police),
        [cmd, flag] if cmd == "police-rollback" && flag == "--activate" => {
            police_pack::rollback(st, &dir)
        }
        [cmd] if cmd == "police-scan" => police::scan(st, &dir),
        [cmd] if cmd == "police-plan" => police::plan(st, &dir),
        [cmd, source] if cmd == "police-revise" && valid_role(source) => {
            police::revise(st, &dir, source)
        }
        [cmd, cap, n, workers, confirm] if cmd == "police-render" && confirm == "--confirmed" => {
            batch::run_batch(st, &dir, cap.parse()?, n.parse()?, workers.parse()?, true)
        }
        [cmd] if cmd == "report" => report::run(st, &dir),
        [cmd, focus] if cmd == "plan" => plan(st, &dir, focus),
        [cmd, cap, n, workers, confirm] if cmd == "render" && confirm == "--confirmed" => {
            render(st, &dir, cap.parse()?, n.parse()?, workers.parse()?)
        }
        [cmd, focus] if cmd == "scan" => collect(st, &dir, focus),
        _ => bail!("Укажи действие"),
    }
}
