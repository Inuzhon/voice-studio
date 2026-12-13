use super::*;
use std::collections::BTreeSet;

#[derive(Deserialize)]
struct PacketTable {
    entries: Vec<Route>,
}
#[derive(Deserialize)]
struct Route {
    id: String,
    take: Option<String>,
    #[serde(default)]
    scene: bool,
    #[serde(default)]
    standalone: bool,
}

pub(super) fn files(path: &Path) -> Result<Vec<PathBuf>> {
    if !path.try_exists()? {
        return Ok(vec![]);
    }
    let mut found = vec![];
    for file in fs::read_dir(path)? {
        let file = file?;
        if !file.file_type()?.is_symlink() {
            found.push(file.path());
        }
    }
    found.sort();
    Ok(found)
}

pub(super) fn name(p: &Path) -> &str {
    p.file_name().and_then(|v| v.to_str()).unwrap_or_default()
}

#[derive(Default)]
struct Known {
    radio: HashSet<String>,
    police: HashSet<String>,
    repeat: HashSet<String>,
    source: HashMap<String, String>,
}

impl Known {
    fn classify(&mut self, path: &Path, police: bool) -> Result<()> {
        if !path.is_file() {
            return Ok(());
        }
        for line in BufReader::new(File::open(path)?).lines() {
            let line = line?;
            let mut fields = line.split('\t');
            let id = fields.next().unwrap_or_default();
            if !valid(id, 24) {
                continue;
            }
            let selector = fields.nth(1).unwrap_or_default();
            if selector.starts_with("0xd22595cd38f2e2ed/")
                || selector.starts_with("0x8d69c701181f6777/")
            {
                self.radio.insert(id.to_owned());
                self.police.insert(id.to_owned());
            } else if police {
                self.police.insert(id.to_owned());
            }
            self.source.insert(id.to_owned(), selector.to_owned());
        }
        Ok(())
    }
    fn transcripts(&mut self, root: &Path) -> Result<()> {
        let file = root.join("chase/transcripts.jsonl");
        if !file.is_file() {
            return Ok(());
        }
        let mut words = HashMap::new();
        for line in BufReader::new(File::open(file)?).lines() {
            let Ok((id, text)) = serde_json::from_str::<(String, String)>(&line?) else {
                continue;
            };
            if !valid(&id, 24) {
                continue;
            }
            let key: String = text
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect();
            if key.len() < 5 {
                continue;
            }
            if let Some(first) = words.insert(key, id.clone())
                && first != id
            {
                self.repeat.extend([id, first]);
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Cache {
    hash: String,
    vector: Vec<f32>,
    ms: usize,
    active: Option<usize>,
    encoder: Option<String>,
    id: Option<String>,
    container: Option<String>,
}

// The street survey discards its temporary WAV. Require two independently
// stored records to agree on encoder, hash and vector before reusing a print.
fn verify_cache(scan: &mut Scan<'_>, id: &str, record: Cache, survey: bool) -> Result<()> {
    let ms = record.active.unwrap_or(record.ms);
    if !(MIN_ACTIVE..=30_000).contains(&ms) {
        scan.count("cache_short");
        return Ok(());
    }
    if survey {
        ensure!(
            record.id.as_deref() == Some(id)
                && record.encoder.as_deref() == Some(ENCODER)
                && record.active.is_some()
                && ms <= record.ms
        );
    }
    let vector = scan
        .conf
        .cached(&record.hash)
        .context("Нет парного слепка")?;
    ensure!(dot(&vector, &unit(record.vector)?) > 0.99999);
    scan.orig.insert(
        id.to_owned(),
        Print {
            hash: record.hash,
            ms,
            vector,
            source: if survey { "survey" } else { "gallery" },
        },
    );
    scan.count(if survey {
        "survey_verified"
    } else {
        "gallery_verified"
    });
    Ok(())
}

fn restore(
    scan: &mut Scan<'_>,
    jobs: &[PathBuf],
    seen: &BTreeSet<String>,
    known: &Known,
) -> Result<()> {
    for job in jobs {
        for p in files(&job.join("speakers"))? {
            let Some(id) = name(&p).strip_suffix(".json").filter(|s| valid(s, 24)) else {
                continue;
            };
            if seen.contains(id) || scan.orig.contains_key(id) {
                continue;
            }
            let Ok(record) = read::<Cache>(&p) else {
                scan.count("cache_invalid");
                continue;
            };
            if !known
                .source
                .get(id)
                .is_some_and(|s| s.split_once('/').map(|x| x.1) == record.container.as_deref())
                || verify_cache(scan, id, record, true).is_err()
            {
                scan.count("cache_invalid");
            }
        }
    }
    for p in files(&scan.conf.root.join("voice-gallery").join(ENCODER))? {
        let Some(prefix) = name(&p).strip_suffix(".json").filter(|s| valid(s, 2)) else {
            continue;
        };
        for (id, record) in read::<BTreeMap<String, Cache>>(&p)? {
            if seen.contains(&id) || scan.orig.contains_key(&id) {
                continue;
            }
            if !(valid(&id, 24) && id.starts_with(prefix))
                || verify_cache(scan, &id, record, false).is_err()
            {
                scan.count("cache_invalid");
            }
        }
    }
    Ok(())
}

pub(super) fn collect(scan: &mut Scan<'_>, scratch: &Path) -> Result<()> {
    let root = &scan.conf.root;
    let mut found = BTreeMap::<String, (PathBuf, &str)>::new();
    let mut known = Known::default();
    let mut ids = HashSet::new();
    if scan.conf.calibrate {
        for path in files(&root.join("profiles"))? {
            if name(&path)
                .strip_suffix(".json")
                .is_some_and(|s| valid(s, 32))
            {
                let p: Value = read(&path)?;
                for sample in p["samples"].as_array().into_iter().flatten() {
                    if let Some(id) = sample["line"].as_str() {
                        ids.insert(id.to_owned());
                    }
                }
            }
        }
        for job in files(&root.join("chase/jobs"))? {
            let path = job.join("selection.json");
            if path.exists() {
                let p: Value = read(&path)?;
                for row in p["rows"].as_array().into_iter().flatten() {
                    if let Some(id) = row["id"].as_str() {
                        ids.insert(id.to_owned());
                    }
                }
            }
        }
    }
    known.transcripts(root)?;
    known.classify(&root.join("chase/discovered.tsv"), false)?;
    for dir in files(&root.join("clips"))? {
        let id = name(&dir);
        let path = dir.join("original.wav");
        if valid(id, 24) && (!scan.conf.calibrate || ids.contains(id)) && path.is_file() {
            found.insert(id.to_owned(), (path, "clip"));
        }
    }
    for run in files(&root.join("pause-sync"))? {
        if !valid(name(&run), 16) {
            continue;
        }
        for dir in files(&run)? {
            let id = name(&dir);
            let path = dir.join("original.wav");
            if valid(id, 24) && path.is_file() {
                found.entry(id.to_owned()).or_insert((path, "pause"));
            }
        }
    }
    let jobs = files(&root.join("chase/jobs"))?;
    for job in &jobs {
        let police = job.join("selection.json").exists() && !name(job).starts_with("street-");
        known.classify(&job.join("subset.tsv"), police)?;
        for p in files(&job.join("wav"))? {
            let Some(stem) = name(&p).strip_suffix(".wav") else {
                continue;
            };
            let id = stem.strip_suffix(".radio").unwrap_or(stem);
            if !valid(id, 24) || known.radio.contains(id) != (id != stem) {
                continue;
            }
            found.insert(id.to_owned(), (p, if police { "police" } else { "street" }));
        }
    }
    let live = root.join("live/current.json");
    let mut takes = BTreeMap::new();
    let mut seen = BTreeSet::new();
    if !scan.conf.calibrate && live.is_file() {
        let table: PacketTable = read(&live)?;
        for r in table.entries {
            ensure!(valid(&r.id, 24));
            if r.scene && !r.standalone {
                found.remove(&r.id);
                seen.insert(r.id);
                scan.count("excluded_mix");
            } else if let Some(take) = r.take {
                ensure!(valid(&take, 64));
                takes.insert(r.id, take);
            }
        }
    }
    let priority = |id: &str| {
        if known.police.contains(id) {
            0
        } else if scan.conf.priority.contains(id) {
            1
        } else if known.repeat.contains(id) {
            2
        } else {
            4
        }
    };
    if scan.conf.calibrate {
        found.retain(|id, _| ids.contains(id) || known.police.contains(id));
    }
    let mut candidates = found.into_iter().collect::<Vec<_>>();
    candidates.sort_by_key(|(id, _)| priority(id));
    for (id, (mut p, mut src)) in candidates {
        seen.insert(id.clone());
        if known.radio.contains(&id) {
            if !name(&p).ends_with(".radio.wav") {
                let out = scratch.join(format!("{id}.radio.wav"));
                audio::convert(&p, &out, "asetrate=32000,aresample=48000")?;
                p = out;
            }
            src = "police32";
        } else if known.police.contains(&id) {
            src = "police";
        }
        if scan.wav(&id, p, src, None, priority(&id)).is_err() {
            scan.count("invalid_original");
        }
    }
    if scan.conf.calibrate {
        return Ok(());
    }
    restore(scan, &jobs, &seen, &known)?;
    if let Some(dir) = &scan.conf.extra {
        let mut verified = HashMap::new();
        if let Some(manifest) = &scan.conf.manifest {
            let mut rows = BufReader::new(File::open(manifest)?).lines();
            ensure!(
                rows.next().context("Пустой манифест")??
                    == "id\thz\tsamples\twavSamples\tbytes\thash"
            );
            for row in rows {
                let row = row?;
                let f = row.split('\t').collect::<Vec<_>>();
                ensure!(
                    f.len() == 6
                        && valid(f[0], 24)
                        && valid(f[5], 64)
                        && verified.insert(f[0].to_owned(), f[5].to_owned()).is_none(),
                    "Неверный манифест оригиналов"
                );
            }
        }
        for path in files(dir)? {
            let Some(id) = name(&path).strip_suffix(".wav") else {
                continue;
            };
            if !(path.is_file() && valid(id, 24)) {
                scan.count("extra_bad_name");
                continue;
            }
            let expected = verified.remove(id);
            if scan.conf.manifest.is_some() && expected.is_none() {
                scan.count("extra_unlisted");
                continue;
            }
            if seen.contains(id) || scan.orig.contains_key(id) {
                scan.count("extra_existing");
                continue;
            }
            let id = id.to_owned();
            scan.count("extra_candidates");
            let accepted = scan.orig.len() + scan.missing.len();
            if scan
                .wav(&id, path, "extra", expected.as_deref(), 1)
                .is_err()
            {
                scan.count("extra_invalid");
            } else if scan.orig.len() + scan.missing.len() == accepted {
                scan.count("extra_filtered");
            }
        }
        ensure!(verified.is_empty(), "Отсутствуют оригиналы из манифеста");
    }
    for (id, hash) in takes {
        let mut path = root.join("live/takes").join(format!("{hash}.wav"));
        let mut source = "live";
        let mut expected = hash;
        if known.radio.contains(&id) && path.is_file() {
            ensure!(blake3::hash(&fs::read(&path)?).to_string() == expected);
            let out = scratch.join(format!("{id}.ru.wav"));
            audio::convert(&path, &out, "asetrate=32000,aresample=48000")?;
            expected = blake3::hash(&fs::read(&out)?).to_string();
            path = out;
            source = "live32";
        }
        let order = if known.police.contains(&id) { 3 } else { 5 };
        if scan.wav(&id, path, source, Some(&expected), order).is_err() {
            scan.count("invalid_dub");
        }
    }
    Ok(())
}
