use super::*;
use voice_live::{Packet, Route};

fn write_sample(file: &Path, value: i16) -> Result<String> {
    let mut out = hound::WavWriter::create(
        file,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for _ in 0..960 {
        out.write_sample(value)?;
    }
    out.finalize()?;
    digest(file)
}

#[test]
fn trial_is_separate_and_rejects_stale_or_invalid_edits() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let bench = tmp.path().canonicalize()?;
    let live = bench.join("voice-studio/live");
    let run = "0123456789abcdef";
    let sync = bench.join("voice-studio/pause-sync");
    let report_path = sync.join("report.json");
    let trials = bench.join("voice-pause-trials");
    let pack = trials.join(run);
    let marker = trials.join("selected.txt");
    let id = "11".repeat(12);
    let next = "22".repeat(12);
    let after = sync.join(run).join(&id).join("after.wav");
    fs::create_dir_all(after.parent().unwrap())?;
    fs::create_dir_all(live.join("takes"))?;
    let mut global = b"VSGLOB01".to_vec();
    global.extend([0; 8]);
    global.extend(blake3::hash(&[]).as_bytes());
    fs::write(live.join("global-v1.bin"), global)?;
    let before = live.join("base.wav");
    let previous = write_sample(&before, 1200)?;
    let original = live.join(format!("takes/{previous}.wav"));
    fs::rename(before, &original)?;
    let hash = write_sample(&after, 1300)?;
    let route = |id| Route {
        scene: false,
        standalone: false,
        id,
        samples: 960,
        skip: 0,
        packets: vec![Packet {
            hash: "aa".repeat(32),
            frames: 960,
        }],
        take: Some(previous.clone()),
    };
    let source = serde_json::to_vec(&Table {
        version: 1,
        entries: vec![route(id.clone()), route(next.clone())],
    })?;
    fs::write(live.join("current.json"), &source)?;
    let revision = blake3::hash(&source).to_string();
    let report = json!({
        "version":1,"run":run,"revision":revision,
        "rows":[
            {"id":id,"kind":"story","previous":previous,"status":"ready","hash":hash,
                "afterLossMs":0,"speed":1.25},
            {"id":next,"kind":"story","previous":previous,"status":"review"}
        ]
    });
    for (field, invalid) in [
        ("speed", json!(1.26)),
        ("afterLossMs", json!(1)),
        ("hash", json!("cc".repeat(32))),
        ("previous", json!("dd".repeat(32))),
        ("id", json!("../../bad")),
    ] {
        let mut bad = report.clone();
        bad["rows"][0][field] = invalid;
        fs::write(&report_path, serde_json::to_vec(&bad)?)?;
        assert!(build(&bench, Some(run)).is_err());
        assert!(!trials.exists());
    }
    fs::write(&report_path, serde_json::to_vec(&report)?)?;
    build(&bench, None)?;
    assert!(!trials.exists());
    build(&bench, Some(run))?;
    assert!(!marker.exists());
    assert!(build(&bench, Some(run)).is_err());
    let (trial, _) = Table::load(&pack)?;
    assert_eq!(trial.entries[0].take.as_ref(), Some(&hash));
    assert!(trial.entries[0].standalone);
    assert_eq!(trial.entries[1].take.as_ref(), Some(&previous));
    assert!(!trial.entries[1].scene);
    assert_eq!(digest(&live.join("current.json"))?, revision);
    fs::write(live.join("current.json"), b"stale")?;
    assert!(select(&bench, run).is_err());
    assert!(!marker.exists());
    fs::write(live.join("current.json"), source)?;
    select(&bench, run)?;
    assert_eq!(fs::read_to_string(marker)?, run);
    // Both the old take and the synchronized one must be full independent copies.
    fs::write(&original, b"changed")?;
    fs::write(&after, b"changed")?;
    let mut check = Export::new(None)?;
    check.table(&trial, &pack)?;
    check.finish()?;
    Ok(())
}
