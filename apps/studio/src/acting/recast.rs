//! Publish explicitly selected takes. Keep a rollback for live edits or build a standalone stream.
use super::{Studio, batch, pauses, police_pack, story, valid_role};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use voice_core::audio;
use voice_live::{Route, TABLE_BYTES, Table, atomic, bounded, index, wav};
use voice_speech::asr;
mod base;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pick {
    batch: String,
    id: String,
    hash: String,
    // Empty string means this line is not yet dubbed. Never infer permission
    // to replace an unknown installed take from a matching character name.
    previous: String,
    #[serde(default)]
    heard: bool,
}

fn signature(r: &Route) -> Result<blake3::Hash> {
    Ok(blake3::hash(&serde_json::to_vec(&r.packets)?))
}
fn digest(data: &[u8]) -> String {
    blake3::hash(data).to_string()
}
fn data(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&bounded(path, TABLE_BYTES)?)?)
}

// Score the final timing and gain, not the longer source MP3. Short
// interjections are valid takes but insufficient evidence of identity.
pub(super) fn compare(st: &Studio, dir: &Path) -> Result<()> {
    use voice_analysis::similarity::{cosine, embedding};
    let root = &st.config.root;
    let jobs = batch::jobs(dir)?;
    ensure!(data(&dir.join("locked-plan.json"))? == json!(jobs));
    let mut scores = vec![];
    let mut short = 0;
    for job in &jobs {
        let id = &job.id;
        ensure!(voice_live::hex(id, 24) && job.profile.starts_with("profile:"));
        let check = data(&dir.join(format!("checks/{id}.json")))?;
        ensure!(check["id"] == *id && check["text"] == job.text);
        if !matches!(check["reason"].as_str(), Some("pass" | "words")) {
            continue;
        }
        let path = dir.join(format!("listen/{id}.wav"));
        ensure!(check["hash"] == digest(&bounded(&path, 4 << 20)?));
        let original = st.original(id)?;
        let short_sample = |p: &Path| -> Result<bool> {
            Ok(voice_analysis::similarity::active(&audio::read(p)?).unwrap_or_default() < 900)
        };
        if short_sample(&path)? || short_sample(&original)? {
            short += 1;
            continue;
        }
        let (a, _, _) = embedding(root, &original)?;
        let (b, _, _) = embedding(root, &path)?;
        let direct = 100. * cosine(&a, &b)?;
        let profile = voice_project::profiles::center_similarity(root, &job.profile, &path)?;
        scores.push(json!({"id":id, "hash":check["hash"], "direct":direct, "profile":profile}));
    }
    atomic(
        &dir.join("fit-scores.json"),
        &serde_json::to_vec(&scores)?,
        true,
    )?;
    println!("Оценено {} · коротких {short}", scores.len());
    Ok(())
}

fn check_fit(pick: &Pick, job: &batch::Trial, check: &Value) -> Result<()> {
    ensure!(
        check["id"] == pick.id
            && check["hash"] == pick.hash
            && check["role"] == job.role
            && check["text"] == job.text,
        "Изменился дубль {}",
        pick.id
    );
    let exact = check["ok"] == true
        && check["reason"] == "pass"
        && ["before", "after"].into_iter().all(|k| {
            check[k]
                .as_str()
                .is_some_and(|s| asr::words(s) == asr::words(&job.text))
        });
    ensure!(
        exact
            || (pick.heard
                && check["reason"] == "words"
                && check["before"].is_string()
                && check["after"].is_string()),
        "Нужно проверить слова {}",
        pick.id
    );
    ensure!(
        check["speed"]
            .as_f64()
            .is_some_and(|n| (1.0..=1.250001).contains(&n)),
        "Проверь темп {}",
        pick.id
    );
    Ok(())
}

struct Assignment {
    profile: String,
    voice: String,
    actor: Option<String>,
}

// The paid renderer checked the exact premade name and voice against the
// provider. Reuse that binding only for a new standalone story route. Never
// interpret a stock label as the receipt for a cloned character.
fn stock_assignment(job: &batch::Trial, standalone: bool, previous: &str) -> Result<Assignment> {
    let name = job
        .profile
        .strip_prefix("stock:")
        .context("Нет имени голоса")?;
    ensure!(
        standalone
            && previous.is_empty()
            && matches!(job.mode.as_str(), "story" | "scripted")
            && job.key == format!("{}-{}-{}", job.role, job.id, job.mode)
            && !name.is_empty()
            && name.len() <= 64
            && name.chars().all(|c| c.is_alphabetic() || c == '-')
            && !job.voice.is_empty()
            && job.voice.len() <= 128
            && job.voice.bytes().all(|b| b.is_ascii_alphanumeric()),
        "Проверь готовый голос {}",
        job.role
    );
    Ok(Assignment {
        profile: job.profile.clone(),
        voice: job.voice.clone(),
        actor: None,
    })
}

fn role_info(st: &Studio, role: &str) -> Result<Assignment> {
    ensure!(valid_role(role), "Укажи код роли");
    let receipt = data(&st.config.root.join(format!("lead-cast/{role}-eleven.json")))?;
    let story_info = st.config.root.join(format!("lead-cast/{role}-story.json"));
    let actor = if story_info.is_file() {
        let v = data(&story_info)?;
        ensure!(v["profile"] == receipt["profile"]);
        Some(crate::arg(&v, "actor")?.to_owned())
    } else {
        None
    };
    Ok(Assignment {
        profile: crate::arg(&receipt, "profile")?.to_owned(),
        voice: crate::arg(&receipt, "id")?.to_owned(),
        actor,
    })
}

pub(super) fn run(
    st: &Studio,
    dir: &Path,
    role: Option<&str>,
    write: bool,
    stream: bool,
) -> Result<()> {
    ensure!(role.is_none_or(valid_role), "Укажи код роли");
    let acting = st.config.root.join("acting").canonicalize()?;
    ensure!(dir.canonicalize()? == acting.join(dir.file_name().context("Нет имени выпуска")?));
    let live = police_pack::live_path(st)?;
    let (current, revision) = Table::load(&live)?;
    let (mut table, source, pin) = base::open(dir, &live, current, &revision, stream)?;
    let mut cast = BTreeMap::new();
    let backup = dir.join("backup");
    ensure!(
        !backup.join("revision.json").try_exists()?,
        "Выпуск уже установлен"
    );
    let choice_file = dir.join("choices.json");
    let input = bounded(&choice_file, 8 << 20)?;
    let choices: Vec<Pick> = serde_json::from_slice(&input)?;
    ensure!(!choices.is_empty() && choices.len() <= 10000);
    let mut ids = HashSet::new();
    let mut batches = BTreeMap::<String, Vec<Pick>>::new();
    for p in choices {
        ensure!(
            valid_role(&p.batch)
                && voice_live::hex(&p.id, 24)
                && voice_live::hex(&p.hash, 64)
                && ids.insert(p.id.clone())
                && (p.previous.is_empty() || voice_live::hex(&p.previous, 64)),
            "Проверь список дублей"
        );
        batches.entry(p.batch.clone()).or_default().push(p);
    }
    let mut positions = BTreeMap::new();
    let mut signatures = HashSet::new();
    for (i, r) in table.entries.iter().enumerate() {
        positions.insert(r.id.clone(), i);
        if !ids.contains(&r.id) {
            signatures.insert(signature(r)?);
        }
    }
    let mut files = vec![];
    let mut replaced = 0usize;
    for (name, picks) in batches {
        let folder = acting.join(name);
        ensure!(folder.canonicalize()? == folder);
        let jobs = batch::jobs(&folder)?;
        ensure!(data(&folder.join("locked-plan.json"))? == json!(jobs));
        let by_id: BTreeMap<_, _> = jobs.iter().map(|j| (&j.id, j)).collect();
        ensure!(by_id.len() == jobs.len(), "План содержит повторы");
        for pick in picks {
            let id = &pick.id;
            let job = by_id.get(id).context("Нет реплики в плане")?;
            let row = st.catalog.get(id)?;
            ensure!(valid_role(&job.role), "Укажи код роли");
            let stock = if job.profile.starts_with("stock:") {
                let info = stock_assignment(job, stream && role.is_none(), &pick.previous)?;
                ensure!(
                    !st.config
                        .root
                        .join(format!("lead-cast/{}-eleven.json", job.role))
                        .try_exists()?,
                    "Для {} уже есть свой голос",
                    job.role
                );
                Some(info)
            } else {
                None
            };
            let assignment = match cast.entry(job.role.clone()) {
                std::collections::btree_map::Entry::Vacant(slot) => slot.insert(match stock {
                    Some(info) => info,
                    None => role_info(st, &job.role)?,
                }),
                std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
            };
            ensure!(
                story::recorded(row, job)
                    && role.is_none_or(|r| r == job.role)
                    && assignment.profile == job.profile
                    && assignment.voice == job.voice,
                "Другой персонаж или голос {}",
                row.label
            );
            let take = folder.join("takes").join(&job.key);
            let meta = data(&take.with_extension("json"))?;
            ensure!(
                story::receipt_matches(job, &meta["job"])
                    && meta["cost"].is_u64()
                    && !take.with_extension("pending").try_exists()?
            );
            let check = data(&folder.join(format!("checks/{id}.json")))?;
            let source = digest(&bounded(&take.with_extension("mp3"), 16 << 20)?);
            ensure!(
                check["label"] == row.label
                    && check["source"] == source
                    && check["ranges"] == super::checked::ranges(&folder, id, &source)?,
                "Повтори проверку монтажа {}",
                row.label
            );
            check_fit(&pick, job, &check)?;
            let mut r = index(st, id)?;
            let existing = st.project.lock().unwrap().get(id).cloned();
            if let Some(entry) = existing {
                ensure!(
                    !entry.hidden
                        && entry.selected.is_none()
                        && entry.trash.is_empty()
                        && entry.takes.len() <= 1
                        && (entry.draft.actor.is_empty()
                            || Some(&entry.draft.actor) == assignment.actor.as_ref()),
                    "В студии есть другие правки {}",
                    row.label
                );
                // The studio mirrors the current published WAV. Allow that one
                // unedited copy, checking both files against the pinned revision.
                if let Some(t) = entry.takes.first() {
                    ensure!(
                        pick.previous.get(..32) == Some(t.id.as_str()),
                        "Другой дубль в студии {}",
                        row.label
                    );
                    for file in ["raw.wav", "ready.wav"] {
                        let path = st.folder(id)?.join(&t.id).join(file);
                        ensure!(
                            digest(&wav(&path, r.samples)?) == pick.previous,
                            "Дубль отредактирован {}",
                            row.label
                        );
                    }
                }
            }
            ensure!(
                signatures.insert(signature(&r)?),
                "Повтор пакетов {}",
                row.label
            );
            let path = folder.join(format!("listen/{id}.wav"));
            ensure!(digest(&wav(&path, r.samples)?) == pick.hash);
            let mut pcm = audio::read(&path)?;
            let original = audio::read(&st.original(id)?)?;
            let levels = audio::measure(&pcm);
            ensure!(
                pcm.len() == original.len()
                    && levels.peak <= -0.8
                    && voice_analysis::similarity::active(&pcm).is_ok_and(|ms| ms >= 240),
                "Сигнал {}",
                row.label
            );
            for span in pauses::windows(&r, &original) {
                pcm[span].fill(0);
            }
            ensure!(pcm.iter().all(|s| *s == 0), "Речь в паузе {}", row.label);
            r.story_resume(true);
            r.take = Some(pick.hash.clone());
            if let Some(&i) = positions.get(id) {
                let old = &table.entries[i];
                ensure!(
                    !old.scene_track()
                        && old.take.as_deref().unwrap_or("") == pick.previous
                        && old.samples == r.samples
                        && old.skip == r.skip
                        && signature(old)? == signature(&r)?,
                    "Подмена изменилась {}",
                    row.label
                );
                replaced += usize::from(old.take.is_some());
                table.entries[i] = r;
            } else {
                ensure!(pick.previous.is_empty(), "Подмена исчезла {}", row.label);
                table.entries.push(r);
            }
            files.push((path, pick.hash));
        }
    }
    println!(
        "Ролей {} · замена {replaced} · новые {} · всего с озвучкой {}",
        cast.len(),
        files.len() - replaced,
        table.entries.iter().filter(|r| r.take.is_some()).count()
    );
    if stream {
        // A standalone V2 snapshot has its own bounds and does not change
        // the V1 editor table or install a cache for a different revision.
        let dest = dir.join("stream");
        let mut pack = voice_live::stream::Export::new(write.then_some(dest.as_path()))?;
        let (extra, original): (Vec<_>, Vec<_>) = table
            .entries
            .into_iter()
            .partition(|route| ids.contains(&route.id));
        table.entries = original;
        pack.table(&table, &source)?;
        let sources: BTreeMap<_, _> = files.into_iter().map(|(p, h)| (h, p)).collect();
        for r in extra {
            let src = sources
                .get(r.take.as_ref().context("Нет записи")?)
                .context("Нет WAV")?;
            pack.append(&r, Some(src))?;
        }
        ensure!(base::pin(dir)? == pin, "Сменилась основа выпуска");
        ensure!(
            Table::load(&live)?.1 == revision && bounded(&choice_file, 8 << 20)? == input,
            "Выпуск изменился"
        );
        let info = pack.finish()?;
        println!(
            "Потоковый пакет · маршрутов {} · дублей {} · PCM {} байт · индекс {} байт",
            info.routes, info.takes, info.pcm_bytes, info.index_bytes
        );
        return Ok(());
    }
    table.check()?;
    let bytes = serde_json::to_vec(&table)?;
    ensure!(bytes.len() as u64 <= TABLE_BYTES);
    if !write {
        return Ok(());
    }
    let path = live.join("current.json");
    let old = bounded(&path, TABLE_BYTES)?;
    ensure!(digest(&old) == revision);
    for (src, hash) in files {
        let audio = bounded(&src, 20 << 20)?;
        ensure!(digest(&audio) == hash);
        police_pack::put(&live.join(format!("takes/{hash}.wav")), &audio)?;
    }
    let next = digest(&bytes);
    ensure!(bounded(&choice_file, 8 << 20)? == input);
    police_pack::put(&backup.join("current.json"), &old)?;
    police_pack::put(
        &backup.join("revision.json"),
        &serde_json::to_vec(&json!({"old":revision,"new":next}))?,
    )?;
    ensure!(
        digest(&bounded(&path, TABLE_BYTES)?) == revision,
        "Пакет обновлён параллельно"
    );
    atomic(&path, &bytes, true)?;
    ensure!(Table::load(&live)?.1 == next);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_is_only_for_new_standalone_story_lines() -> Result<()> {
        let mut job: batch::Trial = serde_json::from_value(json!({
            "id":"a".repeat(24),"role":"guest","text":"А?", "mode":"story",
            "profile":"stock:Alex","voice":"sample","key":format!("guest-{}-story", "a".repeat(24)),
            "tag":"","tuning":{"stability":50,"similarity":90}
        }))?;
        assert_eq!(stock_assignment(&job, true, "")?.voice, job.voice);
        assert!(stock_assignment(&job, false, "").is_err());
        assert!(stock_assignment(&job, true, &"b".repeat(64)).is_err());
        job.mode = "scripted".into();
        assert!(stock_assignment(&job, true, "").is_err());
        job.key = format!("guest-{}-scripted", job.id);
        assert_eq!(stock_assignment(&job, true, "")?.voice, job.voice);
        job.mode = "police".into();
        job.key = format!("guest-{}-police", job.id);
        assert!(stock_assignment(&job, true, "").is_err());
        job.mode = "story".into();
        job.key = format!("guest-{}-story", job.id);
        job.profile = "stock:".into();
        assert!(stock_assignment(&job, true, "").is_err());
        job.profile = "stock:Alex".into();
        job.key.push_str("-other");
        assert!(stock_assignment(&job, true, "").is_err());
        Ok(())
    }

    #[test]
    fn approval_only_covers_a_specific_transcription_disagreement() -> Result<()> {
        let mut pick = Pick {
            id: "a".repeat(24),
            hash: "b".repeat(64),
            batch: "second".into(),
            previous: String::new(),
            heard: false,
        };
        let job: batch::Trial = serde_json::from_value(json!({
            "id":pick.id,"role":"test","text":"Ну что?", "mode":"story",
            "profile":"profile:test","voice":"sample","key":"demo","tag":"",
            "tuning":{"stability":50,"similarity":95}
        }))?;
        let mut row = json!({"id":pick.id,"role":job.role,"hash":pick.hash,"text":job.text,
            "ok":true,"reason":"pass","before":"ну что","after":"ну что","speed":1.1});
        check_fit(&pick, &job, &row)?;
        row["after"] = json!("ну");
        assert!(check_fit(&pick, &job, &row).is_err());
        row["reason"] = json!("words");
        row["ok"] = json!(false);
        assert!(check_fit(&pick, &job, &row).is_err());
        pick.heard = true;
        check_fit(&pick, &job, &row)?;
        for (k, v) in [
            ("hash", json!("c".repeat(64))),
            ("id", json!("d".repeat(24))),
            ("reason", json!("pace")),
            ("reason", json!("signal")),
            ("text", json!("другая фраза")),
            ("speed", json!(1.26)),
            ("role", json!("other")),
            ("before", Value::Null),
        ] {
            let mut changed = row.clone();
            changed[k] = v;
            assert!(check_fit(&pick, &job, &changed).is_err(), "{k}");
        }
        Ok(())
    }
}
