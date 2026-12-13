//! A retake trial includes the approved pause edits, even if they were
//! never installed in the small editor table. Bind a new streaming release
//! to that exact snapshot. Its WAVs are verified again by stream::Export.
use super::{Table, bounded, data, digest, signature};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use voice_live::{TABLE_BYTES, hex};

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Pin {
    run: String,
    routes: String,
}

pub(super) fn pin(dir: &Path) -> Result<Option<Pin>> {
    let file = dir.join("stream-base.json");
    if !file.try_exists()? {
        return Ok(None);
    }
    let s: Pin = serde_json::from_slice(&bounded(&file, 1024)?)?;
    ensure!(
        hex(&s.run, 16) && hex(&s.routes, 64),
        "Проверь основу выпуска"
    );
    Ok(Some(s))
}

fn compatible(current: &Table, snapshot: &Table) -> Result<()> {
    ensure!(snapshot.version == 1);
    let mut by_id = HashMap::new();
    for r in &snapshot.entries {
        r.check()?;
        ensure!(by_id.insert(&r.id, r).is_none());
    }
    for old in &current.entries {
        let r = by_id.get(&old.id).context("В пробе нет исходной реплики")?;
        ensure!(
            r.samples == old.samples
                && r.skip == old.skip
                && r.scene == old.scene
                && (old.take.is_none() || r.take.is_some())
                && signature(r)? == signature(old)?,
            "В пробе изменился исходный маршрут {}",
            old.id
        );
    }
    Ok(())
}

pub(super) fn open(
    dir: &Path,
    live: &Path,
    current: Table,
    revision: &str,
    stream: bool,
) -> Result<(Table, PathBuf, Option<Pin>)> {
    let Some(s) = pin(dir)? else {
        return Ok((current, live.to_owned(), None));
    };
    ensure!(
        stream,
        "Проба допустима только для отдельного потокового выпуска"
    );
    let live_path = live.canonicalize()?;
    let root = live_path
        .parent()
        .and_then(Path::parent)
        .context("Нет каталога проб")?;
    let base = root.join("voice-retake-trials").join(&s.run);
    ensure!(
        base.canonicalize()? == base && base.join("takes").canonicalize()? == base.join("takes")
    );
    let proof = data(&base.join("trial.json"))?;
    let marker = data(&base.join("current.json"))?;
    ensure!(
        proof["version"] == 1
            && proof["run"] == s.run
            && proof["revision"] == revision
            && proof["routes"] == s.routes
            && marker["version"] == 2
            && marker["index"] == proof["index"]
            && marker["index"].as_str().is_some_and(|k| hex(k, 64)),
        "Проба собрана для другой редакции основной таблицы"
    );
    let bytes = bounded(&base.join("routes.json"), 2 * TABLE_BYTES)?;
    ensure!(digest(&bytes) == s.routes, "Изменились маршруты пробы");
    let snapshot: Table = serde_json::from_slice(&bytes)?;
    compatible(&current, &snapshot)?;
    Ok((snapshot, base, Some(s)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Result<Table> {
        Ok(serde_json::from_value(serde_json::json!({
            "version":1,"entries":[{
                "id":"a".repeat(24),"samples":800,"skip":100,
                "packets":[{"hash":"c".repeat(64),"frames":960}],
                "take":"b".repeat(64)
            }]
        }))?)
    }

    #[test]
    fn accepts_corrected_wav_but_not_missing_or_changed_source() -> Result<()> {
        let current = table()?;
        let mut next = table()?;
        next.entries[0].take = Some("d".repeat(64));
        compatible(&current, &next)?;
        next.entries[0].take = None;
        assert!(compatible(&current, &next).is_err());
        next.entries[0].take = Some("d".repeat(64));
        next.entries[0].packets[0].hash = "e".repeat(64);
        assert!(compatible(&current, &next).is_err());
        next.entries.clear();
        assert!(compatible(&current, &next).is_err());
        Ok(())
    }

    #[test]
    fn no_implicit_trial_and_no_paths_in_pin() -> Result<()> {
        let dir = tempfile::tempdir()?;
        assert_eq!(pin(dir.path())?, None);
        let file = dir.path().join("stream-base.json");
        let mut v = serde_json::json!({"run":"a".repeat(16),"routes":"b".repeat(64)});
        std::fs::write(&file, v.to_string())?;
        assert!(pin(dir.path())?.is_some());
        v["run"] = "../other-release".into();
        std::fs::write(file, v.to_string())?;
        assert!(pin(dir.path()).is_err());
        Ok(())
    }
}
