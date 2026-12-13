use super::*;
use voice_live::Packet;

fn route(no: u8, take: Option<&str>) -> Route {
    Route {
        scene: false,
        standalone: false,
        id: format!("{no:024x}"),
        skip: 0,
        samples: 960,
        packets: vec![Packet {
            hash: format!("{no:064x}"),
            frames: 960,
        }],
        take: take.map(str::to_string),
    }
}
fn save(path: &Path, value: &impl serde::Serialize) -> Result<String> {
    fs::create_dir_all(path.parent().unwrap())?;
    let data = serde_json::to_vec(value)?;
    fs::write(path, &data)?;
    Ok(blake3::hash(&data).to_string())
}
fn table(list: &[&str]) -> Table {
    Table {
        version: 1,
        entries: list
            .iter()
            .enumerate()
            .map(|(i, k)| route(i as u8, Some(k)))
            .collect(),
    }
}
fn take(root: &Path, n: i16, filename: Option<&str>) -> Result<String> {
    let bytes = voice_core::audio::encoded(&vec![n; 960])?;
    let key = blake3::hash(&bytes).to_string();
    let file = filename.map_or_else(
        || root.join(format!("takes/{key}.wav")),
        |s| root.join(format!("listen/{s}.wav")),
    );
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(&file, bytes)?;
    Ok(key)
}

#[test]
fn selection_key_matches_studio_rules() {
    assert!(valid_batch("actor-12_test"));
    assert!(valid_batch(&"k".repeat(48)));
    assert!(!valid_batch(&"k".repeat(49)));
    for bad in [
        "", "../actor", "a/b", "a\\b", "first.v2", "V2", "имя", "a b",
    ] {
        assert!(!valid_batch(bad));
    }
}

#[test]
fn preserve_first_trial_and_concurrent_additions_and_reject_stale_base() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let studio = root.join("voice-studio");
    let work = studio.join("acting/golden");
    let live = studio.join("live");
    let base = "1010101010101010";
    let run = "cccccccccccccccc";
    let first = root.join("voice-pause-trials").join(base);
    let last = root.join("voice-retake-trials").join(run);
    let mut index = b"VSGLOB01".to_vec();
    index.extend([0; 8]);
    index.extend(blake3::hash(&[]).as_bytes());
    let a = take(&live, 100, None)?;
    let kept = take(&first, 200, None)?;
    let old = take(&first, 300, None)?;
    let other = take(&live, 400, None)?;
    let takeover = format!("{:024x}", 1);
    let reply = format!("{:024x}", 3);
    let fixed = take(&work, 500, Some(&takeover))?;
    let added = take(&work, 600, Some(&reply))?;
    fs::write(live.join("global-v1.bin"), index)?;
    let edition = save(&first.join("current.json"), &table(&[&kept, &old]))?;
    let revision = save(&work.join("source/current.json"), &table(&[&a, &old]))?;
    let report = save(
        &work.join("source/report.json"),
        &json!({"run":base,"revision":revision,"rows":[
            {"id":takeover,"status":"blocked","previous":old,"kind":"story","neighbours":[
                {"id":reply,"dubbed":false}
            ]}
        ]}),
    )?;
    save(
        &first.join("trial.json"),
        &json!({
            "version":1,"run":base,"edition":edition,"report":report,"revision":revision
        }),
    )?;
    save(
        &work.join("results.json"),
        &json!({
            "version":1,"base":base,"run":run,"rows":[
                {"id":takeover,"kind":"story","previous":old,"hash":fixed,"status":"ready","speed":1.25,"afterLossMs":0},
                {"id":reply,"kind":"story","previous":null,"hash":added,"status":"ready","speed":1.0,"afterLossMs":0}
            ]
        }),
    )?;
    let op = work.join(format!("routes/{reply}.json"));
    save(&op, &route(3, None))?;
    save(&live.join("current.json"), &table(&[&a, &old, &other]))?;
    build(&root, "golden", Mode::Check)?;
    assert!(!last.try_exists()?);
    build(&root, "golden", Mode::Write(run))?;
    assert!(!root.join("voice-retake-trials/selected.txt").try_exists()?);
    let baked: Table = serde_json::from_slice(&fs::read(last.join("routes.json"))?)?;
    assert_eq!(
        baked
            .entries
            .iter()
            .filter_map(|r| r.take.as_ref())
            .collect::<Vec<_>>(),
        [&kept, &fixed, &other, &added]
    );
    assert!(baked.entries[1].standalone && baked.entries[3].standalone);
    assert!(!baked.entries[0].scene && !baked.entries[2].scene);
    assert_eq!(digest(&first.join("current.json"))?, edition);
    save(&live.join("current.json"), &table(&[&a, &other]))?;
    assert!(build(&root, "golden", Mode::Select(run)).is_err());
    assert!(!root.join("voice-retake-trials/selected.txt").try_exists()?);
    save(&live.join("current.json"), &table(&[&a, &old, &other]))?;
    build(&root, "golden", Mode::Select(run))?;
    assert_eq!(
        fs::read_to_string(root.join("voice-retake-trials/selected.txt"))?,
        run
    );
    assert!(!root.join("voice-pause-trials/selected.txt").try_exists()?);
    let receipt = digest(&last.join("trial.json"))?;
    let marker = digest(&last.join("current.json"))?;
    assert!(build(&root, "golden", Mode::Write(run)).is_err());
    let mut duplicate = route(1, None);
    duplicate.id = reply.clone();
    save(&op, &duplicate)?;
    assert!(build(&root, "golden", Mode::Check).is_err());

    // A second UI batch has its own run and no frozen source. Reuse the
    // first pause trial only while the live edition still matches it.
    let second = "first_edit-2";
    let second_run = "abababababababab";
    let second_work = studio.join("acting").join(second);
    let second_pack = root.join("voice-retake-trials").join(second_run);
    let fix2 = take(&second_work, 700, Some(&takeover))?;
    let radio = take(&second_work, 800, Some(&reply))?;
    save(
        &second_work.join(format!("routes/{reply}.json")),
        &route(3, None),
    )?;
    let binding = second_work.join("session.json");
    save(
        &binding,
        &json!({"base":base,"revision":revision,"run":second_run}),
    )?;
    save(
        &second_work.join("results.json"),
        &json!({
            "version":1,"base":base,"run":second_run,"rows":[
                {"id":takeover,"kind":"story","previous":old,"hash":fix2,"status":"ready","speed":1.1,"afterLossMs":0},
                {"id":reply,"kind":"radio","previous":null,"hash":radio,"status":"ready","speed":1.0,"afterLossMs":0}
            ]
        }),
    )?;
    fs::create_dir_all(studio.join("pause-sync"))?;
    fs::copy(
        work.join("source/report.json"),
        studio.join("pause-sync/report.json"),
    )?;
    assert!(build(&root, second, Mode::Check).is_err());
    save(&live.join("current.json"), &table(&[&a, &old]))?;
    build(&root, second, Mode::Check)?;
    assert!(build(&root, second, Mode::Write(run)).is_err());
    build(&root, second, Mode::Write(second_run))?;
    let second_routes: Table = serde_json::from_slice(&fs::read(second_pack.join("routes.json"))?)?;
    assert!(!second_routes.entries[2].scene && !second_routes.entries[2].standalone);
    assert!(second_pack.join(format!("takes/{fix2}.wav")).is_file());
    assert!(
        !second_pack
            .join(format!("takes/{fixed}.wav"))
            .try_exists()?
    );
    assert_eq!(
        fs::read_to_string(root.join("voice-retake-trials/selected.txt"))?,
        run
    );
    build(&root, second, Mode::Select(second_run))?;
    assert_eq!(
        fs::read_to_string(root.join("voice-retake-trials/selected.txt"))?,
        second_run
    );
    assert_eq!(digest(&last.join("current.json"))?, marker);
    assert_eq!(digest(&last.join("trial.json"))?, receipt);
    assert_eq!(digest(&last.join(format!("takes/{fixed}.wav")))?, fixed);
    assert_eq!(digest(&first.join("current.json"))?, edition);
    save(
        &binding,
        &json!({"base":base,"revision":revision,"run":run}),
    )?;
    assert!(build(&root, second, Mode::Check).is_err());
    save(
        &binding,
        &json!({"base":base,"revision":revision,"run":second_run}),
    )?;
    fs::create_dir(second_work.join("source"))?;
    assert!(build(&root, second, Mode::Check).is_err());
    Ok(())
}
