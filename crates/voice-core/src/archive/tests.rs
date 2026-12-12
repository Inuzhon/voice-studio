use super::*;

#[test]
fn vvp_round_trip_all_layouts_and_boundaries() -> Result<()> {
    let root = tempfile::tempdir()?;
    let game = root.path().join("game-source");
    fs::create_dir(&game)?;
    let exe = game.join("game_scarlett_master.exe");
    fs::write(&exe, b"fixture")?;
    let digest = hash(&exe)?.to_hex().to_string();
    for (i, &archive) in packages::ARCHIVES.iter().enumerate() {
        let original = game.join(archive);
        fs::create_dir_all(original.parent().unwrap())?;
        let mut bytes = vec![42; 2 * 1024 * 1024 + 15];
        bytes[..4].copy_from_slice(b"9FPR");
        fs::write(&original, &bytes)?;
        let before = hash(&original)?;
        for n in [
            64,
            4095,
            4096,
            2 * 1024 * 1024 - 1,
            2 * 1024 * 1024,
            bytes.len() - 1,
        ] {
            bytes[n] = 7
        }
        let dest = root.path().join(format!("fixture-{i}"));
        fs::write(&dest, &bytes)?;
        let patch = root.path().join(format!("new-{i}.vvp"));
        portable::encode(&original, &dest, archive, &digest, &patch, &|_| {})?;
        ensure!(patch.metadata()?.len() < 10000, "Ожидался компактный пакет");
        for (k, mode) in [
            Format::Vodka,
            Format::Victory,
            Format::Overlay,
            Format::Game,
            Format::Vise,
        ]
        .into_iter()
        .enumerate()
        {
            let work = root.path().join(format!("{i}{k}-12345678"));
            let out = portable::restore(&patch, &game, mode, &work, |_| {})?;
            let path = match mode {
                Format::Vodka | Format::Victory => {
                    if mode == Format::Vodka {
                        assert!(fs::read_to_string(out.join("README.txt"))?.contains("VODKA"));
                    }
                    assert_eq!(
                        exports(root.path())
                            .get(&format!("{i}{k}-12345678"))
                            .unwrap(),
                        archive
                    );
                    out.join(Path::new(archive).file_name().unwrap())
                }
                Format::Overlay => out.join("overlay").join(archive),
                Format::Vise => out.join("mods/g").join(archive),
                _ => out.join("Game").join(archive),
            };
            assert_eq!(hash(&path)?, hash(&dest)?);
            assert_eq!(
                out.join("model.json").exists(),
                matches!(mode, Format::Vodka | Format::Victory)
            );
            assert!(portable::restore(&patch, &game, mode, &work, |_| {}).is_err());
        }
        assert_eq!(before, hash(&original)?);
        let raw = fs::read(&patch)?;
        let mut bad = raw.clone();
        bad[8] = 9;
        let mut header = raw.clone();
        header[113..121].copy_from_slice(&0u64.to_le_bytes());
        let mut wrong = raw.clone();
        wrong[81] ^= 1;
        for (k, data) in [
            bad,
            header,
            wrong,
            raw[..raw.len() - 1].to_vec(),
            [raw.clone(), vec![1]].concat(),
        ]
        .into_iter()
        .enumerate()
        {
            fs::write(&patch, data)?;
            let out = root.path().join(format!("broken-{i}-{k}"));
            assert!(portable::restore(&patch, &game, Format::Overlay, &out, |_| {}).is_err());
            assert!(!out.exists() || out.read_dir()?.next().is_none());
        }
        fs::write(&patch, &raw)?;
        fs::write(&original, &bytes)?;
        assert!(
            portable::restore(
                &patch,
                &game,
                Format::Game,
                &root.path().join(format!("wrong-{i}")),
                |_| {}
            )
            .is_err()
        );
        assert!(
            portable::restore(&patch, &game, Format::Game, &game.join("avoid"), |_| {}).is_err()
        );
        assert!(!game.join("avoid").exists());
    }
    Ok(())
}

fn clip() -> Clip {
    Clip {
        archive: "audio.rpf".into(),
        selector: "0x0123456789abcdef/0x0000000000000001".into(),
        stream: "1234ABCD".into(),
        samples: 8,
    }
}

#[test]
fn rejects_paths_and_ambiguous_jobs() {
    let a = clip();
    assert!(a.validate().is_ok());
    for bad in [
        "../bad",
        "first/0x0000000000000001",
        "0x0123456789abcdef/0x0000000000000001/..",
    ] {
        assert!(
            Clip {
                selector: bad.to_owned(),
                ..a.clone()
            }
            .validate()
            .is_err()
        );
    }
    for bad in [
        Clip {
            stream: "../../ab".into(),
            ..a.clone()
        },
        Clip {
            archive: "../audio.rpf".into(),
            ..a.clone()
        },
    ] {
        assert!(bad.validate().is_err());
    }
    let b = Clip {
        stream: a.stream.to_lowercase(),
        ..a.clone()
    };
    let c = Clip {
        archive: "pack/story000/story000.rpf".into(),
        ..a.clone()
    };
    assert!(group(&[]).is_err());
    for second in [b, c] {
        assert!(group(&[(a.clone(), "1".into()), (second, "2".into())]).is_err());
    }
}

#[test]
fn preserves_existing_folders_and_game() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let game = dir.path().join("game");
    fs::create_dir(&game)?;
    assert!(workspace(&game, &game.join("new/unsafe")).is_err());
    assert!(!game.join("new").exists());
    let ok = dir.path().join("project/output");
    workspace(&game, &ok)?;
    assert!(workspace(&game, &ok).is_err());
    Ok(())
}

#[test]
fn timing_data_and_sample_counts_survive_separately() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("test.awc");
    // Synthetic bank with one mono format record and a two-byte marker.
    let mut bytes = vec![0u8; 70];
    bytes[..4].copy_from_slice(b"ADAT");
    bytes[4] = 1;
    bytes[8] = 1;
    bytes[16..20].copy_from_slice(&((2u32 << 29) | 7).to_le_bytes());
    bytes[20..28].copy_from_slice(&((0x76u64 << 56) | (32 << 28) | 36).to_le_bytes());
    bytes[28..36].copy_from_slice(&((0xbdu64 << 56) | (2 << 28) | 68).to_le_bytes());
    bytes[36] = 8;
    bytes[48] = 8;
    bytes[64] = 11;
    bytes[65] = 1;
    fs::write(&path, &bytes)?;
    let original = Bank::inspect(&path)?;
    original.require("00000007", 8)?;
    assert!(original.require("00000007", 9).is_err());
    bytes[69] = 1;
    fs::write(&path, &bytes)?;
    assert_ne!(original, Bank::inspect(&path)?);
    fs::write(&path, &bytes[..69])?;
    assert!(Bank::inspect(&path).is_err());
    Ok(())
}

#[test]
fn checks_actual_samples_including_truncation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("sample.wav");
    let mut wav = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for s in 1..=8 {
        wav.write_sample(s as i16)?;
    }
    wav.finalize()?;
    check_wav(&path, 8)?;
    assert!(check_wav(&path, 7).is_err());
    let file = fs::OpenOptions::new().write(true).open(&path)?;
    file.set_len(file.metadata()?.len() - 2)?;
    assert!(check_wav(&path, 8).is_err());
    Ok(())
}

// The private test specification is an array of [archive, selector, id, samples, path].
// No asset identifiers are fixtures in this repository.
#[test]
#[ignore = "Requires a local installation, OpenRage and an external WAV test set"]
fn local_archive_pass() -> Result<()> {
    let config = |key: &str| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .with_context(|| format!("Missing {key}"))
    };
    let tools = Tools {
        cli: config("VS_TEST_CLI")?,
        game: config("VS_TEST_GAME")?,
        inspector: config("VS_TEST_VICTORY")?,
    };
    let root = config("VS_TEST_WORK")?;
    let data: Vec<(String, String, String, u32, PathBuf)> =
        serde_json::from_slice(&fs::read(config("VS_TEST_JSON")?)?)?;
    let items: Vec<_> = data
        .into_iter()
        .map(|(archive, selector, stream, samples, path)| {
            (
                Clip {
                    archive,
                    selector,
                    stream,
                    samples,
                },
                path,
            )
        })
        .collect();
    let exe_hash = tools.game_hash()?;
    ensure!(!items.is_empty(), "Empty test suite");
    let out = extract(&tools, &items[0].0, &root.join("original"))?;
    check_wav(&out, items[0].0.samples)?;
    let dir = build(&tools, &items, &root.join("trial"), false, |event| {
        println!("{event}")
    })?;
    for item in &items {
        assert!(dir.join(&item.0.selector).is_file());
    }
    if let Some(copy) = std::env::var_os("VS_TEST_COPY") {
        let temp = tempfile::tempdir_in(&root)?;
        let actual = tools.unpack(
            Path::new(&copy),
            &items[0].0.selector,
            &temp.path().join("bank"),
        )?;
        assert_eq!(hash(&actual)?, hash(&dir.join(&items[0].0.selector))?);
    }
    if std::env::var_os("VS_TEST_COMPACT").is_some() {
        let archive = &items[0].0.archive;
        ensure!(
            tools.game.join(archive).metadata()?.len() < 32 << 20,
            "Compact RPF only"
        );
        let package = build(&tools, &items, &root.join("compact"), true, |event| {
            println!("{event}")
        })?;
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(package.join("model.json"))?)?;
        assert_eq!(manifest["version"], 2);
        assert_eq!(manifest["archive"], archive.as_str());
        assert_eq!(manifest["game_blake3"], exe_hash);
        assert!(
            package
                .join(manifest["patched_archive"].as_str().unwrap())
                .is_file()
        );
    }
    Ok(())
}
