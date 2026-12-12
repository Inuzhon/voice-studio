use super::*;
use crate::{asr, audio};

fn stretch(root: &Path, c: &Cue, original: &[i16]) -> Result<(Vec<i16>, f64)> {
    let key = c.key();
    let input = audio::read(&root.join(format!("raw/{key}.wav")))?;
    let m = audio::measure(&input);
    ensure!(m.peak > -50., "Пустой дубль");
    let start = m.lead_ms.saturating_sub(15) * 48;
    let end = input.len() - m.tail_ms.saturating_sub(35) * 48;
    ensure!(end > start);
    let mut pcm = input[start..end].to_vec();
    let len = original.len();
    let ratio = pcm.len() as f64 / len as f64;
    if ratio > 1.0 {
        let tmp = tempfile::tempdir_in(root)?;
        let path = tmp.path().join("input.wav");
        audio::write(&path, &pcm)?;
        pcm = audio::convert(
            &path,
            &tmp.path().join("out.wav"),
            &format!("atempo={:.6}", ratio * 1.025),
        )?;
    }
    ensure!(!pcm.is_empty());
    let voiced = audio::measure(&pcm);
    let db = audio::measure(original).rms.clamp(-28., -16.);
    let adjustment = (db - voiced.rms).clamp(-16., 16.).min(-1. - voiced.peak);
    let gain = 10f64.powf(adjustment / 20.);
    pcm.resize(len, 0);
    for (i, s) in pcm.iter_mut().enumerate() {
        let fade = (i.min(len - i - 1) as f64 / 240.).min(1.);
        *s = (f64::from(*s) * gain * fade).round() as i16;
    }
    Ok((pcm, ratio))
}

fn record(root: &Path, channel: &str) -> Result<Route> {
    let route: Route =
        serde_json::from_slice(&bounded(&root.join(format!("{channel}.json")), 8 << 20)?)?;
    ensure!(
        route.skip == 312
            && route
                .packets
                .iter()
                .all(|p| p.frames == 960 && hex(&p.hash, 64))
            && route.samples <= 600 * 48000
    );
    Ok(route)
}

fn generation(path: &Path, data: &[u8]) -> Result<()> {
    if path.try_exists()? {
        ensure!(
            bounded(path, data.len() as u64)? == data,
            "Уже записана другая версия {}",
            path.display()
        );
        Ok(())
    } else {
        atomic(path, data, false)
    }
}

fn audit(st: &Studio, root: &Path, cues: &[Cue]) -> Result<()> {
    let mut report = vec![];
    for c in cues {
        let wav = root.join(format!("clips/{}.wav", c.key()));
        let digest = blake3::hash(&fs::read(&wav)?);
        let cache = root.join("checks").join(format!("{digest}.json"));
        let item = if cache.is_file() {
            serde_json::from_slice::<Value>(&fs::read(cache)?)?
        } else {
            let mut v = json!(c);
            match asr::transcribe(&st.config.root.join("gigaam"), &wav, &c.text) {
                Ok(t) => {
                    v["asr"] = json!(t.text);
                    v["exact"] = json!(t.exact)
                }
                Err(e) => {
                    v["error"] = json!(e.to_string());
                    v["exact"] = json!(false)
                }
            }
            if v["error"].is_null() {
                atomic(&cache, &serde_json::to_vec(&v)?, false)?;
            }
            v
        };
        report.push(item);
    }
    println!(
        "GigaAM: {} из {} дословно",
        report.iter().filter(|v| v["exact"] == true).count(),
        report.len()
    );
    atomic(
        &root.join("audit.json"),
        &serde_json::to_vec_pretty(&report)?,
        true,
    )
}

pub(super) fn mix(st: &Studio, root: &Path, cues: &[Cue], mode: &str) -> Result<()> {
    if mode == "audit" {
        return audit(st, root, cues);
    }
    let dir = st.config.root.join("live");
    for p in [&dir, &dir.join("takes"), root] {
        ensure!(
            p.canonicalize()?
                == p.parent()
                    .unwrap()
                    .canonicalize()?
                    .join(p.file_name().unwrap()),
            "Ссылка вне каталога"
        );
    }
    let (current, rev) = Table::load(&dir)?;
    let path = dir.join("current.json");
    let original = bounded(&path, TABLE_BYTES)?;
    let before = root.join("before.json");
    let after = root.join("published.json");
    if mode == "restore" {
        ensure!(
            original == bounded(&after, TABLE_BYTES)?,
            "После установки таблица изменилась"
        );
        let backup = bounded(&before, TABLE_BYTES)?;
        serde_json::from_slice::<Table>(&backup)?.check()?;
        ensure!(Table::load(&dir)?.1 == rev);
        return atomic(&path, &backup, true);
    }
    let mut routes = current
        .entries
        .into_iter()
        .map(|r| (r.id.clone(), r))
        .collect::<BTreeMap<_, _>>();
    let mut meta = Vec::new();
    let mut report = Vec::new();
    let src = root.join("source");
    let mut blocks = fs::read_to_string(src.join("blocks.tsv"))?;
    if src.join("extra-blocks.tsv").is_file() {
        blocks.push('\n');
        blocks.push_str(&fs::read_to_string(src.join("extra-blocks.tsv"))?);
    }
    let prepared = root.join("prepared");
    fs::create_dir_all(&prepared)?;
    fs::create_dir_all(root.join("clips"))?;
    for (bank, scene, channels) in [
        (
            "intro",
            "fbk_stry000_intro",
            ["0E951D14", "1DEBFBBB", "07748ECF"],
        ),
        (
            "cafe",
            "int_prolo_int",
            ["063F9176", "00258545", "1726B340"],
        ),
        (
            "interview",
            "int_prolo_mcs2_interview_one",
            ["1104A83F", "15087017", "12972B36"],
        ),
        (
            "fail",
            "int_prolo_mcs6_robbery_fail",
            ["119DEC49", "066215D1", "113C2B88"],
        ),
        (
            "back",
            "int_prolo_mcs4_interview",
            ["0205FF14", "03F10318", "0B3A51A8"],
        ),
        ("ext", "int_prolo_ext", ["11CFF5EA", "1213766B", "04309AB0"]),
    ] {
        let group: Vec<_> = cues.iter().filter(|c| c.bank == bank).collect();
        if group.is_empty() {
            continue;
        }
        let base = src.join(scene);
        for (ch, channel) in channels.into_iter().enumerate() {
            let index = record(&base, channel)?;
            let mut pcm = audio::read(&base.join(format!("{channel}.wav")))?;
            ensure!(pcm.len() == index.samples as usize);
            if ch == 0 {
                for c in &group {
                    let dst = pcm
                        .get_mut(c.start * 48..c.end * 48)
                        .context("Реплика за пределами сцены")?;
                    let (take, ratio) = stretch(root, c, dst)?;
                    let mut item = json!(c);
                    item["ratio"] = json!(ratio);
                    item["id"] = json!(c.key());
                    report.push(item);
                    let dest = root.join(format!("clips/{}.wav", c.key()));
                    if !dest.exists() {
                        audio::write(&dest, &take)?;
                    }
                    dst.copy_from_slice(&take);
                }
            } else {
                // Reflections of the English dialogue also reach the two ambience stems.
                let mut mask = vec![0f32; pcm.len()];
                for c in &group {
                    let a = c.start * 48;
                    let b = (c.end + 100) * 48;
                    let lo = a.saturating_sub(2400);
                    let hi = (b + 7200).min(pcm.len());
                    for (k, v) in mask[lo..hi].iter_mut().enumerate() {
                        let i = lo + k;
                        let f = if i < a {
                            1. - (a - i) as f32 / 2400.
                        } else if i >= b {
                            1. - (i - b) as f32 / 7200.
                        } else {
                            1.
                        };
                        *v = v.max(f)
                    }
                }
                for (s, m) in pcm.iter_mut().zip(mask) {
                    *s = (f32::from(*s) * (1. - 0.91 * m)).round() as i16;
                }
            }
            let demo = prepared.join(format!("{channel}.wav"));
            audio::write(&demo, &pcm)?;
            for row in blocks.lines().skip(1).filter(|s| !s.is_empty()) {
                let fields = row.split('\t').collect::<Vec<_>>();
                ensure!(fields.len() >= 12);
                if fields[0] != scene || fields[1] != channel || fields[11] == "-1" {
                    continue;
                }
                let mut first = fields[11].parse::<usize>()?;
                let last = fields[5].parse::<usize>()?;
                ensure!(first + 2 <= last && last <= index.packets.len());
                // A unique pair can start with one final repeated silence packet.
                // A decoder already tracking a run of silence may consume that
                // packet while rejecting a different prefix. Start on the change.
                if first > 0 && index.packets[first].hash == index.packets[first - 1].hash {
                    first += 1;
                }
                ensure!(first + 2 <= last);
                let a = (first * 960).saturating_sub(index.skip as usize);
                let b = (last * 960 - index.skip as usize).min(pcm.len());
                let lines = group
                    .iter()
                    .filter(|c| (c.end + 250) * 48 > a && c.start * 48 < b + 2400)
                    .map(|c| c.text.as_str())
                    .collect::<Vec<_>>();
                if lines.is_empty() {
                    continue;
                }
                let label = format!("{scene}/{channel}/{}", fields[2]);
                let id = blake3::hash(label.as_bytes()).to_string()[..24].to_owned();
                let mut r = Route {
                    id: id.clone(),
                    samples: (b - a) as u32,
                    skip: if first == 0 { index.skip } else { 0 },
                    take: None,
                    packets: index.packets[first..last]
                        .iter()
                        .map(|p| Packet {
                            hash: p.hash.clone(),
                            frames: p.frames,
                        })
                        .collect(),
                };
                r.check()?;
                let output = prepared.join(format!("{id}.wav"));
                audio::write(&output, &pcm[a..b])?;
                let bytes = wav(&output, r.samples)?;
                let hash = blake3::hash(&bytes).to_string();
                r.take = Some(hash.clone());
                let target = dir.join("takes").join(format!("{hash}.wav"));
                if mode == "publish" {
                    generation(&target, &bytes)?;
                }
                if mode == "verify" {
                    ensure!(target.is_file() && bounded(&target, bytes.len() as u64)? == bytes);
                }
                if let Some(old) = routes.get(&id) {
                    ensure!(old.take == r.take, "Есть другая версия {id}");
                }
                meta.push(json!({"id":id,"label":label,"text":lines.join(" "),"hash":hash,"first":first,"last":last}));
                routes.insert(id, r);
            }
        }
    }
    let next = Table {
        version: 1,
        entries: routes.into_values().collect(),
    };
    next.check()?;
    let mut seen = HashSet::new();
    for r in &next.entries {
        if r.packets.len() >= 2 {
            ensure!(
                seen.insert((&r.packets[0].hash, &r.packets[1].hash)),
                "Повтор начальной пары {}",
                r.id
            )
        }
    }
    let bytes = serde_json::to_vec(&next)?;
    ensure!(bytes.len() as u64 <= TABLE_BYTES && report.len() == cues.len() && !meta.is_empty());
    println!(
        "{} реплик, {} блоков, {} маршрутов",
        report.len(),
        meta.len(),
        next.entries.len()
    );
    atomic(
        &root.join("mix.json"),
        &serde_json::to_vec_pretty(&report)?,
        true,
    )?;
    if mode == "verify" {
        ensure!(original == bytes, "Другая таблица");
    }
    if mode == "publish" {
        if original != bytes {
            generation(&before, &original)?;
        }
        generation(&after, &bytes)?;
        atomic(
            &root.join("active.json"),
            &serde_json::to_vec_pretty(&meta)?,
            true,
        )?;
        ensure!(Table::load(&dir)?.1 == rev);
        atomic(&path, &bytes, true)?;
    }
    Ok(())
}
