//! Build an independent VODKA edition from the approved rows of a pause report.
//! Run with --dry-run, then --write <run>. Select only after testing the edition.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};
use voice_core::paths::Paths;
use voice_live::{TABLE_BYTES, Table, atomic, bounded, hex, stream::Export, wav};

#[cfg(test)]
#[path = "pause_trial/tests.rs"]
mod tests;

#[derive(Deserialize)]
struct Report {
    version: u8,
    run: String,
    revision: String,
    rows: Vec<Row>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    id: String,
    kind: String,
    status: String,
    previous: String,
    hash: Option<String>,
    speed: Option<f64>,
    after_loss_ms: Option<f64>,
}

fn local(path: PathBuf) -> Result<PathBuf> {
    ensure!(
        path.canonicalize()? == path,
        "Подмена пути {}",
        path.display()
    );
    Ok(path)
}

fn global(live: &Path) -> Result<Vec<u8>> {
    let b = bounded(&local(live.join("global-v1.bin"))?, 48 + 32 * 2_000_000)?;
    ensure!(
        b.len() >= 48 && &b[..8] == b"VSGLOB01",
        "Нет глобального индекса"
    );
    let count = u32::from_le_bytes(b[12..16].try_into()?) as usize;
    ensure!(
        b.len() == 48 + count * 32 && blake3::hash(&b[48..]).as_bytes() == &b[16..48],
        "Повреждён глобальный индекс"
    );
    Ok(b)
}

fn digest(file: &Path) -> Result<String> {
    Ok(blake3::Hasher::new()
        .update_reader(fs::File::open(local(file.to_owned())?)?)?
        .finalize()
        .to_string())
}

fn main() -> Result<()> {
    let paths = Paths::load()?;
    ensure!(
        paths.inspector.ends_with("vodka.exe"),
        "Для выпуска выбери VODKA"
    );
    voice_live::configure_engine(&paths.inspector)?;
    let bench = paths.bench.canonicalize()?;
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [arg] if arg == "--dry-run" => build(&bench, None),
        [arg, run] if arg == "--write" && hex(run, 16) => build(&bench, Some(run)),
        [arg, run] if arg == "--select" && hex(run, 16) => select(&bench, run),
        _ => bail!("pause_trial --dry-run | --write RUN | --select RUN"),
    }
}

fn build(bench: &Path, write: Option<&str>) -> Result<()> {
    let studio = local(bench.join("voice-studio"))?;
    let live = local(studio.join("live"))?;
    let sync = local(studio.join("pause-sync"))?;
    let path = local(sync.join("report.json"))?;
    let data = bounded(&path, TABLE_BYTES)?;
    let report: Report = serde_json::from_slice(&data)?;
    let run = &report.run;
    ensure!(
        report.version == 1 && hex(run, 16) && write.is_none_or(|id| id == run),
        "Проверь версию и номер отчёта"
    );
    let audio = local(sync.join(run))?;
    let (mut table, revision) = Table::load(&live)?;
    ensure!(
        hex(&revision, 64) && revision == report.revision,
        "Изменился исходный пакет. Повтори проверку пауз"
    );
    let mut rows = HashMap::new();
    for row in &report.rows {
        ensure!(
            hex(&row.id, 24) && rows.insert(row.id.as_str(), row).is_none(),
            "Проверь ID в отчёте"
        );
    }
    let mut edits = Vec::new();
    let mut files = Vec::new();
    let mut story = 0;
    let mut resumed = 0;
    for route in &mut table.entries {
        let id = &route.id;
        if let Some(row) = rows.remove(id.as_str()).filter(|r| r.status == "ready") {
            let key = row
                .hash
                .as_deref()
                .context("У готового дубля нет контрольной суммы")?;
            ensure!(
                hex(key, 64)
                    && route.take.as_deref() == Some(row.previous.as_str())
                    && row.previous != key
                    && row.after_loss_ms == Some(0.)
                    && row.speed.is_some_and(|s| s > 0. && s <= 1.250001),
                "Проверь исходный дубль, результат и скорость {id}"
            );
            let file = local(audio.join(id).join("after.wav"))?;
            let bytes = wav(&file, route.samples)?;
            ensure!(
                blake3::hash(&bytes).to_string() == key,
                "Изменился монтаж {id}"
            );
            files.push(Some(file));
            edits.push(json!({"id":id, "previous":row.previous, "hash":key}));
            if row.kind == "story" {
                ensure!(
                    !route.scene_track(),
                    "Поканальная дорожка помечена как сюжетная"
                );
                story += 1;
                resumed += usize::from(!route.standalone);
                route.story_resume(true);
            }
            route.take = Some(key.to_owned());
        } else {
            let path = route
                .take
                .as_ref()
                .map(|key| local(live.join(format!("takes/{key}.wav"))));
            files.push(path.transpose()?);
        }
    }
    ensure!(rows.is_empty(), "В отчёте есть неизвестные реплики");
    ensure!(!edits.is_empty(), "В отчёте нет проверенных дублей");
    table.check()?;
    let manifest = serde_json::to_vec(&table)?;
    ensure!(manifest.len() as u64 <= TABLE_BYTES);
    let index = global(&live)?;
    let parent = bench.join("voice-pause-trials");
    let dest = parent.join(run);
    let stage = if write.is_some() {
        if !parent.try_exists()? {
            fs::create_dir(&parent)?;
        }
        local(parent.clone())?;
        ensure!(!dest.try_exists()?, "Эта пробная версия уже собрана");
        Some(
            tempfile::Builder::new()
                .prefix(".trial-")
                .tempdir_in(&parent)?,
        )
    } else {
        None
    };
    let pack = stage.as_ref().map(|s| s.path().join("pack"));
    let mut export = Export::new(pack.as_deref())?;
    for (route, file) in table.entries.iter().zip(files) {
        // append copies even the unchanged WAVs. The trial shares no mutable
        // data, hard links, journal or hot-reload marker with the live editor.
        export.append(route, file.as_deref())?;
    }
    let stats = export.finish()?;
    let report_hash = blake3::hash(&data).to_string();
    ensure!(
        digest(&path)? == report_hash && digest(&live.join("current.json"))? == revision,
        "Данные изменились во время сборки"
    );
    println!(
        "run={run} routes={} takes={} replaced={} story={story} resume_added={resumed} unchanged={} pcm_bytes={}",
        stats.routes,
        stats.takes,
        edits.len(),
        stats.takes as usize - edits.len(),
        stats.pcm_bytes
    );
    if let Some(pack) = pack {
        let key = stats.index.context("Нет индекса VODKA")?;
        let source = blake3::hash(&manifest).to_string();
        let marker = json!({"version":2, "index":key, "source":source});
        let receipt = json!({
            "version":1, "run":run, "report":report_hash, "revision":revision,
            "edition":source, "index":key, "edits":edits
        });
        // Keep v1 for offline comparisons and v2 for first play, like the
        // Studio --cache export. This is still an unpublished temp directory.
        atomic(&pack.join("current.json"), &manifest, true)?;
        atomic(
            &pack.join("stream.json"),
            &serde_json::to_vec(&marker)?,
            false,
        )?;
        atomic(&pack.join("global-v1.bin"), &index, false)?;
        atomic(
            &pack.join("trial.json"),
            &serde_json::to_vec_pretty(&receipt)?,
            false,
        )?;
        fs::rename(&pack, &dest)?;
        println!("Проверь VODKA с пакетом {}", dest.display());
    }
    Ok(())
}

fn select(bench: &Path, run: &str) -> Result<()> {
    ensure!(hex(run, 16));
    let parent = local(bench.join("voice-pause-trials"))?;
    let pack = local(parent.join(run))?;
    let studio = local(bench.join("voice-studio"))?;
    let receipt: serde_json::Value =
        serde_json::from_slice(&bounded(&local(pack.join("trial.json"))?, 8 << 20)?)?;
    let (table, edition) = Table::load(&pack)?;
    let key = receipt["index"].as_str().context("Нет номера индекса")?;
    ensure!(
        hex(key, 64)
            && receipt["version"] == 1
            && receipt["run"] == run
            && receipt["edition"] == edition
            && receipt["revision"] == digest(&studio.join("live/current.json"))?
            && receipt["report"] == digest(&studio.join("pause-sync/report.json"))?,
        "Пробный пакет устарел или изменён"
    );
    let stream: serde_json::Value =
        serde_json::from_slice(&bounded(&local(pack.join("stream.json"))?, 1024)?)?;
    ensure!(
        stream == json!({"version":2,"index":key,"source":edition})
            && digest(&pack.join(format!("indices/{key}.bin")))? == key,
        "Индекс не соответствует пробному пакету"
    );
    global(&pack)?;
    let mut check = Export::new(None)?;
    check.table(&table, &pack)?;
    check.finish()?;
    atomic(&parent.join("selected.txt"), run.as_bytes(), true)?;
    println!("Для пробного запуска выбран {run}");
    Ok(())
}
