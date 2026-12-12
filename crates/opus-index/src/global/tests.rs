use super::*;

fn row(id: u8, hashes: &[u64]) -> (Line, Stream) {
    (
        Line {
            id: format!("{id:02x}").repeat(12),
            group: "INTRO".into(),
            stream: 1,
            samples: 960,
        },
        Stream {
            hashes: hashes.to_vec(),
            error: None,
        },
    )
}

#[test]
fn rejects_internal_collisions_repeats_and_short_packets() -> Result<()> {
    // 3→4 is a candidate for the second ID but also occurs inside the first.
    // 6→7 repeats in one stream. A short packet (0) must break adjacency.
    let rows = [
        row(1, &[1, 2, 3, 4, 5, 6, 7, 6, 7]),
        row(2, &[3, 4]),
        row(3, &[1, 0, 2, 2]),
    ];
    let (mut positions, ambiguous) = unique_positions(&rows)?;
    positions[0].sort_unstable();
    assert_eq!(positions, [vec![1, 2, 4, 5, 7], vec![], vec![]]);
    assert_eq!(ambiguous, 2);
    let (_, report) = assemble(&rows)?;
    assert_eq!(report["covered"], 1);
    assert_eq!(report["excluded"].as_array().unwrap().len(), 2);
    assert_eq!(report["groups"][0]["eligible"], 3);
    assert!(assemble(&rows[2..]).is_err());
    Ok(())
}

#[test]
fn global_layout_has_first_and_distributed_positions_and_strict_numeric_order() -> Result<()> {
    let rows = [
        row(1, &[256, 257, 258, 259, 260, 261, 262, 263, 264, 265, 266]),
        row(2, &[255, 256]),
    ];
    let (bytes, report) = assemble(&rows)?;
    assert_eq!(&bytes[..8], b"VSGLOB01");
    assert_eq!(&bytes[8..16], &[2, 0, 0, 0, 5, 0, 0, 0]);
    assert_eq!(&bytes[16..48], blake3::hash(&bytes[48..]).as_bytes());
    assert_eq!(bytes.len(), 48 + 5 * 32);
    assert_eq!(report["anchors"], 5);
    for (record, (id, at, key)) in bytes[48..].as_chunks::<32>().0.iter().zip([
        (2, 1u32, 255u64),
        (1, 1, 256),
        (1, 4, 259),
        (1, 7, 262),
        (1, 10, 265),
    ]) {
        assert_eq!(&record[..8], &key.to_le_bytes());
        assert_eq!(&record[8..16], &(key + 1).to_le_bytes());
        assert_eq!(&record[16..28], &[id; 12]);
        assert_eq!(&record[28..32], &at.to_le_bytes());
    }
    Ok(())
}

#[test]
fn ensure_rechecks_sources_version_length_header_and_body() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let index = dir.path().join("test.bin");
    let report = dir.path().join("test.json");
    let stamp = json!({"voices.tsv":{"size":45,"mtime_ns":"120"}});
    let (bytes, mut result) = assemble(&[row(1, &[9, 10])])?;
    result["sources"] = stamp.clone();
    atomic(&report, &serde_json::to_vec(&result)?)?;
    atomic(&index, &bytes)?;
    current(&index, &report, &stamp)?;
    assert!(current(&index, &report, &json!({})).is_err());
    for at in [0, 8, 12, 16, 48] {
        let mut bad = bytes.clone();
        bad[at] ^= 1;
        atomic(&index, &bad)?;
        assert!(current(&index, &report, &stamp).is_err());
    }
    atomic(&index, &bytes[..bytes.len() - 1])?;
    assert!(current(&index, &report, &stamp).is_err());
    atomic(&index, &bytes)?;
    result["version"] = json!(VERSION + 1);
    atomic(&report, &serde_json::to_vec(&result)?)?;
    assert!(current(&index, &report, &stamp).is_err());
    Ok(())
}

#[test]
fn errors_list_id_and_reason_but_do_not_create_anchors() -> Result<()> {
    let mut broken = row(2, &[]);
    broken.1.error = Some("TOC".into());
    let (_, report) = assemble(&[row(1, &[2, 3]), broken])?;
    assert_eq!(report["errors"], 1);
    assert_eq!(report["anchors"], 1);
    assert_eq!(
        report["excluded"][0],
        json!({"id":"02".repeat(12),"reason":"TOC"})
    );
    Ok(())
}

#[test]
fn second_builder_cannot_touch_the_published_index() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let studio = dir.path().to_owned();
    let out = subdir(&studio, "opuscatalog")?;
    let cache = subdir(&out, "global-v1")?;
    let lock = fs::File::create(cache.join("build.lock"))?;
    lock.try_lock()?;
    let live = subdir(&studio, "live")?;
    let index = live.join("global-v1.bin");
    fs::write(&index, b"old")?;
    let config = Config {
        game: studio.join("missing"),
        cli: studio.join("missing"),
        index: studio.join("missing"),
        studio,
        out,
    };
    let error = build(&config, false).unwrap_err();
    assert!(error.to_string().contains("Уже идёт сборка"));
    drop(lock);
    assert!(
        build(&config, false)
            .unwrap_err()
            .to_string()
            .contains("Нет файла")
    );
    assert_eq!(fs::read(index)?, b"old");
    Ok(())
}

// Compare the directly read nested-RPF data with independently exported
// per-line OpenRage fingerprints. Read-only and opt-in for local installs.
#[test]
#[ignore = "requires a local global index and per-line Opus records"]
fn compare_exported_records() -> Result<()> {
    let paths = voice_core::paths::Paths::load()?;
    let root = paths.bench.join("voice-studio");
    let folder = root.join("opuscatalog");
    let bytes = fs::read(root.join("live/global-v1.bin"))?;
    let mut keys = BTreeMap::new();
    for row in bytes[HEADER..].as_chunks::<RECORD>().0 {
        let pair = (
            u64::from_le_bytes(row[..8].try_into()?),
            u64::from_le_bytes(row[8..16].try_into()?),
        );
        let pos = u32::from_le_bytes(row[28..].try_into()?) as usize;
        keys.entry(&row[16..28])
            .or_insert_with(Vec::new)
            .push((pos, pair));
    }
    let mut matched = 0;
    let mut seen = 0;
    let mut anchors = 0;
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let line: crate::Record = serde_json::from_slice(&fs::read(path)?)?;
        seen += 1;
        if let Some(matches) = keys.get(binary_id(&line.id)?.as_slice()) {
            matched += 1;
            let hash = |i: usize| -> Result<u64> {
                let full = blake3::Hash::from_hex(&line.packets[i].hash)?;
                Ok(u64::from_le_bytes(full.as_bytes()[..8].try_into()?))
            };
            for &(pos, pair) in matches {
                assert_eq!(
                    pair,
                    (hash(pos - 1)?, hash(pos)?),
                    "{} packet {pos}",
                    line.id
                );
                anchors += 1;
            }
        }
    }
    eprintln!("{matched}/{seen} IDs · {anchors} anchors verified");
    assert!(anchors > 0);
    Ok(())
}
