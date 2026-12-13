use super::*;
const ID: &str = "0123456789abcdef01234567";

fn options(tmp: &Path) -> Options {
    Options {
        root: tmp.join("studio"),
        out: tmp.join("index"),
        cache: tmp.join("test-cache"),
        worker: tmp.join("unused"),
        infer: 0,
        priority: HashSet::new(),
        calibrate: false,
        extra: None,
        reuse: None,
        manifest: None,
    }
}
fn scanner(conf: &Options) -> Scan<'_> {
    Scan {
        conf,
        orig: Index::new(),
        ru: Index::new(),
        stats: Counts::new(),
        missing: vec![],
    }
}
fn signal(n: usize) -> Vec<i16> {
    (0..n)
        .map(|i| if i % 2 == 0 { 8000 } else { -8000 })
        .collect()
}
fn cached(conf: &Options, hash: &str) -> Result<Vec<f32>> {
    fs::create_dir_all(&conf.cache)?;
    let v = vec![1.; DIMENSIONS];
    fs::write(
        conf.cache.join(format!("{hash}.json")),
        serde_json::to_vec(&v)?,
    )?;
    Ok(v)
}

#[test]
fn identity_is_not_a_label() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let conf = options(tmp.path());
    let mut scan = scanner(&conf);
    let wav = tmp.path().join("input.wav");
    for (pcm, why) in [
        (vec![100; 48_000], "excluded_silence"),
        (signal(36_000), "excluded_short_or_quiet"),
    ] {
        audio::write(&wav, &pcm)?;
        scan.wav(ID, wav.clone(), "clip", None, 0)?;
        assert_eq!(scan.stats[why], 1);
    }
    audio::write(&wav, &signal(48_000))?;
    let hash = blake3::hash(&fs::read(&wav)?).to_string();
    cached(&conf, &hash)?;
    scan.wav(ID, wav.clone(), "clip", None, 0)?;
    scan.wav(ID, wav.clone(), "live", Some(&"0".repeat(64)), 0)?;
    assert!(scan.ru.is_empty());
    scan.wav(ID, wav, "live", Some(&hash), 0)?;
    assert_eq!(scan.orig.len(), 1);
    assert_eq!(scan.ru.len(), 1);
    assert!(dot(&scan.orig[ID].vector, &scan.ru[ID].vector) > 0.99999);
    let actors = actors::Gallery::new(tmp.path(), &scan.orig)?;
    assert_eq!(actors.identify(&scan.orig[ID]), (String::new(), 0.));
    let dest = tmp.path().join("index.tsv");
    export(&dest, &scan.orig, &actors)?;
    let tsv = fs::read_to_string(dest)?;
    let fields = tsv.lines().nth(1).unwrap().split('\t').collect::<Vec<_>>();
    assert_eq!(&fields[0..2], &[ID, ""]);
    assert_eq!(fields[3].split(',').count(), DIMENSIONS);
    Ok(())
}

#[test]
fn cross_check_cached_survey() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let conf = options(tmp.path());
    let dir = conf.root.join("chase/jobs/street-test");
    fs::create_dir_all(dir.join("speakers"))?;
    fs::write(
        dir.join("subset.tsv"),
        format!("{ID}\taudio.rpf\t0xa/0xb\tA\n"),
    )?;
    let hash = "a".repeat(64);
    let mut record = json!({"id":ID,"container":"0xb","ms":2200,"active":2040,
        "encoder":ENCODER,"hash":hash,"vector":cached(&conf,&hash)?});
    let p = dir.join("speakers").join(format!("{ID}.json"));
    let check = |row: &Value| -> Result<bool> {
        fs::write(&p, row.to_string())?;
        let mut scan = scanner(&conf);
        catalog::collect(&mut scan, tmp.path())?;
        Ok(scan.orig.contains_key(ID))
    };
    assert!(check(&record)?);
    record["encoder"] = json!("foreign-model");
    assert!(!check(&record)?);
    record["encoder"] = json!(ENCODER);
    record["vector"][0] = json!(-100.);
    assert!(!check(&record)?);
    assert!(unit(vec![0.; DIMENSIONS]).is_err());
    assert!(unit(vec![f32::NAN; DIMENSIONS]).is_err());
    assert!(unit(vec![1.; DIMENSIONS - 1]).is_err());
    Ok(())
}

#[test]
fn extra_never_overrides_an_original_or_treats_an_invalid_format_as_voice() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut conf = options(tmp.path());
    let dir = tmp.path().join("extra");
    conf.extra = Some(dir.clone());
    let clips = conf.root.join("clips").join(ID);
    fs::create_dir_all(&clips)?;
    fs::create_dir_all(&dir)?;
    audio::write(&clips.join("original.wav"), &signal(48_000))?;
    let hash = blake3::hash(&fs::read(clips.join("original.wav"))?).to_string();
    cached(&conf, &hash)?;
    let other = "0123456789abcdef01234568";
    fs::copy(clips.join("original.wav"), dir.join(format!("{other}.wav")))?;
    audio::write(&dir.join(format!("{ID}.wav")), &signal(53_000))?;
    let mut wav = audio::encoded(&signal(48_000))?;
    wav[24..28].copy_from_slice(&16_000u32.to_le_bytes());
    fs::write(dir.join("0123456789abcdef01234569.wav"), wav)?;
    fs::write(dir.join("other.wav"), b"untrusted")?;
    let mut scan = scanner(&conf);
    catalog::collect(&mut scan, tmp.path())?;
    assert_eq!(scan.orig.len(), 2);
    assert_eq!(scan.orig[ID].hash, hash);
    assert_eq!(scan.orig[ID].source, "clip");
    assert_eq!(scan.orig[other].source, "extra");
    assert_eq!(scan.stats["extra_existing"], 1);
    assert_eq!(scan.stats["extra_bad_name"], 1);
    assert_eq!(scan.stats["extra_invalid"], 1);
    let path = tmp.path().join("manifest.tsv");
    conf.manifest = Some(path.clone());
    let list = |h: &str| {
        format!(
            "id\thz\tsamples\twavSamples\tbytes\thash\n{other}\t48000\t48000\t48000\t96044\t{h}\n"
        )
    };
    fs::write(&path, list(&"0".repeat(64)))?;
    let mut scan = scanner(&conf);
    catalog::collect(&mut scan, tmp.path())?;
    assert_eq!(scan.stats["extra_wrong_hash"], 1);
    assert!(!scan.orig.contains_key(other));
    fs::write(&path, list(&hash))?;
    let mut scan = scanner(&conf);
    catalog::collect(&mut scan, tmp.path())?;
    assert_eq!(scan.orig[other].hash, hash);
    Ok(())
}

#[test]
#[ignore = "requires VOICE_PRINTS_OUT with a complete local index"]
fn verify_local_exports() -> Result<()> {
    let dir =
        PathBuf::from(std::env::var_os("VOICE_PRINTS_OUT").context("Укажи VOICE_PRINTS_OUT")?);
    let report: Value = read(&dir.join("speakers-report.json"))?;
    ensure!(report["encoder"] == ENCODER && report["dimensions"] == DIMENSIONS);
    let profiles = report["evaluation"]["profiles"]
        .as_array()
        .context("Нет профилей")?
        .iter()
        .filter_map(|row| row["key"].as_str())
        .collect::<HashSet<_>>();
    let mut extra = HashMap::new();
    let manifest = dir.join("voice-ready.tsv");
    if manifest.is_file() {
        for line in BufReader::new(File::open(manifest)?).lines().skip(1) {
            let line = line?;
            let cols = line.split('\t').collect::<Vec<_>>();
            ensure!(
                cols.len() == 6
                    && extra
                        .insert(cols[0].to_owned(), cols[5].to_owned())
                        .is_none()
            );
        }
    }
    for (name, field, dub) in [
        ("speakers.tsv", "originals", false),
        ("speakers-ru.tsv", "dubs", true),
    ] {
        let bytes = fs::read(dir.join(name))?;
        let mut lines = std::str::from_utf8(&bytes)?.lines();
        ensure!(lines.next() == Some("id\tactor\tconfidence\tembedding\tactive_ms\thash\tsource"));
        let mut ids = HashSet::new();
        let mut assigned = 0;
        let mut origins = BTreeMap::<&str, usize>::new();
        for (i, line) in lines.enumerate() {
            let f = line.split('\t').collect::<Vec<_>>();
            ensure!(
                f.len() == 7 && valid(f[0], 24) && ids.insert(f[0]) && valid(f[5], 64),
                "{name} · {}",
                i + 2
            );
            let score = f[2].parse::<f64>()?;
            let ms = f[4].parse::<usize>()?;
            ensure!((0.0..=1.0).contains(&score) && (MIN_ACTIVE..=30_000).contains(&ms));
            if !f[1].is_empty() {
                ensure!(profiles.contains(f[1]));
                assigned += 1;
            }
            let v = f[3]
                .split(',')
                .map(str::parse::<f32>)
                .collect::<Result<Vec<_>, _>>()?;
            let norm = v.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>();
            ensure!(
                v.len() == DIMENSIONS && (norm - 1.).abs() < 1e-5,
                "Неверный вектор {}",
                f[0]
            );
            ensure!(dub == matches!(f[6], "live" | "live32"));
            if f[6] == "extra" && !extra.is_empty() {
                ensure!(extra.get(f[0]).is_some_and(|h| h == f[5]));
            }
            *origins.entry(f[6]).or_default() += 1;
        }
        ensure!(report[field] == ids.len());
        if !dub {
            ensure!(report["evaluation"]["sources"] == json!(origins));
        }
        eprintln!(
            "{name} · {} · профили {assigned} · {:?} · BLAKE3 {}",
            ids.len(),
            origins,
            blake3::hash(&bytes)
        );
    }
    Ok(())
}
