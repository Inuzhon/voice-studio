use super::*;
use std::fs;

fn sample() -> Result<Corpus> {
    let mut corpus = Corpus::default();
    corpus.push("STORY", &"a".repeat(24), [1, 2, 3, 4, 5, 6, 7].into_iter())?;
    corpus.push(CENTRAL, &"b".repeat(24), [3, 4, 8, 9].into_iter())?;
    corpus.push(HELI, &"c".repeat(24), [8, 0, 9, 10, 11].into_iter())?;
    corpus.push(PED, &"d".repeat(24), [12, 13, 12, 13, 14].into_iter())?;
    corpus.push(PED, &"e".repeat(24), [15, 0, 16, 16].into_iter())?;
    Ok(corpus)
}

#[test]
fn cross_bank_and_repeated_pairs_are_rejected_before_sampling() -> Result<()> {
    let (bytes, r) = sample()?.finish(8)?;
    assert_eq!(r["story"], json!({"eligible":1,"covered":1,"anchors":4}));
    assert_eq!(r["ambient"], json!({"eligible":4,"covered":3,"anchors":4}));
    assert_eq!(r["ambiguous"], 2);
    let records = bytes[HEADER..].as_chunks::<RECORD>().0;
    assert_eq!(records.len(), 8);
    assert_eq!(records.iter().filter(|r| r[16] == 0xdd).count(), 2);
    for rec in records {
        let a = u64::from_le_bytes(rec[..8].try_into()?);
        let b = u64::from_le_bytes(rec[8..16].try_into()?);
        assert_ne!(a, b);
        assert!(![(3, 4), (12, 13), (15, 16), (7, 3), (11, 12), (14, 15)].contains(&(a, b)));
    }
    assert!(sample()?.finish(6).is_err());
    let mut duplicate = sample()?;
    duplicate.push(PED, &"a".repeat(24), [18, 19].into_iter())?;
    assert!(duplicate.finish(9).is_err());
    Ok(())
}

#[test]
fn explicit_install_preserves_old_pair_and_ensure_never_downgrades() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let game = subdir(temp.path(), "game")?;
    let studio = subdir(temp.path(), "voice-studio")?;
    let out = subdir(&studio, "opuscatalog")?;
    let index = temp.path().join("voices.tsv");
    let c = Config {
        game,
        studio,
        out,
        index,
        cli: temp.path().join("unused"),
    };
    for archive in crate::global::ARCHIVES {
        let path = c.game.join(archive);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, b"game")?;
    }
    fs::write(&c.index, b"catalog")?;
    let dir = subdir(&subdir(&c.studio, "chase")?, "index")?;
    let live = subdir(&c.studio, "live")?;
    let bin = live.join("global-v1.bin");
    let report = live.join("global-v1.json");
    fs::write(&bin, b"old")?;
    fs::write(&report, b"old metadata")?;
    let (mut bytes, mut result) = sample()?.finish(8)?;
    result["sources"] = sources(&c)?;
    fs::write(dir.join("global-v1.json"), serde_json::to_vec(&result)?)?;
    bytes[HEADER] ^= 1;
    fs::write(dir.join("global-v1.bin"), &bytes)?;
    assert!(install(&c).is_err());
    assert_eq!(fs::read(&bin)?, b"old");
    bytes[HEADER] ^= 1;
    fs::write(dir.join("global-v1.bin"), &bytes)?;
    install(&c)?;
    let backups = dir.join("backups");
    let backup = fs::read_dir(&backups)?.next().unwrap()?.path();
    assert_eq!(fs::read(backup.join("global-v1.bin"))?, b"old");
    assert_eq!(fs::read(backup.join("global-v1.json"))?, b"old metadata");
    install(&c)?;
    assert_eq!(fs::read_dir(&backups)?.count(), 1);
    crate::global::build(&c, true)?;
    assert_eq!(fs::read(&bin)?, bytes);
    fs::write(&c.index, b"catalog changed")?;
    assert!(
        crate::global::build(&c, true)
            .unwrap_err()
            .to_string()
            .contains("устарел")
    );
    assert!(install(&c).is_err());
    assert_eq!(fs::read(&bin)?, bytes);
    Ok(())
}
