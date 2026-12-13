use super::*;
#[path = "qwen.rs"]
mod qwen;
fn tighten(data: &[i16], edges: &[usize], floor: f64) -> (Vec<i16>, Vec<usize>) {
    let mut out = Vec::new();
    let mut points = vec![0];
    for pair in edges.windows(2) {
        let part = trim(data, pair[0]..pair[1], floor);
        if part.is_empty() {
            continue;
        }
        for (i, &sample) in data[part.clone()].iter().enumerate() {
            let gain = i.min(part.len() - 1 - i).min(3 * MS);
            out.push((i32::from(sample) * gain as i32 / (3 * MS) as i32) as i16);
        }
        points.push(out.len());
    }
    (out, points)
}
fn cuts(audio: &[i16], words: &[asr::Word], floor: f64) -> Vec<usize> {
    let mut cuts = vec![0];
    let mut since = 0;
    for (n, window) in audio.chunks(2 * MS).enumerate() {
        if power(window) < 205. * 205. {
            continue;
        }
        let b = n * 2 * MS;
        if since > 0 && b >= since + 18 * MS {
            let mid = (since + b) / 2;
            let margin = if b - since >= 65 * MS {
                55 * MS
            } else {
                24 * MS
            };
            if words.windows(2).any(|p| {
                let end = (p[0].end * 48000.) as usize;
                let next = (p[1].start * 48000.) as usize;
                end <= next && end <= mid + margin && next + margin >= mid
            }) {
                cuts.push(mid);
            }
        }
        since = b + window.len();
    }
    // For connected speech look for just one low-energy, zero-crossing
    // interval inside an actual gap between two recognised words.
    for pair in words.windows(2).filter(|_| floor >= 170.) {
        let a = (pair[0].end * 48000.) as usize;
        let b = (pair[1].start * 48000.) as usize;
        if a + 32 * MS > b
            || b > audio.len()
            || cuts
                .iter()
                .any(|&x| x >= a.saturating_sub(24 * MS) && x <= b + 24 * MS)
        {
            continue;
        }
        let part = &audio[a..b];
        if let Some((j, level)) = part
            .windows(14 * MS)
            .step_by(MS)
            .enumerate()
            .map(|(i, w)| (i, power(w)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            && level < 280. * 280.
        {
            let mid = a + (j + 7) * MS;
            if let Some(offset) = audio[mid - 2 * MS..mid + 2 * MS]
                .windows(2)
                .position(|w| w[0].signum() != w[1].signum())
            {
                cuts.push(mid - 2 * MS + offset);
            }
        }
    }
    cuts.sort_unstable();
    cuts.push(audio.len());
    cuts
}
fn trim(audio: &[i16], range: Span, floor: f64) -> Span {
    let part = &audio[range.clone()];
    let Some(a) = part.chunks(2 * MS).position(|w| power(w) > floor * floor) else {
        return range.start..range.start;
    };
    let b = part
        .chunks(2 * MS)
        .rposition(|w| power(w) > floor * floor)
        .unwrap();
    let (lead, tail) = if floor > 300. { (6, 7) } else { (9, 12) };
    range.start + (a * 2 * MS).saturating_sub(lead * MS)
        ..range.start + ((b + 1) * 2 * MS + tail * MS).min(part.len())
}
fn slots(span: Span, gaps: &[Span]) -> Vec<Span> {
    let mut next = span.start;
    let mut out = vec![];
    for gap in gaps {
        let part = intersect(gap, &span);
        if part.is_empty() {
            continue;
        }
        if next + 80 * MS < part.start {
            out.push(next..part.start);
        }
        next = part.end;
    }
    if next + 80 * MS < span.end {
        out.push(next..span.end);
    }
    out
}
#[derive(Clone, Default)]
struct Layout {
    cost: f64,
    pieces: Vec<(Span, Span)>,
}

fn layout(buf: &[i16], cuts: &[usize], windows: &[Span], cap: f64, floor: f64) -> Option<Layout> {
    let mut states = vec![None; cuts.len()];
    states[0] = Some(Layout::default());
    for slot in windows {
        let mut next = states.clone();
        for (i, p) in states.iter().enumerate() {
            let Some(state) = p else { continue };
            for j in i + 1..cuts.len() {
                let block = trim(buf, cuts[i]..cuts[j], floor);
                if block.len() < 70 * MS {
                    continue;
                }
                let speed = block.len() as f64
                    / (slot.len() - if floor > 300. { 0 } else { 6 * MS }) as f64;
                if speed > cap {
                    break;
                }
                let displacement = block.start.abs_diff(block.start.clamp(
                    slot.start,
                    slot.end.saturating_sub(block.len()).max(slot.start),
                ));
                let cost = state.cost
                    + ((speed - 1.).max(0.) * 4.).powi(2)
                    + displacement as f64 / 48000.
                    + 0.06;
                if next[j].as_ref().is_none_or(|old| cost < old.cost) {
                    let mut new = state.clone();
                    new.cost = cost;
                    new.pieces.push((block, slot.clone()));
                    next[j] = Some(new);
                }
            }
        }
        states = next;
    }
    states.pop().flatten()
}

fn render(
    stage: &Path,
    source: &[i16],
    original: &[i16],
    use_range: Span,
    plan: Layout,
    cap: f64,
) -> Result<(Vec<i16>, f64)> {
    ensure!(!plan.pieces.is_empty(), "Нет озвученных слов");
    let mut output = original.to_vec();
    output[use_range].fill(0);
    let mut speed = 1f64;
    for (block, slot) in plan.pieces {
        let mut data = source[block.clone()].to_vec();
        if data.len() > slot.len() - 4 * MS {
            let tmp = tempfile::tempdir_in(stage)?;
            let input = tmp.path().join("input.wav");
            audio::write(&input, &data)?;
            let ratio = (data.len() as f64 / (slot.len() - 20 * MS) as f64).min(cap);
            data = audio::convert(
                &input,
                &tmp.path().join("out.wav"),
                &format!("atempo={ratio:.7}"),
            )?;
            speed = speed.max(ratio);
        }
        // atempo can return extra samples outside the timed utterance.
        // Keep a minimum guard on both sides, never truncate active audio.
        if data.len() > slot.len() {
            let silent = |w: &[i16]| power(w) < 160. * 160.;
            let head = data
                .as_chunks::<MS>()
                .0
                .iter()
                .take_while(|&w| silent(w))
                .count()
                .saturating_sub(5)
                * MS;
            let tail = data
                .rchunks_exact(MS)
                .take_while(|w| silent(w))
                .count()
                .saturating_sub(5)
                * MS;
            let extra = data.len() - slot.len();
            if extra <= head + tail && extra <= 24 * MS {
                let at = extra.min(head);
                data = data[at..at + slot.len()].to_vec();
            }
        }
        ensure!(data.len() <= slot.len(), "Нет места без обрезки");
        let at = block.start.clamp(slot.start, slot.end - data.len());
        let n = data.len();
        for (i, &sample) in data.iter().enumerate() {
            let fade = i.min(n - i - 1).min(3 * MS);
            output[at + i] = (i32::from(sample) * fade as i32 / (3 * MS) as i32) as i16;
        }
    }
    Ok((output, speed))
}

fn recognise(root: &Path, stage: &Path, data: &[i16], text: &str) -> Result<asr::Transcript> {
    let cache = stage
        .parent()
        .context("Нет рабочего каталога")?
        .join("scene-asr");
    if !cache.try_exists()? {
        fs::create_dir(&cache)?;
    }
    ensure!(cache.canonicalize()? == cache);
    let key = blake3::hash(&audio::encoded(data)?);
    let path = cache.join(format!("{key}.json"));
    if path.try_exists()? {
        ensure!(path.canonicalize()? == path);
        let mut t: asr::Transcript = serde_json::from_slice(&bounded(&path, 1 << 20)?)?;
        t.exact = asr::words(text) == asr::words(&t.text);
        return Ok(t);
    }
    let tmp = tempfile::tempdir_in(stage)?;
    let file = tmp.path().join("voice.wav");
    audio::write(&file, data)?;
    let t = asr::transcribe(root, &file, text)?;
    voice_live::atomic(&path, &serde_json::to_vec(&t)?, false)?;
    Ok(t)
}

struct Files<'a> {
    studio: &'a Path,
    model: &'a Path,
    stage: &'a Path,
}
fn edit_one(
    files: &Files,
    s: &Segment,
    c: &Cue,
    clip: &[i16],
    out: &mut [i16],
    floor: f64,
) -> Result<(Value, f64)> {
    let Files {
        studio,
        model,
        stage,
    } = *files;
    let span = c.start * MS..c.start * MS + clip.len();
    let size = intersect(&s.span, &span);
    let range = local(&size, span.start);
    let game = local(&size, s.span.start);
    let src = recognise(model, stage, clip, &c.text)?;
    let boundaries = cuts(clip, &src.words, floor);
    // At a route edge, freeze the rest of the same word on both sides.
    let points = boundaries
        .into_iter()
        .filter(|n| range.start <= *n && *n <= range.end)
        .collect::<Vec<_>>();
    ensure!(points.len() >= 2, "Край канала проходит через слово");
    let use_range = points[0]..*points.last().unwrap();
    let gaps = s
        .gaps
        .iter()
        .map(|g| intersect(g, &span))
        .filter(|g| !g.is_empty())
        .map(|g| local(&g, span.start))
        .collect::<Vec<_>>();
    let windows = slots(use_range.clone(), &gaps);
    let previous = if c.ratio > 1. { c.ratio * 1.025 } else { 1. };
    let cap = 1.25 / previous;
    let (short, compact) = tighten(clip, &points, floor);
    let (new, rate) = if cap >= 1.
        && let Some(plan) = layout(clip, &points, &windows, cap, floor)
    {
        let (pcm, rate) = render(stage, clip, clip, use_range, plan, cap)?;
        (pcm, rate * previous)
    } else if cap >= 1.
        && let Some(plan) = layout(&short, &compact, &windows, cap, floor)
    {
        let (pcm, rate) = render(stage, &short, clip, use_range, plan, cap)?;
        (pcm, rate * previous)
    } else if use_range == (0..clip.len()) && c.ratio > 1. {
        let mut raw = audio::read(&studio.join(format!("opening/raw/{}.wav", c.id)))?;
        let voice = audio::measure(&raw);
        let db = (audio::measure(clip).rms - voice.rms)
            .clamp(-16., 16.)
            .min(-1. - voice.peak);
        let gain = 10f64.powf(db / 20.);
        for v in &mut raw {
            *v = (f64::from(*v) * gain).round() as i16;
        }
        let speech = recognise(model, stage, &raw, &c.text)?;
        let (buf, words) = tighten(&raw, &cuts(&raw, &speech.words, floor), floor);
        let plan = layout(&buf, &words, &windows, 1.25, floor).with_context(|| {
            format!(
                "Не помещается исходная запись, фрагменты {:?} мс, окна {:?} мс",
                words.iter().map(|n| n / MS).collect::<Vec<_>>(),
                windows.iter().map(|r| r.len() / MS).collect::<Vec<_>>()
            )
        })?;
        render(stage, &buf, clip, use_range, plan, 1.25)?
    } else {
        bail!(
            "Нужна новая реплика, фрагменты {:?} мс, окна {:?} мс",
            compact.iter().map(|n| n / MS).collect::<Vec<_>>(),
            windows.iter().map(|r| r.len() / MS).collect::<Vec<_>>()
        )
    };
    ensure!(
        gaps.iter().all(|r| active(&new[r.clone()]) == 0),
        "Речь выходит за окно"
    );
    let actual = recognise(model, stage, &new, &c.text)?;
    ensure!(
        actual.exact
            || (asr::words(&src.text) == asr::words(&actual.text)
                && delivery::word_match(&c.text, &actual.text) >= 0.85),
        "GigaAM «{}» → «{}»",
        src.text,
        actual.text
    );
    for (i, frame) in out[game].iter_mut().enumerate() {
        let j = i + range.start;
        if j >= (c.end - c.start) * MS {
            *frame = frame.checked_add(new[j]).context("Перегрузка на стыке")?;
        } else if clip[j] != new[j] {
            ensure!(*frame == clip[j], "Наложение соседней роли");
            *frame = new[j];
        }
    }
    Ok((
        json!({"id":c.id,"role":c.role,"text":c.text,"before":src.text,"after":actual.text,"speed":rate,
            "extraRoomMs":clip.len()/MS-(c.end-c.start)}),
        rate,
    ))
}

pub(super) fn process(
    studio: &Path,
    model: &Path,
    stage: &Path,
    s: &Segment,
    row: &Value,
    import: Option<&Path>,
) -> Result<Value> {
    let mut next = s.before.clone();
    let mut edits = vec![];
    let mut speed = 1f64;
    let mut errors = vec![];
    let mut roles = Vec::new();
    let mut text = row["text"].as_str().context("Нет текста сцены")?.to_owned();
    for cue in &s.cues {
        let original = clip(studio, cue)?;
        let span = cue.start * MS..cue.end * MS;
        if !s
            .gaps
            .iter()
            .map(|g| intersect(&span, g))
            .any(|g| !g.is_empty() && active(&original[local(&g, span.start)]) > 0)
        {
            continue;
        }
        roles.push(cue.role.as_str());
        let mut candidate = next.clone();
        let files = Files {
            studio,
            model,
            stage,
        };
        let mut attempt = edit_one(&files, s, cue, &original, &mut candidate, 90.);
        // Only trim energy below the -40 dBFS loss meter. Retain the first
        // successful layout to minimise changes in quiet breaths and plosives.
        for floor in [170., 245., 300., 320.] {
            if attempt.is_ok() {
                break;
            }
            candidate.clone_from(&next);
            attempt = edit_one(&files, s, cue, &original, &mut candidate, floor);
        }
        // A quiet tail can finish over the unoccupied room tone in this
        // centre channel. Preserve the background and every other actor.
        if attempt.is_err() && s.span.contains(&span.start) && s.span.contains(&span.end) {
            let until = s
                .cues
                .iter()
                .filter(|other| other.start > cue.start)
                .map(|other| other.start * MS)
                .min()
                .unwrap_or(s.span.end)
                .min(s.span.end);
            let tail = span.end..until.min(span.end + 240 * MS).saturating_sub(20 * MS);
            if !tail.is_empty() && s.gaps.iter().all(|gap| intersect(gap, &tail).is_empty()) {
                let background = &s.before[local(&tail, s.span.start)];
                if power(background) < 327.68_f64.powi(2)
                    && background.chunks(20 * MS).all(|p| power(p) < 650. * 650.)
                {
                    let mut roomy = original.clone();
                    roomy.resize(roomy.len() + tail.len(), 0);
                    for floor in [170., 245., 300., 320.] {
                        candidate.clone_from(&next);
                        attempt = edit_one(&files, s, cue, &roomy, &mut candidate, floor);
                        if attempt.is_ok() {
                            break;
                        }
                    }
                }
            }
        }
        if attempt.is_err()
            && let Some(dir) = import
            && let Some(replacement) = qwen::replace(dir, &files, s, cue, &original, &next)?
        {
            let (mut value, pcm, rate) = replacement;
            let phrase = value["text"].as_str().context("Нет текста дубля")?;
            ensure!(
                text.matches(&cue.text).count() == 1,
                "Неоднозначная реплика сцены"
            );
            text = text.replacen(&cue.text, phrase, 1);
            value["originalText"] = json!(cue.text);
            candidate = pcm;
            attempt = Ok((value, rate));
        }
        match attempt {
            Ok((value, rate)) => {
                println!("  OK {} {}", cue.start, value["after"]);
                edits.push(value);
                speed = speed.max(rate);
                next = candidate;
            }
            Err(error) => {
                println!("  Нужна проверка {} {error}", cue.start);
                errors.push(format!("{} {} {error}", cue.start, cue.role));
            }
        }
    }
    let mut game = next.clone();
    let mut loss = 0usize;
    for gap in &s.gaps {
        let slice = &mut game[local(gap, s.span.start)];
        loss += active(slice);
        slice.fill(0);
    }
    let mut result = json!({"id":s.route.id,"label":s.label,"kind":"scene","speaker":roles.join(" / "),"text":text,
        "status":"blocked","previous":s.route.take,"hash":null,"speed":speed,"afterLossMs":loss/MS,"checks":edits,"errors":errors,
        "lossMs":row["lossMs"],"before":row["before"],"reason":errors.first().map_or("Нужна новая реплика",String::as_str)});
    if edits.iter().any(|e| e["keep"].is_string()) && !edits.iter().any(|e| e["seed"].is_number()) {
        result["provider"] = json!("Монтаж сцены");
    }
    if errors.is_empty() && !edits.is_empty() && loss == 0 {
        let after = recognise(model, stage, &next, "")?;
        let actual = recognise(model, stage, &game, "")?;
        let power_delta = (audio::measure(&next).rms - audio::measure(&s.before).rms).abs();
        let ratio = active(&next) as f64 / active(&s.before).max(1) as f64;
        result["after"] = json!(after.text);
        result["afterGame"] = json!(actual.text);
        let heard = qwen::words(&actual.text);
        let preserved = edits.iter().all(|edit| qwen::preserved(edit, &heard));
        if qwen::words(&after.text) == heard
            && preserved
            && (0.7..=1.2).contains(&ratio)
            && power_delta <= 3.
        {
            let bytes = audio::encoded(&next)?;
            voice_live::atomic(
                &stage.join(format!("listen/{}.wav", s.route.id)),
                &bytes,
                false,
            )?;
            result["hash"] = json!(blake3::hash(&bytes).to_string());
            result["status"] = json!("ready");
            result["reason"] = json!(
                "Границы ролей сохранены, речь вне пауз, GigaAM проверил монтаж и его воспроизведение"
            );
        } else {
            println!(
                "  Сверка {}, активность {:.2}, громкость {:.1} дБ, GigaAM «{}» → «{}»",
                s.label, ratio, power_delta, after.text, actual.text
            );
            result["status"] = json!("review");
            result["reason"] = if preserved {
                json!("Сверь распознавание или уровень речи канала")
            } else {
                json!("GigaAM не подтвердил новую фразу целиком в общем канале")
            };
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_stop_inside_a_word_never_becomes_a_cut() {
        let mut data = vec![3200; MS * 1000];
        data[MS * 260..MS * 360].fill(0);
        let words = [
            asr::Word {
                text: "лето".to_string(),
                start: 0.1,
                end: 0.47,
            },
            asr::Word {
                text: "жаркое".to_string(),
                start: 0.56,
                end: 0.9,
            },
        ];
        assert_eq!(cuts(&data, &words, 320.), [0, data.len()]);
        data[MS * 480..MS * 540].fill(0);
        assert_eq!(cuts(&data, &words, 320.), [0, MS * 510, data.len()]);
    }

    #[test]
    fn no_cross_channel_writes_or_retiming_above_the_cap() -> Result<()> {
        let data = vec![3300; MS * 600];
        let src = [MS * 100, MS * 300, MS * 500];
        let spaces = slots(MS * 70..MS * 550, &[MS * 280..MS * 340]);
        let plan = layout(&data, &src, &spaces, 1., 90.).unwrap();
        let temp = tempfile::tempdir()?;
        let (rendered, speed) = render(temp.path(), &data, &data, MS * 70..MS * 550, plan, 1.)?;
        assert_eq!(speed, 1.);
        assert_eq!(&rendered[..MS * 70], &data[..MS * 70]);
        assert_eq!(&rendered[MS * 550..], &data[MS * 550..]);
        assert_eq!(active(&rendered[MS * 280..MS * 340]), 0);
        assert!(layout(&data, &src, &[0..MS * 120, MS * 150..MS * 270], 1.25, 320.).is_none());
        Ok(())
    }
}
