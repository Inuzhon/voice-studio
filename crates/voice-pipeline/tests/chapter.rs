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
