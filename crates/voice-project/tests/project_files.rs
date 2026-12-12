//! Exercise the public project API with the on-disk schema written before extraction.
use anyhow::Result;
use serde_json::json;
use std::fs;
use voice_project::catalog::{load_project, save};

/// The user's project is not saved or normalized. Only count and score in memory.
#[test]
#[ignore = "Set VOICE_STUDIO_DATA to an existing studio project"]
fn read_existing_project() -> Result<()> {
    let root = std::env::var("VOICE_STUDIO_DATA")?;
    let project = load_project(std::path::Path::new(&root))?;
    anyhow::ensure!(!project.is_empty(), "Нет записей проекта");
    let mut takes = 0;
    for entry in project.values() {
        for take in &entry.takes {
            let score = voice_project::ranking::rank(take);
            anyhow::ensure!((0.0..=100.0).contains(&score), "Оценка вне диапазона");
            takes += 1;
        }
    }
    eprintln!(
        "Записей проекта: {}, оценено дублей: {takes}",
        project.len()
    );
    Ok(())
}

#[test]
fn legacy_takes_survive_a_sharded_edit() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let old = json!({
        "id":"a", "source":"import", "draft":{"text":"Первый"},
        "metrics":{"samples":48000,"peak":-3.0,"rms":-12.0,"lead_ms":20,"tail_ms":40},
        "created":42, "raw_ms":1000, "ratio":1.0, "gain":0.0, "offset":0
    });
    let mut take = old.clone();
    take["id"] = json!("b");
    take["transcript"] = json!({"model":"fixture","exact":true,"text":"Тест","words":[]});
    take["similarity"] = json!({"cosine":0.75,"active_ms":900,"version":"test"});
    take["profile"] = json!({"id":"profile","name":"Голос","percent":75.0,"samples":4});
    take["montage"] = json!({"recipe":{"base":"a","steps":[]},"reports":[],"digest":"test"});
    let history = json!([{
        "id":"review","time":50,"kind":"edit","note":"","target":"b",
        "author":{"id":"guest","name":"Тест","role":"editor"},
        "draft":{"text":"Второй"}
    }]);
    let legacy = json!({"ab01":{
        "draft":{"text":"Второй"},"takes":[take],"trash":[old],
        "history":history,"selected":"b"
    }});
    fs::write(root.join("project.json"), serde_json::to_vec(&legacy)?)?;
    let mut project = load_project(root)?;
    project.get_mut("ab01").unwrap().draft.text = "После правки".into();
    save(root, &project, "ab01")?;
    let loaded = load_project(root)?;
    let entry = &loaded["ab01"];
    assert_eq!(entry.draft.text, "После правки");
    assert_eq!(entry.selected.as_deref(), Some("b"));
    assert_eq!(entry.history[0].author.name, "Тест");
    assert!(entry.trash[0].montage.is_none());
    let take = &entry.takes[0];
    assert_eq!(take.transcript.as_ref().unwrap().text, "Тест");
    assert_eq!(take.similarity.as_ref().unwrap().percent(), 75.);
    assert_eq!(take.profile.as_ref().unwrap().samples, 4);
    assert_eq!(take.montage.as_ref().unwrap().recipe.base, "a");
    assert_eq!(
        serde_json::to_value(project)?,
        serde_json::to_value(loaded)?
    );
    Ok(())
}

#[test]
fn reject_rows_from_a_different_shard() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("project");
    fs::create_dir(&dir)?;
    fs::write(
        dir.join("aa.json"),
        r#"{"bb00":{"draft":{},"takes":[],"selected":null}}"#,
    )?;
    assert!(load_project(temp.path()).is_err());
    Ok(())
}
