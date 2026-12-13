use super::*;

#[test]
fn resumable_line_round_trips_as_editable_speech() -> Result<()> {
    let mut r: Route = serde_json::from_value(route(&"1".repeat(24)))?;
    r.take = Some("d".repeat(64));
    r.story_resume(true);
    let meta = json!(r);
    assert_eq!(meta["scene"], true);
    let mut loaded: Route = serde_json::from_value(meta)?;
    loaded.check()?;
    assert!(!loaded.scene_track());
    loaded.take = None;
    assert!(loaded.check().is_err());
    loaded.story_resume(false);
    loaded.check()?;
    assert!(json!(loaded).get("scene").is_none());
    loaded.scene = true;
    assert!(loaded.scene_track());
    Ok(())
}

fn write_wav(path: &Path, rate: u32, n: usize) -> Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    let mut f = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for i in 0..n {
        f.write_sample((i as i16) - 400)?;
    }
    f.finalize()?;
    Ok(())
}

fn route(id: &str) -> Value {
    json!({"id":id,"samples":960,"skip":312,"packets":[
            {"hash":"a".repeat(64),"frames":960},{"hash":"b".repeat(64),"frames":960}]})
}

#[test]
fn packet_and_wav_bounds() -> Result<()> {
    let valid = route(&"0".repeat(24));
    serde_json::from_value::<Route>(valid.clone())?.check()?;
    for (pointer, value) in [
        ("/samples", json!(0)),
        ("/skip", json!(5761)),
        ("/samples", json!(1609)),
        ("/id", json!("../out")),
        ("/packets/0/hash", json!("Z".repeat(64))),
        ("/packets/0/frames", json!(121)),
        ("/packets/0/frames", json!(5880)),
        ("/packets", json!([])),
    ] {
        let mut bad = valid.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(
            serde_json::from_value::<Route>(bad)?.check().is_err(),
            "{pointer}"
        );
    }
    let duplicates: Table = serde_json::from_value(json!({"version":1,"entries":[valid,valid]}))?;
    assert!(duplicates.check().is_err());
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("input.wav");
    write_wav(&file, 44100, 960)?;
    assert!(wav(&file, 960).is_err());
    write_wav(&file, 48000, 959)?;
    assert!(wav(&file, 960).is_err());
    write_wav(&file, 48000, 960)?;
    assert_eq!(wav(&file, 960)?, fs::read(&file)?);
    fs::OpenOptions::new()
        .write(true)
        .open(&file)?
        .set_len(60)?;
    assert!(wav(&file, 960).is_err());
    Ok(())
}

#[test]
fn published_table_revisions_are_stable_and_old_audio_is_immutable() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let (empty, initial) = Table::load(root)?;
    assert!(empty.entries.is_empty() && initial.is_empty());
    let source = root.join("source.wav");
    write_wav(&source, 48_000, 960)?;
    let content = wav(&source, 960)?;
    let hash = blake3::hash(&content).to_string();
    let path = root.join("takes").join(format!("{hash}.wav"));
    atomic(&path, &content, false)?;
    let mut entry = route(&"a".repeat(24));
    entry["take"] = json!(hash);
    let bytes = serde_json::to_vec(&json!({"version":1,"entries":[entry]}))?;
    let manifest = root.join("current.json");
    atomic(&manifest, &bytes, true)?;
    let (table, revision) = Table::load(root)?;
    assert_eq!(revision, blake3::hash(&bytes).to_string());
    assert_eq!(table.entries[0].take.as_deref(), Some(hash.as_str()));
    assert!(atomic(&path, b"overwrite", false).is_err());
    atomic(&manifest, &serde_json::to_vec(&empty)?, true)?;
    let (restored, next) = Table::load(root)?;
    assert!(restored.entries.is_empty());
    assert_ne!(revision, next);
    assert_eq!(fs::read(path)?, content);
    Ok(())
}

#[test]
fn corrupt_manifest_is_not_treated_as_an_empty_project() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let manifest = temp.path().join("current.json");
    for data in [r#"{"version":2,"entries":[]}"#, "{"] {
        fs::write(&manifest, data)?;
        assert!(Table::load(temp.path()).is_err());
        assert_eq!(fs::read_to_string(&manifest)?, data);
    }
    Ok(())
}
