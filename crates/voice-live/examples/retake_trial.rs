//! Layer approved retakes and missing replies over a finished pause trial.
//! The VODKA v2 index remains the playback source even past the v1 PCM ceiling.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
use voice_core::paths::Paths;
use voice_live::{Route, TABLE_BYTES, Table, atomic, bounded, hex, stream::Export, wav};
mod trial_support;
use trial_support::{digest, global, local};
#[cfg(test)]
#[path = "retake_trial/tests.rs"]
mod tests;

#[derive(Deserialize)]
struct Results {
    version: u8,
    base: String,
    run: String,
    rows: Vec<Retake>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Retake {
    id: String,
    kind: String,
    status: String,
    previous: Option<String>,
    hash: Option<String>,
    speed: Option<f64>,
    after_loss_ms: Option<f64>,
}

enum Mode<'a> {
    Check,
    Write(&'a str),
    Select(&'a str),
}

fn main() -> Result<()> {
    let paths = Paths::load()?;
    ensure!(
        paths.inspector.ends_with("vodka.exe"),
        "Для выпуска выбери VODKA"
    );
    voice_live::configure_engine(&paths.inspector)?;
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (batch, mode) = match args.as_slice() {
        [batch, arg] if arg == "--dry-run" => (batch, Mode::Check),
        [batch, arg, run] if arg == "--write" => (batch, Mode::Write(run)),
        [batch, arg, run] if arg == "--select" => (batch, Mode::Select(run)),
        _ => bail!("retake_trial BATCH --dry-run | --write RUN | --select RUN"),
    };
    build(&paths.bench.canonicalize()?, batch, mode)
}

fn route_for(studio: &Path, work: &Path, id: &str) -> Result<Route> {
    let index = studio.join(format!("opuscatalog/{id}.json"));
    let backup = work.join(format!("routes/{id}.json"));
    let file = if index.try_exists()? { index } else { backup };
    let row: Route = serde_json::from_slice(&bounded(&local(file)?, 2 << 20)?)?;
    row.check()?;
    ensure!(
        row.id == id && row.take.is_none() && !row.scene_track(),
        "Проверь индекс {id}"
    );
    Ok(row)
}

fn signature(route: &Route) -> Result<blake3::Hash> {
    Ok(blake3::hash(&serde_json::to_vec(&route.packets)?))
}

struct Plan {
    book: Table,
    files: BTreeMap<String, PathBuf>,
    changes: Vec<Value>,
    added: usize,
}

impl Plan {
    // A concurrent publication may have introduced unrelated voices since
    // the first trial. Keep all of them. A removal or a changed route needs
    // explicit reconciliation by the editor, never a silent rollback.
    fn merge(&mut self, live: &Path, snapshot: Table, current: Table) -> Result<usize> {
        let mut original: BTreeMap<_, _> = snapshot
            .entries
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        let count = self.book.entries.len();
        ensure!(
            count == original.len()
                && self
                    .book
                    .entries
                    .iter()
                    .all(|r| original.contains_key(&r.id)),
            "В первой пробе изменился набор маршрутов"
        );
        for route in current.entries {
            if let Some(old) = original.remove(&route.id) {
                ensure!(
                    serde_json::to_vec(&old)? == serde_json::to_vec(&route)?,
                    "В действующем пакете изменился маршрут {}",
                    route.id
                );
            } else {
                if let Some(key) = &route.take {
                    self.files.insert(
                        route.id.clone(),
                        local(live.join(format!("takes/{key}.wav")))?,
                    );
                }
                self.book.entries.push(route);
            }
        }
        ensure!(original.is_empty(), "В действующем пакете удалены маршруты");
        Ok(self.book.entries.len() - count)
    }

    fn approve(
        &mut self,
        studio: &Path,
        work: &Path,
        mut row: Retake,
        earlier: &Value,
        seen: &mut HashSet<blake3::Hash>,
    ) -> Result<()> {
        let id = &row.id;
        let hash = row
            .hash
            .take()
            .context("У готового дубля нет контрольной суммы")?;
        ensure!(
            hex(&hash, 64)
                && row.after_loss_ms == Some(0.)
                && row.speed.is_some_and(|s| s > 0. && s <= 1.250001),
            "Проверь результат и скорость {id}"
        );
        let previous = earlier["rows"].as_array().context("Нет анализа пауз")?;
        let route = if let Some(old) = &row.previous {
            let reference = previous
                .iter()
                .find(|r| r["id"] == *id)
                .context("Нет исходной проверки реплики")?;
            ensure!(
                matches!(reference["status"].as_str(), Some("blocked" | "review"))
                    && reference["previous"] == *old
                    && hash != *old,
                "Нельзя перезаписать готовую реплику {id}"
            );
            let route = self
                .book
                .entries
                .iter_mut()
                .find(|r| r.id == *id)
                .context("Нет исходного дубля")?;
            ensure!(route.take.as_ref() == Some(old), "Дубль {id} изменился");
            if reference["kind"] == "story" && !route.scene_track() {
                route.story_resume(true);
            }
            route
        } else {
            ensure!(
                previous.iter().any(|r| r["neighbours"]
                    .as_array()
                    .is_some_and(|n| n.iter().any(|v| v["id"] == *id && v["dubbed"] == false))),
                "Нет подтверждённой соседней реплики {id}"
            );
            let index = self.book.entries.iter().position(|r| r.id == *id);
            let route = if let Some(at) = index {
                let tracked = &mut self.book.entries[at];
                ensure!(
                    tracked.take.is_none() && !tracked.scene_track(),
                    "У соседа {id} уже есть дубль"
                );
                tracked
            } else {
                let fresh =
                    route_for(studio, work, id).with_context(|| format!("Проверь маршрут {id}"))?;
                ensure!(
                    seen.insert(signature(&fresh)?),
                    "Маршрут {id} повторяет другую реплику"
                );
                self.book.entries.push(fresh);
                self.book.entries.last_mut().unwrap()
            };
            self.added += 1;
            if row.kind == "story" {
                route.story_resume(true);
            }
            route
        };
        let file = local(work.join(format!("listen/{id}.wav")))?;
        let bytes = wav(&file, route.samples)?;
        ensure!(
            blake3::hash(&bytes).to_string() == hash,
            "Изменился монтаж {id}"
        );
        self.changes
            .push(json!({"id":id,"kind":row.kind,"previous":row.previous,"hash":hash}));
        self.files.insert(id.clone(), file);
        route.take = Some(hash);
        route.check()
    }

    fn export(
        &self,
        base: &Path,
        dest: Option<&Path>,
        verify: bool,
    ) -> Result<voice_live::stream::Report> {
        let mut writer = Export::new(dest)?;
        for r in &self.book.entries {
            let path = match &r.take {
                Some(key) => Some(match self.files.get(&r.id).filter(|_| !verify) {
                    Some(new) => new.clone(),
                    None => local(base.join(format!("takes/{key}.wav")))?,
                }),
                None => None,
            };
            writer.append(r, path.as_deref())?;
        }
        writer.finish()
    }
}

// Match the studio's story_cast::valid_role used for a selection key.
fn valid_batch(batch: &str) -> bool {
    (1..=48).contains(&batch.len())
        && batch
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

fn build(bench: &Path, batch: &str, mode: Mode<'_>) -> Result<()> {
    ensure!(valid_batch(batch), "Недопустимое имя подборки");
    let studio = local(bench.join("voice-studio"))?;
    let work = local(studio.join("acting").join(batch))?;
    let results = local(work.join("results.json"))?;
    let data = bounded(&results, TABLE_BYTES)?;
    let result_hash = blake3::hash(&data).to_string();
    let input: Results = serde_json::from_slice(&data)?;
    let run = &input.run;
    ensure!(
        input.version == 1 && hex(run, 16) && hex(&input.base, 16) && input.base != *run,
        "Проверь номера выпусков"
    );
    if let Mode::Write(value) | Mode::Select(value) = mode {
        ensure!(run == value, "Изменился номер выпуска")
    }
    let parent = bench.join("voice-retake-trials");
    let dest = parent.join(run);
    let base = local(bench.join("voice-pause-trials").join(&input.base))?;
    let receipt: Value =
        serde_json::from_slice(&bounded(&local(base.join("trial.json"))?, 8 << 20)?)?;
    let (book, edition) = Table::load(&base)?;
    let live = local(studio.join("live"))?;
    // Frozen selections must never silently fall back to a live report.
    // Unfrozen selections are valid only at the exact original revision.
    let source = work.join("source");
    let frozen = source.try_exists()?;
    let (origin, snapshot) = if frozen {
        (local(source.clone())?, local(source.join("report.json"))?)
    } else {
        (live.clone(), local(studio.join("pause-sync/report.json"))?)
    };
    let baseline_file = local(origin.join("current.json"))?;
    let (baseline, baseline_hash) = Table::load(&origin)?;
    let (latest, live_hash) = Table::load(&live)?;
    let original = bounded(&snapshot, TABLE_BYTES)?;
    let report: Value = serde_json::from_slice(&original)?;
    ensure!(
        receipt["version"] == 1
            && receipt["run"] == input.base
            && receipt["edition"] == edition
            && report["run"] == input.base
            && (frozen || baseline_hash == live_hash)
            && receipt["revision"] == report["revision"]
            && receipt["revision"] == baseline_hash
            && receipt["report"] == blake3::hash(&original).to_string(),
        "Исходная проверка пауз не соответствует первой пробе"
    );
    let session = work.join("session.json");
    if session.try_exists()? {
        let binding: Value = serde_json::from_slice(&bounded(&local(session)?, 64 << 10)?)?;
        ensure!(
            binding["base"] == input.base
                && binding["run"] == *run
                && binding["revision"] == baseline_hash,
            "Результаты не соответствуют сессии подборки"
        );
    }
    let fresh = || -> Result<()> {
        ensure!(
            digest(&live.join("current.json"))? == live_hash,
            "В студии есть более свежая публикация. Сверь изменения."
        );
        ensure!(
            digest(&base.join("current.json"))? == edition
                && digest(&results)? == result_hash
                && source.try_exists()? == frozen
                && (!frozen || digest(&baseline_file)? == baseline_hash)
                && digest(&snapshot)? == receipt["report"],
            "Исходные данные изменились"
        );
        Ok(())
    };
    fresh()?;
    let mut plan = Plan {
        book,
        files: BTreeMap::new(),
        changes: Vec::new(),
        added: 0,
    };
    let inherited = plan.merge(&live, baseline, latest)?;
    println!("Новых маршрутов из студии {inherited}, ревизия {live_hash}");
    let mut seen = plan
        .book
        .entries
        .iter()
        .map(signature)
        .collect::<Result<HashSet<_>>>()?;
    let mut ids = HashSet::new();
    for row in input.rows {
        ensure!(
            hex(&row.id, 24) && ids.insert(row.id.clone()),
            "Повтор или ошибка ID"
        );
        if row.status == "ready" {
            plan.approve(&studio, &work, row, &report, &mut seen)?;
        }
    }
    ensure!(!plan.changes.is_empty(), "Нет принятых дублей");
    let routes = serde_json::to_vec(&plan.book)?;
    ensure!(routes.len() as u64 <= TABLE_BYTES * 2);
    let global_index = global(&live)?;
    let stamp = json!({
        "version":1,"base":input.base,"baseEdition":edition,"run":run,
        "revision":live_hash,"baseline":baseline_hash,"inherited":inherited,"report":result_hash,"edits":plan.changes,
        "routes":blake3::hash(&routes).to_string(),"global":blake3::hash(&global_index).to_string()
    });
    let stats = match mode {
        Mode::Check => {
            let stats = plan.export(&base, None, false)?;
            fresh()?;
            stats
        }
        Mode::Write(_) => {
            fs::create_dir_all(&parent)?;
            local(parent.clone())?;
            ensure!(!dest.try_exists()?, "Этот выпуск уже существует");
            let stage = tempfile::Builder::new()
                .prefix(".retakes-")
                .tempdir_in(&parent)?;
            let pack = stage.path().join("pack");
            let stats = plan.export(&base, Some(&pack), false)?;
            let mut proof = stamp;
            proof["index"] = json!(stats.index);
            atomic(&pack.join("global-v1.bin"), &global_index, false)?;
            atomic(&pack.join("routes.json"), &routes, false)?;
            atomic(
                &pack.join("trial.json"),
                &serde_json::to_vec_pretty(&proof)?,
                false,
            )?;
            fresh()?;
            fs::rename(&pack, &dest)?;
            stats
        }
        Mode::Select(_) => {
            local(dest.clone())?;
            let marker: Value =
                serde_json::from_slice(&bounded(&local(dest.join("current.json"))?, 1024)?)?;
            let key = marker["index"].as_str().context("Нет индекса VODKA")?;
            ensure!(
                hex(key, 64)
                    && marker["version"] == 2
                    && digest(&dest.join(format!("indices/{key}.bin")))? == key
            );
            let proof: Value =
                serde_json::from_slice(&bounded(&local(dest.join("trial.json"))?, 8 << 20)?)?;
            let mut expected = stamp;
            expected["index"] = json!(key);
            ensure!(
                proof == expected
                    && digest(&dest.join("routes.json"))? == proof["routes"]
                    && digest(&dest.join("global-v1.bin"))? == proof["global"],
                "Пакет изменился после сборки"
            );
            let stats = plan.export(&dest, None, true)?;
            fresh()?;
            atomic(&parent.join("selected.txt"), run.as_bytes(), true)?;
            stats
        }
    };
    println!(
        "run={run} routes={} takes={} replaced={} added={} pcm_bytes={}",
        stats.routes,
        stats.takes,
        plan.changes.len() - plan.added,
        plan.added,
        stats.pcm_bytes
    );
    Ok(())
}
