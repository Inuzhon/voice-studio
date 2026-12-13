use super::*;
fn hashes(samples: u32, p: &[&[u8]]) -> Vec<String> {
    let mut line = String::new();
    fingerprint(
        &mut line,
        "0123456789abcdef01234567",
        samples,
        p,
        &mut vec![],
    )
    .unwrap();
    line.trim_end().split('\t').map(String::from).collect()
}
#[test]
fn timing_packet_boundaries_and_interior_pauses_are_significant() {
    let pause: &[u8] = &[0xf8, 0xff, 0xfe];
    let a: &[u8] = &[1; 18];
    let b: &[u8] = &[2; 18];
    let ordinary = hashes(1500, &[a, b]);
    let padded = hashes(3420, &[pause, a, b, pause]);
    let inner = hashes(2460, &[a, pause, b]);
    assert_eq!(ordinary[8], "1");
    assert_eq!(ordinary[2], padded[2]);
    assert_ne!(ordinary[1], padded[1]);
    assert_ne!(ordinary[1], hashes(1499, &[a, b])[1]);
    assert_ne!(ordinary[2], inner[2]);
    let combined = [a, b].concat();
    let other = hashes(1500, &[&combined[..17], &combined[17..]]);
    assert_ne!(ordinary[1], other[1]);
    assert_ne!(ordinary[2], other[2]);
    for rejected in [
        hashes(1500, &[pause, pause]),
        hashes(1500, &[a, a]),
        hashes(1500, &[pause, a]),
    ] {
        assert_eq!(rejected[8], "0");
        assert_eq!(rejected[2], "");
    }
}

#[test]
fn checkpoints_resume_only_verified_bytes_and_never_rewrite_finished_tables() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().canonicalize()?.join("audio-example");
    let part = path.with_extension("part");
    let result = path.with_extension("tsv");
    let mut initial = Output::open(path.clone(), "first".into())?.unwrap();
    initial.read = 1;
    initial.lines.push_str("committed\n");
    initial.flush(false)?;
    drop(initial);
    File::options()
        .append(true)
        .open(&part)?
        .write_all(b"interrupted and discarded")?;
    assert!(Output::open(path.clone(), "wrong".into()).is_err());
    let mut next = Output::open(path.clone(), "first".into())?.unwrap();
    assert!(next.skip());
    assert!(!next.skip());
    next.read += 1;
    next.lines.push_str("next\n");
    next.finish()?;
    assert_eq!(
        fs::read_to_string(&result)?,
        format!("{HEADER}committed\nnext\n")
    );
    assert!(Output::open(path.clone(), "first".into())?.is_none());
    fs::write(&result, "altered")?;
    assert!(Output::open(path, "first".into()).is_err());
    assert_eq!(fs::read_to_string(result)?, "altered");
    Ok(())
}
