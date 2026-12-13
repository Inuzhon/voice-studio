//! Offline alignment for scripted Opus with suppressed silent packets.
//! Leave the game clock intact. Only rearrange words at quiet boundaries,
//! then decode the result again before allowing publication.
use super::*;
use std::ops::Range;
use voice_analysis::delivery;
use voice_core::audio;
use voice_live::{Route, Table};
use voice_speech::asr;

type Span = Range<usize>;
const MS: usize = 48;
fn rms(s: &[i16]) -> f64 {
    (s.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>() / s.len().max(1) as f64).sqrt()
}

pub(super) fn repeats(route: &Route) -> Vec<Span> {
    let mut pos = 0usize;
    let len = route.samples as usize;
    let mut out = vec![];
    let mut packets = route.packets.as_slice();
    while let Some(p) = packets.first() {
        let n = packets
            .iter()
            .take_while(|x| x.hash == p.hash && x.frames == p.frames)
            .count();
        let a = pos.saturating_sub(route.skip as usize).min(len);
        pos += p.frames as usize * n;
        let b = pos.saturating_sub(route.skip as usize).min(len);
        if n >= 3 && b - a >= 60 * MS {
            out.push(a..b);
        }
        packets = &packets[n..];
    }
    out
}

pub(super) fn silence(route: &Route, original: &[i16]) -> Vec<Span> {
    repeats(route)
        .into_iter()
        .filter(|s| s.end <= original.len() && rms(&original[s.clone()]) < 80.)
        .collect()
}

pub(super) fn windows(route: &Route, original: &[i16]) -> Vec<Span> {
    let mut start = 0;
    let mut out = vec![];
    for gap in silence(route, original) {
        if gap.start > start + 100 * MS {
            out.push(start..gap.start);
        }
        start = gap.end;
    }
    if original.len() > start + 100 * MS {
        out.push(start..original.len());
    }
    out
}

fn trim(pcm: &[i16], a: usize, b: usize) -> Span {
    let sl = &pcm[a..b];
    // Ignore isolated clicks in the MP3 padding. Keep some room around
    // unvoiced consonants for the short crossfade in render().
    let frame = 2 * MS;
    let Some(left) = sl.chunks(frame).position(|s| rms(s) >= 60.) else {
        return a..a;
    };
    let right = sl.chunks(frame).rposition(|s| rms(s) >= 60.).unwrap();
    a + (left * frame).saturating_sub(7 * MS)..a + ((right + 1) * frame + 9 * MS).min(sl.len())
}

// A long generated breath can use up both speech windows. Shorten only
// quiet interiors, keeping 40 ms on both sides and remapping word times.
pub(super) fn compact(input: &[i16], words: &mut [asr::Word]) -> Vec<i16> {
    let mut pcm = Vec::with_capacity(input.len());
    let mut cuts = vec![];
    let mut at = 0;
    let step = MS * 5;
    while at < input.len() {
        let start = at;
        while at + step <= input.len() && rms(&input[at..at + step]) < 92. {
            at += step;
        }
        if at - start >= 120 * MS {
            let a = start + 40 * MS;
            let b = at - 40 * MS;
            pcm.extend_from_slice(&input[start..a]);
            pcm.extend_from_slice(&input[b..at]);
            cuts.push(a..b);
        } else {
            pcm.extend_from_slice(&input[start..at]);
        }
        let next = (at + step).min(input.len());
        pcm.extend_from_slice(&input[at..next]);
        at = next;
    }
    for w in words {
        for t in [&mut w.start, &mut w.end] {
            let pos = (*t * 48000.) as usize;
            *t -= cuts
                .iter()
                .map(|s| pos.saturating_sub(s.start).min(s.len()))
                .sum::<usize>() as f64
                / 48000.;
        }
    }
    pcm
}

// ASR word boundaries can be off by a consonant. A short energy minimum
// often falls inside a stop such as "т". Prefer a whole quiet interval
// between words. Do not invent a split in continuous speech.
fn word_cuts(pcm: &[i16], words: &[asr::Word]) -> Vec<usize> {
    let step = 2 * MS;
    let mut gaps = vec![];
    let mut start = 0;
    for (i, frame) in pcm.chunks(step).enumerate() {
        if rms(frame) < 112. {
            continue;
        }
        let end = i * step;
        if start > 0 && end - start >= 32 * MS {
            gaps.push(start..end);
        }
        start = end + frame.len();
    }
    let mut cuts = vec![0];
    for pair in words.windows(2) {
        let mid = ((pair[0].end + pair[1].start) * 24000.) as usize;
        let best = gaps
            .iter()
            .map(|gap| (gap.start + gap.len() / 2, gap.len()))
            .filter(|&(at, len)| {
                at > cuts[cuts.len() - 1] + 70 * MS
                    && at.abs_diff(mid) <= if len >= 60 * MS { 225 * MS } else { 100 * MS }
            })
            .min_by_key(|&(at, len)| at.abs_diff(mid) + 4 * (80 * MS).saturating_sub(len));
        if let Some((at, _)) = best {
            cuts.push(at);
        }
    }
    cuts.push(pcm.len());
    cuts
}

pub(super) fn plan(
    pcm: &[i16],
    words: &[asr::Word],
    slots: &[Span],
    max: f64,
) -> Option<Vec<(Span, Span)>> {
    let cuts = word_cuts(pcm, words);
    fit_cuts(pcm, &cuts, slots, max)
}

pub(super) fn fit_cuts(
    pcm: &[i16],
    cuts: &[usize],
    slots: &[Span],
    max: f64,
) -> Option<Vec<(Span, Span)>> {
    if cuts.len() < 2 || cuts.len() > 192 || slots.len() > 128 {
        return None;
    }
    let mut states = vec![(f64::INFINITY, vec![]); cuts.len()];
    states[0].0 = 0.;
    for slot in slots {
        let mut next = states.clone();
        for path in &mut next {
            // It is especially audible when the actor waits several seconds
            // before starting. Prefer using the opening slot when possible.
            let delay = if path.1.is_empty() { 1.5 } else { 0. };
            path.0 += 0.7 + delay + slot.len() as f64 / 48000.;
        }
        for (i, (cost, path)) in states.iter().enumerate().filter(|(_, p)| p.0.is_finite()) {
            for j in i + 1..cuts.len() {
                let src = trim(pcm, cuts[i], cuts[j]);
                if src.len() < 80 * MS {
                    continue;
                }
                let ratio = src.len() as f64 / (slot.len() - 8 * MS) as f64;
                if ratio > max {
                    break;
                }
                let candidate = cost
                    + if ratio > 1. {
                        30. * (ratio - 1.).powi(2)
                    } else {
                        (1. - ratio).powi(2)
                    };
                if candidate < next[j].0 {
                    next[j] = (candidate, path.clone());
                    next[j].1.push((src, slot.clone()));
                }
            }
        }
        states = next;
    }
    let (cost, path) = states.pop()?;
    cost.is_finite().then_some(path)
}

// The editor may mark exact source ranges for particularly short lines.
// Require the original order, a fixed number of windows and the same
// speed ceiling as the automatic alignment. [0, 0] leaves a slot silent.
pub(super) fn manual(
    ranges: &[[usize; 2]],
    samples: usize,
    slots: &[Span],
    max: f64,
) -> Result<Vec<(Span, Span)>> {
    ensure!(ranges.len() == slots.len(), "Проверь число окон");
    let mut parts = vec![];
    let mut end = 0;
    for (&[a, b], slot) in ranges.iter().zip(slots) {
        if [a, b] == [0, 0] {
            continue;
        }
        ensure!(end <= a && a < b && b <= samples / MS, "Границы фрагмента");
        let src = a * MS..b * MS;
        ensure!(
            src.len() >= 80 * MS && src.len() as f64 <= max * slot.len() as f64,
            "Фрагмент не помещается в окно"
        );
        end = b;
        parts.push((src, slot.clone()));
    }
    ensure!(!parts.is_empty(), "Пустой монтаж");
    Ok(parts)
}

pub(super) fn render(
    dir: &Path,
    pcm: &[i16],
    plan: Vec<(Span, Span)>,
    max: f64,
) -> Result<Option<(Vec<i16>, f64)>> {
    let mut out = vec![0; pcm.len()];
    let mut peak = 1f64;
    let tmp = tempfile::tempdir_in(dir)?;
    for (i, (src, dst)) in plan.iter().enumerate() {
        let mut buf = pcm[src.clone()].to_vec();
        if buf.len() > dst.len() - 10 * MS {
            let ratio = (buf.len() as f64 / (dst.len() - 18 * MS) as f64).min(max);
            peak = peak.max(ratio);
            let input = tmp.path().join(format!("{i}.wav"));
            audio::write(&input, &buf)?;
            buf = audio::convert(
                &input,
                &tmp.path().join(format!("{i}-tempo.wav")),
                &format!("atempo={ratio:.7}"),
            )?;
        }
        if buf.len() > dst.len() {
            return Ok(None);
        }
        let at = dst.start + (dst.len() - buf.len()).min(100 * MS) / 2;
        let n = buf.len();
        for (j, &v) in buf.iter().enumerate() {
            let fade = j.min(n - 1 - j).min(144);
            out[at + j] = (i32::from(v) * fade as i32 / 144) as i16;
        }
    }
    Ok(Some((out, peak)))
}

pub(super) fn run(st: &Studio, dir: &Path, prefix: &str) -> Result<()> {
    ensure!(!prefix.is_empty() && prefix.bytes().all(|c| c.is_ascii_uppercase() || c == b'_'));
    let root = &st.config.root;
    let folder = dir.join("timing");
    fs::create_dir_all(&folder)?;
    ensure!(
        !folder.join("backup/revision.json").try_exists()?,
        "Монтаж уже опубликован. Для другой версии создай отдельную подборку"
    );
    let pack = dir.join("pack");
    let report: Value = serde_json::from_slice(&fs::read(pack.join("report.json"))?)?;
    let (book, _) = Table::load(&root.join("live"))?;
    let routes: BTreeMap<_, _> = book.entries.iter().map(|r| (r.id.as_str(), r)).collect();
    let report_path = folder.join(format!("{prefix}.json"));
    let resume: Vec<Value> = if report_path.try_exists()? {
        serde_json::from_slice(&voice_live::bounded(&report_path, 16 << 20)?)?
    } else {
        vec![]
    };
    let cue_file = folder.join("edits.json");
    let cues: BTreeMap<String, Vec<[usize; 2]>> = if cue_file.try_exists()? {
        serde_json::from_slice(&voice_live::bounded(&cue_file, 1 << 20)?)?
    } else {
        BTreeMap::new()
    };
    let mut stats = vec![];
    for v in report["lines"].as_array().context("Нет отчёта")? {
        let label = crate::arg(v, "label")?;
        if !label.starts_with(prefix) || v["accepted"] != true || v["kind"] != "story" {
            continue;
        }
        let id = crate::arg(v, "id")?;
        let Some(&route) = routes.get(id) else {
            continue;
        };
        let hash = crate::arg(v, "hash")?;
        if route.take.as_deref() != Some(hash)
            || !voice_live::hex(hash, 64)
            || route.samples > 30 * 48000
        {
            continue;
        }
        let original = audio::read(&pack.join(format!("originals/{id}.wav")))?;
        ensure!(original.len() == route.samples as usize);
        let slots = windows(route, &original);
        if slots.is_empty() || slots.iter().map(Span::len).sum::<usize>() == original.len() {
            continue;
        }
        let wav = pack.join(format!("takes/{hash}.wav"));
        ensure!(blake3::hash(&voice_live::wav(&wav, route.samples)?).to_string() == hash);
        let pcm = audio::read(&wav)?;
        let mut lost = pcm.clone();
        for s in &slots {
            lost[s.clone()].fill(0);
        }
        let energy = lost.chunks(20 * MS).filter(|x| rms(x) > 300.).count() * 20;
        if energy < 40 {
            continue;
        }
        let text = crate::arg(v, "text")?;
        if !cues.contains_key(label)
            && let Some(previous) = resume
                .iter()
                .find(|r| r["ok"] == true && r["id"] == id && r["previous"] == hash)
        {
            let path = folder.join(format!("{id}.wav"));
            if path.try_exists()?
                && previous["hash"]
                    == blake3::hash(&voice_live::wav(&path, route.samples)?).to_string()
            {
                stats.push(previous.clone());
                continue;
            }
        }
        let model = root.join("gigaam");
        let mut before = asr::transcribe(&model, &wav, text)?;
        let speed = v["tempo"].as_f64().context("Нет темпа")?.max(1.);
        let max = (1.25 / speed).max(1.);
        let mut row = json!({"id":id,"label":label,"previous":hash,"loss_ms":energy,"text":text,"before":before.text,"windows":slots,"ok":false});
        let mut src = compact(&pcm, &mut before.words);
        src.resize(pcm.len(), 0);
        let selection = if let Some(edits) = cues.get(label) {
            ensure!(
                edits.len() == slots.len() && edits.windows(2).all(|p| p[0][1] <= p[1][0]),
                "Проверь монтаж"
            );
            src = pcm.clone();
            let mut pieces = vec![];
            for (&[a, b], dst) in edits.iter().zip(&slots) {
                if a == b {
                    continue;
                }
                ensure!(
                    a < b
                        && b <= src.len() / MS
                        && (b - a) as f64 * MS as f64 <= dst.len() as f64 * max,
                    "Проверь длину отрезка {label}"
                );
                pieces.push((a * MS..b * MS, dst.clone()));
            }
            ensure!(!pieces.is_empty(), "Нет отрезков");
            Some(pieces)
        } else {
            plan(&src, &before.words, &slots, max)
        };
        if let Some(p) = selection
            && let Some((out, rate)) = render(&folder, &src, p, max)?
        {
            let path = folder.join(format!("{id}.wav"));
            audio::write(&path, &out)?;
            let after = asr::transcribe(&model, &path, text)?;
            let score = delivery::word_match(text, &after.text);
            let same = asr::words(&before.text) == asr::words(&after.text);
            row["ok"] =
                json!((same || after.exact) && score >= 0.85 && audio::measure(&out).peak <= -0.5);
            row["after"] = json!(after.text);
            row["speed"] = json!(rate * speed);
            row["hash"] = json!(blake3::hash(&fs::read(path)?).to_string());
        }
        println!("{label} {energy} ms {}", row["ok"]);
        stats.push(row);
    }
    save(&report_path, &stats)
}

pub(super) fn publish(st: &Studio, dir: &Path, prefix: &str, activate: bool) -> Result<()> {
    ensure!(!prefix.is_empty() && prefix.bytes().all(|c| c.is_ascii_uppercase() || c == b'_'));
    let live = super::police_pack::live_path(st)?;
    let (mut table, rev) = Table::load(&live)?;
    let folder = dir.join("timing");
    let list: Vec<Value> = serde_json::from_slice(&voice_live::bounded(
        &folder.join(format!("{prefix}.json")),
        16 << 20,
    )?)?;
    let rows: BTreeMap<_, _> = list
        .iter()
        .filter(|v| v["ok"] == true)
        .map(|v| Ok((crate::arg(v, "id")?, v)))
        .collect::<Result<_>>()?;
    ensure!(
        rows.len() == list.iter().filter(|v| v["ok"] == true).count(),
        "Две версии одной реплики"
    );
    let mut count = 0;
    let mut risk = 0;
    for route in &mut table.entries {
        let Some(v) = rows.get(route.id.as_str()) else {
            continue;
        };
        let key = crate::arg(v, "hash")?;
        ensure!(
            voice_live::hex(key, 64)
                && route.take.as_deref() == Some(crate::arg(v, "previous")?)
                && !route.scene_track(),
            "Дубль изменился"
        );
        ensure!(
            crate::arg(v, "label")?.starts_with(prefix)
                && v["speed"]
                    .as_f64()
                    .is_some_and(|x| (1.0..=1.250001).contains(&x))
        );
        let file = folder.join(format!("{}.wav", route.id));
        let data = voice_live::wav(&file, route.samples)?;
        ensure!(blake3::hash(&data).to_string() == key);
        let original = audio::read(&dir.join(format!("pack/originals/{}.wav", route.id)))?;
        ensure!(original.len() == route.samples as usize);
        let mut pcm = audio::read(&file)?;
        for w in windows(route, &original) {
            pcm[w].fill(0);
        }
        ensure!(pcm.iter().all(|&x| x == 0), "Речь попала в паузу");
        if activate {
            super::police_pack::put(&live.join(format!("takes/{key}.wav")), &data)?;
        }
        route.take = Some(key.to_string());
        route.story_resume(true);
        count += 1;
        risk += v["loss_ms"].as_u64().unwrap_or_default();
    }
    ensure!(count == rows.len() && count > 0, "Нет подходящих дублей");
    table.check()?;
    println!("{count} дублей, {risk} мс речи в паузах оригинала до исправления");
    if !activate {
        return Ok(());
    }
    let path = live.join("current.json");
    let old = voice_live::bounded(&path, voice_live::TABLE_BYTES)?;
    ensure!(blake3::hash(&old).to_string() == rev);
    let bytes = serde_json::to_vec(&table)?;
    ensure!(bytes.len() as u64 <= voice_live::TABLE_BYTES);
    let next = blake3::hash(&bytes).to_string();
    let backup = folder.join("backup");
    ensure!(
        !backup.join("revision.json").try_exists()?,
        "Точка отката уже существует"
    );
    super::police_pack::put(&backup.join("current.json"), &old)?;
    super::police_pack::put(
        &backup.join("revision.json"),
        &serde_json::to_vec(&json!({"old":rev,"new":next}))?,
    )?;
    ensure!(Table::load(&live)?.1 == rev, "В игре более свежие правки");
    voice_live::atomic(&path, &bytes, true)?;
    ensure!(Table::load(&live)?.1 == next);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_repeated_silent_run_splits_speech() {
        let mut packets = vec![];
        for i in 0..50 {
            packets.push(json!({"frames":960,"hash":format!("{:064x}",if (15..30).contains(&i){100}else{i})}));
        }
        let route: Route = serde_json::from_value(
            json!({"id":"0".repeat(24),"skip":312,"packets":packets,"samples":47000}),
        )
        .unwrap();
        let mut original = vec![600; 47000];
        assert_eq!(windows(&route, &original), vec![0..47000]);
        original[14088..28488].fill(0);
        assert_eq!(windows(&route, &original), vec![0..14088, 28488..47000]);
    }

    #[test]
    fn start_in_the_opening_slot_when_a_small_speedup_is_enough() {
        let pcm = vec![900; 48000];
        let slots = [0..42000, 112000..160000];
        let path = plan(&pcm, &[], &slots, 1.25).unwrap();
        assert_eq!(path[0].1, slots[0]);
    }

    #[test]
    fn manual_cuts_cannot_overlap_or_speed_through_a_pause() -> Result<()> {
        let slots = [0..48000, 64000..112000];
        let cut = |ranges: &[[usize; 2]]| manual(ranges, 3 * 48000, &slots, 1.25);
        assert_eq!(cut(&[[10, 1040], [0, 0]])?.len(), 1);
        for ranges in [
            [[0, 0], [0, 0]],
            [[0, 900], [890, 1780]],
            [[0, 1251], [0, 0]],
            [[0, 1200], [2000, usize::MAX]],
            [[0, 300], [320, 220]],
        ] {
            assert!(cut(&ranges).is_err());
        }
        Ok(())
    }

    #[test]
    fn a_stop_inside_a_word_is_not_a_gap() {
        let mut pcm = vec![5000; 1000 * MS];
        let words = [
            asr::Word {
                text: "я".into(),
                start: 0.1,
                end: 0.5,
            },
            asr::Word {
                text: "там".into(),
                start: 0.5,
                end: 0.9,
            },
        ];
        pcm[490 * MS..510 * MS].fill(0);
        assert_eq!(word_cuts(&pcm, &words), [0, pcm.len()]);
        pcm[330 * MS..410 * MS].fill(0);
        assert_eq!(word_cuts(&pcm, &words), [0, 370 * MS, pcm.len()]);
        assert!(trim(&[0; 4800], 0, 4800).is_empty());
    }

    #[test]
    fn a_pause_does_not_cut_a_word() -> Result<()> {
        let mut pcm = vec![0; 96000];
        pcm[1000..19000].fill(5000);
        pcm[23000..45000].fill(-5000);
        let words = [
            asr::Word {
                text: "раз".into(),
                start: 0.02,
                end: 0.4,
            },
            asr::Word {
                text: "два".into(),
                start: 0.48,
                end: 0.94,
            },
        ];
        let slots = [0..25000, 68000..96000];
        let path = plan(&pcm, &words, &slots, 1.25).unwrap();
        let tmp = tempfile::tempdir()?;
        let (out, _) = render(tmp.path(), &pcm, path, 1.25)?.unwrap();
        assert_eq!(out.len(), pcm.len());
        assert!(out[25000..68000].iter().all(|&x| x == 0));
        assert!(out[..25000].contains(&5000) && out[68000..].contains(&-5000));
        assert!(plan(&pcm, &[], &slots, 1.25).is_none());
        Ok(())
    }
}
