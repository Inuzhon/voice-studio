use super::*;

#[test]
fn reviewed_story_still_requires_audio_and_pacing() -> Result<()> {
    let mut m = json!({"tempo":1.12,"words":70.,"transcript":"мископ"});
    assert!(!story_ready(&m, None)?);
    assert!(story_ready(&m, Some("original"))?);
    m["words"] = json!(100.);
    assert!(story_ready(&m, None)?);
    assert!(!story_ready(&m, Some("skip"))?);
    m["tempo"] = json!(1.26);
    assert!(!story_ready(&m, Some("original"))?);
    m["tempo"] = json!(1.);
    m["transcript"] = json!("");
    assert!(!story_ready(&m, Some("original"))?);
    Ok(())
}

#[test]
fn choose_intelligible_calls_before_matching_pitch() -> Result<()> {
    let mut a = json!({"tempo":1.1,"words":90.,"transcript":"Центр","pitch_delta":1.});
    let mut b = a.clone();
    b["pitch_delta"] = json!(5.);
    assert!(rank(&a, true)? < rank(&b, true)?);
    a["words"] = json!(77.);
    assert!(rank(&a, true)? > rank(&b, true)?);
    assert!(eligible(&a, false)? && !eligible(&a, true)?);
    Ok(())
}
use voice_core::archive::Tools;
use voice_project::catalog::Config;

#[test]
fn police_pack_is_additive_and_rollback_respects_later_edits() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let tsv = root.join("voices.tsv");
    fs::write(
        &tsv,
        concat!(
            "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k\n",
            "single\tTEST_01\t00000001\tBIL_CONFR_MENDEZ_SCANNER1_1\t\tВсем постам\tAll units\taudio.rpf\tbank\ta.awc\t0x0000000000000001/0x0000000000000002\t1\tOpus-mono\t960\n"
        ),
    )?;
    let st = Studio::for_cli(Config {
        root: root.into(),
        index: tsv,
        tools: Tools {
            cli: root.join("unused"),
            game: root.join("unused"),
            inspector: root.join("unused"),
        },
    })?;
    let id = &st.catalog.rows[0].id;
    let access = crate::team::Access::new(root, false, 0)?;
    let author = crate::team::Author {
        id: "owner".into(),
        role: "owner".into(),
        name: "Тест".into(),
    };
    let list = |kind: &str| {
        crate::api(
            &st,
            &json!({"op":"list","police":kind,"undubbed":true}),
            None,
            &access,
            &author,
        )
    };
    assert_eq!(list("radio")?["count"], 1);
    assert_eq!(list("all")?["count"], 1);
    assert_eq!(list("review")?["count"], 0);
    assert!(list("bad").is_err());
    let route = |id: &str| json!({"id":id,"samples":960,"skip":0,"packets":[{"hash":"a".repeat(64),"frames":960}]});
    let prior = json!({"version":1,"entries":[route(&"f".repeat(24))]});
    let current = root.join("live/current.json");
    atomic(&current, &serde_json::to_vec(&prior)?, false)?;
    let mut entry = route(id);
    atomic(
        &voice_live::index_path(st.as_ref(), id)?,
        &serde_json::to_vec(&entry)?,
        false,
    )?;
    let sample = root.join("sample.wav");
    audio::write(&sample, &[55; 960])?;
    let bytes = wav(&sample, 960)?;
    let hash = blake3::hash(&bytes).to_string();
    let path = root.join(format!("pack/takes/{hash}.wav"));
    atomic(&path, &bytes, false)?;
    entry["take"] = json!(hash);
    atomic(
        &root.join("pack/current.json"),
        &serde_json::to_vec(&json!({"version":1,"entries":[entry]}))?,
        false,
    )?;
    publish(&st, root, "preview", Scope::Police)?;
    assert_eq!(data(&current)?, prior);
    publish(&st, root, "publish", Scope::Police)?;
    let active_bytes = fs::read(&current)?;
    let active = data(&current)?;
    assert_eq!(active["entries"].as_array().unwrap().len(), 2);
    publish(&st, root, "verify", Scope::Police)?;
    publish(&st, root, "publish", Scope::Police)?;
    st.library.lock().unwrap().lines.insert(id.clone(), hash);
    assert_eq!(list("radio")?["count"], 0);
    atomic(&current, &serde_json::to_vec_pretty(&active)?, true)?;
    assert!(rollback(&st, root).is_err());
    atomic(&current, &active_bytes, true)?;
    rollback(&st, root)?;
    assert_eq!(data(&current)?, prior);
    Ok(())
}
