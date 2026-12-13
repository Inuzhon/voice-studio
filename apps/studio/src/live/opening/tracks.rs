use super::*;
use crate::{asr, audio};

pub(super) fn playback(root: &Path) -> Result<()> {
    let active: Vec<Value> =
        serde_json::from_slice(&bounded(&root.join("active.json"), 16 << 20)?)?;
    let dir = root.parent().context("Нет рабочего каталога")?.join("live");
    let mut pid = None;
    let mut totals = BTreeMap::<String, u64>::new();
    let mut packets = [0u64; 3];
    for name in ["playback.1.jsonl", "playback.jsonl"] {
        let path = dir.join(name);
        if !path.try_exists()? {
            continue;
        }
        let bytes = bounded(&path, 2 << 20)?;
        for line in bytes
            .split_inclusive(|&b| b == b'\n')
            .filter(|l| l.ends_with(b"\n"))
        {
            let Ok(row) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            let Some(process) = row["pid"].as_u64() else {
                continue;
            };
            if pid != Some(process) {
                pid = Some(process);
                totals.clear();
                packets.fill(0);
            }
            for (p, key) in packets.iter_mut().zip(["mono", "dual", "stereo"]) {
                *p = p.saturating_add(row[key].as_u64().unwrap_or_default());
            }
            for item in row["routes"].as_array().into_iter().flatten() {
                let Some(id) = item["id"].as_str().filter(|s| hex(s, 24)) else {
                    continue;
                };
                let total = totals.entry(id.to_owned()).or_default();
                *total = total.saturating_add(item["dub_frames"].as_u64().unwrap_or_default());
            }
        }
    }
    let Some(pid) = pid else {
        println!("Пока нет данных декодера");
        return Ok(());
    };
    println!(
        "Процесс {pid}. Пакеты моно {}, моно в стерео {}, стерео {}. Время подмены до микшера, включая повторы.",
        packets[0], packets[1], packets[2]
    );
    for (id, frames) in totals {
        let label = active
            .iter()
            .find(|r| r["id"] == id)
            .and_then(|r| r["label"].as_str())
            .unwrap_or(&id);
        println!("{label}  {} мс", frames / 48);
    }
    Ok(())
}

// Genuinely quiet gaps are shortened before syllables are sped up. The
// transitions at both ends of a pause stay, and the splice is crossfaded.
fn compact_pauses(pcm: &mut Vec<i16>, target: usize) {
    if pcm.len() <= target {
        return;
    }
    let mut gaps = Vec::new();
    let mut first = 0;
    for (n, window) in pcm.chunks(480).enumerate() {
        if window.iter().any(|s| s.unsigned_abs() > 70) {
            if n > first + 14 {
                gaps.push((first * 480, n * 480));
            }
            first = n + 1;
        }
    }
    for (a, b) in gaps.into_iter().rev() {
        let drop = (b - a - 4800).min(pcm.len() - target);
        if drop == 0 {
            break;
        }
        let mid = (a + b - drop) / 2;
        for i in 0..240 {
            let f = i as i32;
            pcm[mid + i] = ((i32::from(pcm[mid + i]) * (240 - f)
                + i32::from(pcm[mid + i + drop]) * f)
                / 240) as i16;
        }
        pcm.drain(mid + 240..mid + 240 + drop);
    }
}

#[test]
fn shorten_only_the_excess_quiet_time() {
    let mut pcm = [vec![150; 480], vec![0; 14400], vec![-200; 480]].concat();
    compact_pauses(&mut pcm, 9600);
    assert_eq!(pcm.len(), 9600);
    compact_pauses(&mut pcm, 2000);
    assert_eq!(
        pcm,
        [vec![150; 480], vec![0; 4800], vec![-200; 480]].concat()
    );
}

fn stretch(root: &Path, c: &Cue, original: &[i16]) -> Result<(Vec<i16>, f64)> {
    let key = c.recording().key();
    let input = audio::read(&root.join(format!("raw/{key}.wav")))?;
    let input = match c.trim {
        Some((a, b)) => input
            .get(a * 48..b * 48)
            .context("Монтаж за границами исходного дубля")?,
        None => input.as_slice(),
    };
    let m = audio::measure(input);
    ensure!(m.peak > -50., "Пустой дубль");
    let start = m.lead_ms.saturating_sub(15) * 48;
    let end = input.len() - m.tail_ms.saturating_sub(35) * 48;
    ensure!(end > start);
    let mut pcm = input[start..end].to_vec();
    let lead = if hex(&c.bank, 24) {
        let start = audio::measure(original).lead_ms.saturating_sub(20) * 48;
        start.min(original.len().saturating_sub(pcm.len().min(original.len())))
    } else {
        0
    };
    let len = original.len() - lead;
    compact_pauses(&mut pcm, len);
    let ratio = pcm.len() as f64 / len as f64;
    if ratio > 1.0 {
        let tmp = tempfile::tempdir_in(root)?;
        let path = tmp.path().join("input.wav");
        audio::write(&path, &pcm)?;
        pcm = audio::convert(
            &path,
            &tmp.path().join("out.wav"),
            &if ratio > 1.8 {
                let speed = (ratio * 1.025).sqrt();
                format!("atempo={speed:.6},atempo={speed:.6}")
            } else {
                format!("atempo={:.6}", ratio * 1.025)
            },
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
    if lead > 0 {
        pcm.resize(original.len(), 0);
        pcm.rotate_right(lead);
    }
    Ok((pcm, ratio))
}

// Silent Opus frames can be identical across hundreds of unrelated streams.
// An identifiable packet is awaited before starting the dub, while the
// cue's end and the key of the original recording are preserved.
fn onset(index: &Route, c: &Cue, repeats: &HashSet<&str>) -> Result<usize> {
    let start = c.start * 48;
    let skip = index.skip as usize;
    let first = (start + skip) / 960;
    let packet = index
        .packets
        .iter()
        .enumerate()
        .skip(first)
        .find(|(_, p)| !repeats.contains(p.hash.as_str()))
        .context("Нет различимого пакета в конце канала")?
        .0;
    let delay = (packet * 960).saturating_sub(start + skip);
    ensure!(
        delay + 4800 < (c.end - c.start) * 48,
        "Нет места для начала {}",
        c.start
    );
    Ok(delay)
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

pub(super) fn generation(path: &Path, data: &[u8]) -> Result<()> {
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
        let cached = if cache.is_file() {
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
        // A waveform may have been reused at a different time or against
        // corrected text. Only the recognition is cached, never the old verdict.
        let mut item = json!(c);
        item["asr"] = cached["asr"].clone();
        item["error"] = cached["error"].clone();
        item["exact"] = json!(
            cached["asr"]
                .as_str()
                .is_some_and(|s| asr::words(s) == asr::words(&c.text))
        );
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
    let updating = after.is_file() && original == bounded(&after, TABLE_BYTES)?;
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
                let mut unique = HashSet::new();
                let repeats = index
                    .packets
                    .iter()
                    .filter_map(|p| {
                        let hash = p.hash.as_str();
                        (!unique.insert(hash)).then_some(hash)
                    })
                    .collect();
                let source = pcm.clone();
                for c in &group {
                    pcm.get_mut(c.start * 48..c.end * 48)
                        .context("Реплика за пределами сцены")?
                        .fill(0);
                }
                for c in &group {
                    let mut clip = source
                        .get(c.start * 48..c.end * 48)
                        .context("Реплика за пределами сцены")?
                        .to_vec();
                    let dst = clip.get_mut(..).context("Реплика за пределами сцены")?;
                    let delay = onset(&index, c, &repeats)?;
                    let (take, ratio) = stretch(root, c, &dst[delay..])?;
                    dst[..delay].fill(0);
                    dst[delay..].copy_from_slice(&take);
                    // A reset inside repeated silence cannot reconstruct dither
                    // from the take. Only entire near-silent windows are removed.
                    let start = c.start * 48 + index.skip as usize;
                    let mut pos = 0;
                    while pos < dst.len() {
                        let packet = (start + pos) / 960;
                        let end = ((packet + 1) * 960 - start).min(dst.len());
                        let window = &mut dst[pos..end];
                        if repeats.contains(index.packets[packet].hash.as_str())
                            && window.iter().all(|s| s.unsigned_abs() <= 3)
                        {
                            window.fill(0);
                        }
                        pos = end;
                    }
                    let mut item = json!(c);
                    item["delay_samples"] = json!(delay);
                    item["ratio"] = json!(ratio);
                    item["id"] = json!(c.key());
                    report.push(item);
                    let dest = root.join(format!("clips/{}.wav", c.key()));
                    if !dest.exists() || audio::read(&dest)? != dst {
                        audio::write(&dest, dst)?;
                    }
                    for (sample, voice) in pcm[c.start * 48..c.end * 48].iter_mut().zip(dst) {
                        *sample = sample.saturating_add(*voice);
                    }
                }
            } else {
                // Reflections of the English dialogue also reach the two ambience stems.
                let mut mask = vec![0f32; pcm.len()];
                let mut speech = vec![0i16; pcm.len()];
                for c in &group {
                    let a = c.start * 48;
                    let clip = audio::read(&root.join(format!("clips/{}.wav", c.key())))?;
                    for (sample, voice) in speech[a..c.end * 48].iter_mut().zip(clip) {
                        *sample = sample.saturating_add(voice);
                    }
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
                // A quiet centre feed stays in a stereo fold-down. The old
                // reflections are replaced with a short, low-passed copy of the take.
                // Speech is not written into unidentifiable silent pages.
                let delay = if ch == 1 { 17 * 48 } else { 23 * 48 };
                let mut reflected = 0f32;
                let mut seen = HashSet::new();
                let repeated: HashSet<_> = index
                    .packets
                    .iter()
                    .filter_map(|p| {
                        let hash = p.hash.as_str();
                        (!seen.insert(hash)).then_some(hash)
                    })
                    .collect();
                let keyed: Vec<_> = index
                    .packets
                    .iter()
                    .map(|p| !repeated.contains(p.hash.as_str()))
                    .collect();
                for (i, (s, m)) in pcm.iter_mut().zip(mask).enumerate() {
                    let time = i + index.skip as usize;
                    let block = time / 960;
                    let j = time % 960;
                    let old = speech
                        .get(i.wrapping_sub(delay))
                        .copied()
                        .unwrap_or_default();
                    reflected += 0.34 * (f32::from(old) - reflected);
                    if m == 0. || !keyed[block] {
                        continue;
                    }
                    let mut edge = 240;
                    if block == 0 || !keyed[block - 1] {
                        edge = edge.min(j);
                    }
                    if !keyed.get(block + 1).copied().unwrap_or_default() {
                        edge = edge.min(959 - j);
                    }
                    let ru =
                        (0.25 * f32::from(speech[i]) + 0.065 * reflected) * (edge as f32 / 240.);
                    *s = (f32::from(*s) * (1. - m) + m * ru).round() as i16;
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
                // packet while rejecting a different prefix. The line starts on the change.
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
                    scene: true,
                    standalone: false,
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
                    ensure!(updating || old.take == r.take, "Есть другая версия {id}");
                }
                meta.push(json!({"id":id,"label":label,"text":lines.join(" "),"hash":hash,"first":first,"last":last}));
                routes.insert(id, r);
            }
        }
    }
    // A cutscene can hand off to a standalone dialogue immediately.
    // The studio's checked index is reused, never a path from the cue sheet.
    let mut solo = BTreeMap::new();
    let mut baseline = None;
    for c in cues.iter().filter(|c| hex(&c.bank, 24)) {
        let mut r = index(st, &c.bank)?;
        let original = audio::read(
            &st.config
                .root
                .join("clips")
                .join(&c.bank)
                .join("original.wav"),
        )?;
        ensure!(original.len() == r.samples as usize);
        let (take, ratio) = stretch(root, c, &original)?;
        let path = root.join(format!("clips/{}.wav", c.key()));
        audio::write(&path, &take)?;
        let bytes = wav(&path, r.samples)?;
        let hash = blake3::hash(&bytes).to_string();
        let target = dir.join("takes").join(format!("{hash}.wav"));
        let previous = routes.get(&r.id).and_then(|old| old.take.as_deref());
        let inherited = if updating && previous.is_some() && previous != Some(&hash) {
            if baseline.is_none() {
                let backup: Table = serde_json::from_slice(&bounded(&before, TABLE_BYTES)?)?;
                baseline = Some(
                    backup
                        .entries
                        .into_iter()
                        .map(|r| (r.id, r.take))
                        .collect::<BTreeMap<_, _>>(),
                );
            }
            baseline
                .as_ref()
                .and_then(|b| b.get(&r.id))
                .and_then(|take| take.as_deref())
                == previous
                || library::published_solo(st)?
                    .get(&r.id)
                    .is_some_and(|v| v["live"].as_str() == previous)
        } else {
            false
        };
        ensure!(
            inherited || previous.is_none() || previous == Some(&hash),
            "Есть другой дубль {}",
            r.id
        );
        if mode == "publish" {
            generation(&target, &bytes)?;
        }
        if mode == "verify" {
            ensure!(bounded(&target, bytes.len() as u64)? == bytes);
        }
        r.take = Some(hash.clone());
        routes.insert(r.id.clone(), r);
        let mut item = json!(c);
        item["ratio"] = json!(ratio);
        item["id"] = json!(c.key());
        item["live"] = json!(hash);
        ensure!(
            solo.insert(c.bank.clone(), item.clone()).is_none(),
            "Повтор реплики"
        );
        report.push(item);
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
        generation(
            &root.join(format!("solo-{}.json", blake3::hash(&bytes))),
            &serde_json::to_vec_pretty(&solo)?,
        )?;
        if updating && original != bytes {
            let saved = root.join(format!("published-{}.json", blake3::hash(&original)));
            generation(&saved, &original)?;
            ensure!(Table::load(&dir)?.1 == rev);
            atomic(&after, &bytes, true)?;
        } else if original != bytes {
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
