use super::*;

#[test]
fn scan_never_syncs_live_files_and_apply_requires_editor_lock() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let index = root.join("voices.tsv");
    let game = root.join("game");
    let input = root.join("patch");
    for dir in [&game, &input] {
        fs::create_dir(dir)?;
        fs::write(dir.join("audio.rpf"), [0; 64])?;
    }
    let config = || catalog::Config {
        root: root.into(),
        index: index.clone(),
        tools: voice_core::archive::Tools {
            cli: root.join("no-cli"),
            game: game.clone(),
            inspector: root.join("no-engine"),
        },
    };
    fs::write(
        &index,
        concat!(
            "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k\n",
            "single\tw\t00000001\tL\tA\tПривет\tHello\taudio.rpf\tbank\tx.awc\t0x0000000000000001/0x0000000000000002\t1\tOpus-mono\t3\n"
        ),
    )?;
    let id = catalog::Catalog::load(&index)?.rows[0].id.clone();
    let bytes = audio::encoded(&[12, 34, 56])?;
    let hash = blake3::hash(&bytes).to_string();
    let live = root.join("live");
    fs::create_dir_all(live.join("takes"))?;
    fs::write(live.join(format!("takes/{hash}.wav")), bytes)?;
    let mut route = serde_json::to_value(awc::Record::from_packets(&id, 3, &[&[1]]))?;
    route["take"] = serde_json::json!(hash);
    fs::write(
        live.join("current.json"),
        serde_json::to_vec(&serde_json::json!({"version":1,"entries":[route]}))?,
    )?;
    let args = [input.to_string_lossy().to_string(), "--apply".into()];
    let lock = File::create(root.join("studio.lock"))?;
    lock.try_lock()?;
    run(config(), &args[..1])?;
    assert!(!root.join("clips").exists() && !root.join("project").exists());
    assert!(
        run(config(), &args)
            .unwrap_err()
            .to_string()
            .contains("занят")
    );
    drop(lock);
    // Include-existing must inspect even a published line, hence detect the bad header.
    let args = [
        args[0].clone(),
        "--include-existing".into(),
        "--apply".into(),
    ];
    assert!(
        run(config(), &args)
            .unwrap_err()
            .to_string()
            .contains("нули")
    );
    assert!(!root.join("clips").exists() && !root.join("project").exists());
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("imports/foreign-last.json"))?)?;
    assert_eq!(report["error_count"], 1);
    Ok(())
}

#[test]
fn apply_writes_a_marked_take_and_selects_it() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let ready = root.join("ready.wav");
    let samples = [0i16, 1200, -1200];
    audio::write(&ready, &samples)?;
    let bytes = fs::read(&ready)?;
    assert_eq!(audio::encoded(&samples)?, bytes);
    let take_id = blake3::hash(&bytes).to_hex().as_str()[..32].to_owned();
    let id = "a".repeat(24);
    let row = RowInfo {
        id: id.clone(),
        label: "LINE".into(),
        samples: samples.len() as u32,
        archive: "audio.rpf".into(),
        container_key: "container".into(),
        stream: "1BBD5B90".into(),
        selector: "0x0000000000000001/0x0000000000000002".into(),
        selector_a: "0x0000000000000001".into(),
        selector_b: "0x0000000000000002".into(),
        bank: String::new(),
        published: false,
        draft: Draft {
            text: "Привет".into(),
            ..Default::default()
        },
    };
    let index = root.join("original.json");
    fs::write(
        &index,
        serde_json::to_vec(&awc::Record::from_packets(&id, 3, &[&[1, 2, 3]]))?,
    )?;
    let mut pending = Pending {
        row,
        index,
        take_id: take_id.clone(),
        ready,
        metrics: audio::measure(&samples),
    };
    let mut project = catalog::Project::new();
    let mut stats = Stats::default();
    apply_pending(
        root,
        &mut project,
        std::slice::from_ref(&pending),
        "PACK",
        &mut stats,
    )?;
    assert_eq!(stats.imported, 1);
    assert_eq!(stats.selected, 1);
    let entry = &project[&id];
    assert_eq!(entry.selected.as_deref(), Some(take_id.as_str()));
    assert_eq!(entry.takes.len(), 1);
    assert_eq!(entry.takes[0].imported.as_ref().unwrap().pack, "PACK");
    assert!(take_path(root, &id, &take_id, false).is_file());
    assert!(take_path(root, &id, &take_id, true).is_file());
    assert_eq!(take_id, blake3::hash(&bytes).to_hex().as_str()[..32]);
    let include = Options {
        include_existing: true,
        ..Options::default()
    };
    assert!(!can_add(Some(entry), &pending, &include));
    let mut existing = entry.clone();
    existing.trash.append(&mut existing.takes);
    existing.selected = None;
    assert!(!can_add(Some(&existing), &pending, &include));
    let mut own = entry.clone();
    own.takes[0].imported = None;
    own.takes[0].id = "f".repeat(32);
    own.selected = Some(own.takes[0].id.clone());
    own.draft.text.clear();
    own.draft.notes = "Правка".into();
    assert!(!can_add(Some(&own), &pending, &Options::default()));
    assert!(can_add(Some(&own), &pending, &include));
    own.hidden = true;
    assert!(!can_add(Some(&own), &pending, &include));
    own.hidden = false;
    project.insert(id.clone(), own);
    let mut stats = Stats::default();
    apply_pending(
        root,
        &mut project,
        std::slice::from_ref(&pending),
        "ALT",
        &mut stats,
    )?;
    assert_eq!((stats.imported, stats.selected), (1, 0));
    let loaded = catalog::load_project(root)?;
    assert_eq!(loaded[&id].selected, Some("f".repeat(32)));
    assert_eq!(loaded[&id].takes.len(), 2);
    assert_eq!(loaded[&id].draft.notes, "Правка");
    assert!(loaded[&id].draft.text.is_empty());
    pending.row.published = true;
    assert!(!can_add(None, &pending, &Options::default()));
    assert!(can_add(None, &pending, &include));
    project.clear();
    let mut stats = Stats::default();
    apply_pending(
        root,
        &mut project,
        std::slice::from_ref(&pending),
        "ALT",
        &mut stats,
    )?;
    assert!(project[&id].selected.is_none());
    assert!(root.join(format!("opuscatalog/{id}.json")).is_file());
    fs::write(&pending.ready, b"tampered")?;
    project.clear();
    assert!(apply_pending(root, &mut project, &[pending], "ALT", &mut stats).is_err());
    assert!(project.is_empty());
    Ok(())
}

#[test]
fn finds_similar_audio() {
    let a: Vec<i16> = (0..4800)
        .map(|i| ((i as f64 * 0.07).sin() * 9000.) as i16)
        .collect();
    let scaled: Vec<i16> = a.iter().map(|v| v / 2).collect();
    let other: Vec<i16> = (0..4800)
        .map(|i| ((i as f64 * 0.31).cos() * 9000.) as i16)
        .collect();
    assert!(same_audio(&a, &a));
    assert!(same_audio(&a, &scaled));
    assert!(!same_audio(&a, &other));
    assert!(!same_audio(&a, &a[..4799]));
}

#[test]
fn wrong_build_or_partial_download_fails() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let reference = temp.path().join("original.rpf");
    let input = temp.path().join("patch.rpf");
    let mut bytes = vec![0u8; 80];
    fs::write(&input, &bytes)?;
    bytes[..4].copy_from_slice(b"9FPR");
    fs::write(&reference, &bytes)?;
    assert!(check_archive(&input, &reference).is_err());
    fs::write(&input, &bytes[..70])?;
    assert!(check_archive(&input, &reference).is_err());
    bytes[79] = 1;
    fs::write(&input, &bytes)?;
    check_archive(&input, &reference)?;
    bytes[9] = 1;
    fs::write(&input, &bytes)?;
    assert!(check_archive(&input, &reference).is_err());
    bytes[0] = 1;
    fs::write(&input, &bytes)?;
    assert!(check_archive(&input, &reference).is_err());
    Ok(())
}

#[test]
fn selectors_are_isolated_and_ambiguous_names_fail() -> Result<()> {
    let temp = tempfile::tempdir()?;
    for key in ["a", "b"] {
        let folder = temp.path().join(key);
        fs::create_dir(&folder)?;
        fs::write(folder.join("line.awc"), key)?;
    }
    for key in ["a", "b"] {
        assert_eq!(fs::read_to_string(single(&temp.path().join(key))?)?, key);
    }
    assert!(files(temp.path()).is_err());
    fs::write(temp.path().join("a/extra.awc"), b"")?;
    assert!(single(&temp.path().join("a")).is_err());
    Ok(())
}

#[test]
fn empty_filters_cannot_turn_into_a_full_run() {
    for flag in ["--limit", "--workers", "--chapter"] {
        assert!(Options::parse(&["input".into(), flag.into(), "0".into()]).is_err());
    }
    for flag in ["--bank", "--container", "--name"] {
        assert!(Options::parse(&["input".into(), flag.into(), " ".into()]).is_err());
    }
}

#[test]
fn a_game_folder_is_accepted_too() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("Game")).unwrap();
    fs::write(temp.path().join("Game/audio.rpf"), b"9FPR").unwrap();
    assert!(root(temp.path()).unwrap().ends_with("Game"));
}

#[test]
fn labels_the_release_folder() {
    assert_eq!(label(Path::new("packs/RUS_VOICE/Game"), None), "RUS_VOICE");
    assert_eq!(label(Path::new("packs/RUS_VOICE/Game"), Some("x")), "x");
}
