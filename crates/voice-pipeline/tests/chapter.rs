use anyhow::Result;
use serde_json::json;
use voice_pipeline::{ChapterPlan, ChapterRequest};
use voice_project::catalog::{Catalog, Project};

fn request() -> ChapterRequest {
    serde_json::from_value(json!({
        "chapter":1,"inferred":false,"limit":20,"emotion":true,"actor":"","reference":"original",
        "casting":{"engines":["ZONOS3-Mini","VoxCPM2"],"rounds":3,"voice_min":35,"target":80},
        "settings":{}
    }))
    .unwrap()
}

fn fixture() -> Result<Catalog> {
    let temp = tempfile::tempdir()?;
    let index = temp.path().join("voices.tsv");
    let mut data="status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k\n".to_string();
    for (wave, actor) in [
        ("INT_CHASEAU_B", "B"),
        ("INT_PROLOAU_A", "A"),
        ("COM_KBOS_CCAU_C", "A"),
        ("UNKNOWN", "B"),
    ] {
        data.push_str(&format!("single\t{wave}\t1\tTEST\t{actor}\tТекст\tText\tx.rpf\tbank\tx.awc\t1\t1\tOpus-mono\t48000\n"));
    }
    std::fs::write(&index, data)?;
    Catalog::load(&index)
}

#[test]
fn plan_follows_story_and_skips_changed_lines() -> Result<()> {
    let catalog = fixture()?;
    let mut project = Project::new();
    let plan = ChapterPlan::build(request(), &catalog, &project, |_| false)?;
    assert_eq!(plan.preview()["variants"], 12);
    let line = &plan.lines[0];
    assert_eq!(line.actor, "A");
    assert_eq!(
        plan.cast(line, Some(("happy", 0.9))).draft.zonos_style,
        "happy"
    );
    assert_eq!(plan.cast(line, Some(("happy", 0.4))).draft.zonos_style, "");
    let draft = &mut project.entry(line.id.clone()).or_default().draft;
    draft.text = "Правка".into();
    draft.zonos_style = "спокойно".into();
    assert!(!plan.current(line, &project));
    let changed = ChapterPlan::build(request(), &catalog, &project, |_| false)?;
    assert_ne!(plan.digest, changed.digest);
    assert_eq!(
        changed
            .cast(&changed.lines[0], Some(("angry", 0.9)))
            .draft
            .zonos_style,
        "спокойно"
    );
    let mut req = request();
    req.inferred = true;
    req.actor = "A".into();
    let other = ChapterPlan::build(req, &catalog, &project, |id| id == line.id)?;
    assert_eq!(other.lines.len(), 1);
    assert_eq!(other.lines[0].wave, "COM_KBOS_CCAU_C");
    Ok(())
}

#[test]
fn imported_takes_can_be_replaced_on_request() -> Result<()> {
    let catalog = fixture()?;
    let plan = ChapterPlan::build(request(), &catalog, &Project::new(), |_| false)?;
    let id = plan.lines[0].id.clone();
    let take: voice_project::catalog::Take = serde_json::from_value(json!({
        "id": "a".repeat(32),
        "source": "Импорт · чужой пак",
        "draft": {},
        "metrics": {"samples": 48000, "peak": -1.0, "rms": -20.0, "lead_ms": 0, "tail_ms": 0},
        "created": 1,
        "raw_ms": 1000,
        "ratio": 1.0,
        "gain": 0.0,
        "offset": 0,
        "reference": "",
        "imported": {
            "pack": "чужой пак",
            "archive": "audio.rpf",
            "selector": "0x0000000000000001/0x0000000000000002",
            "stream": "00000001",
            "at": 1
        }
    }))?;
    let mut project = Project::new();
    let entry = project.entry(id.clone()).or_default();
    entry.draft.text = "Текст".into();
    entry.takes.push(take);
    entry.selected = Some("a".repeat(32));
    assert!(
        ChapterPlan::build(request(), &catalog, &project, |_| false)?
            .lines
            .iter()
            .all(|line| line.id != id)
    );
    let mut req = request();
    req.replace_imported = true;
    let replaced = ChapterPlan::build(req, &catalog, &project, |_| false)?;
    assert_eq!(
        replaced.lines.iter().filter(|line| line.id == id).count(),
        1
    );
    let line = replaced.lines.iter().find(|line| line.id == id).unwrap();
    assert!(replaced.current(line, &project));
    project.get_mut(&id).unwrap().hidden = true;
    assert!(!replaced.current(line, &project));
    project.get_mut(&id).unwrap().hidden = false;
    let mut second = project[&id].takes[0].clone();
    second.id = "b".repeat(32);
    let entry = project.get_mut(&id).unwrap();
    entry.takes.push(second.clone());
    entry.selected = Some(second.id.clone());
    let mut req = request();
    req.replace_imported = true;
    let updated = ChapterPlan::build(req, &catalog, &project, |_| false)?;
    assert_ne!(updated.digest, replaced.digest);
    assert!(!replaced.current(line, &project));
    let entry = project.get_mut(&id).unwrap();
    entry.selected = Some("a".repeat(32));
    let mut trial = second;
    trial.id = "c".repeat(32);
    trial.imported = None;
    trial.series = Some("series".into());
    entry.takes.push(trial.clone());
    trial.id = "d".repeat(32);
    entry.takes.push(trial.clone());
    let mut result = voice_pipeline::Outcome {
        winner: trial.id.clone(),
        review: true,
        summary: String::new(),
        completed: 2,
    };
    assert!(!replaced.select_winner(line, entry, "series", &result));
    assert_eq!(entry.selected, Some("a".repeat(32)));
    result.review = false;
    assert!(!replaced.select_winner(line, entry, "another", &result));
    entry.selected = Some("b".repeat(32));
    assert!(!replaced.select_winner(line, entry, "series", &result));
    entry.selected = Some("a".repeat(32));
    assert!(replaced.select_winner(line, entry, "series", &result));
    assert_eq!(entry.selected, Some(trial.id));
    assert!(!replaced.current(line, &project));
    Ok(())
}
#[test]
fn no_cloud_retries_or_unscoped_voice() -> Result<()> {
    let catalog = fixture()?;
    for name in ["OpenRouter", "ElevenLabs", "Fish Audio", "Yandex SpeechKit"] {
        let mut req = request();
        req.casting.engines.push(name.into());
        assert!(ChapterPlan::build(req, &catalog, &Project::new(), |_| false).is_err());
    }
    let mut req = request();
    req.reference = "profile:alice".into();
    assert!(ChapterPlan::build(req, &catalog, &Project::new(), |_| false).is_err());
    let mut req = request();
    req.limit = 1;
    let plan = ChapterPlan::build(req, &catalog, &Project::new(), |_| false)?;
    assert_eq!(plan.preview()["variants"], 6);
    Ok(())
}
