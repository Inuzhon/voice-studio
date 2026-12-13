//! Import only a take generated with this cue's original isolated role.
//! Other channels, already accepted takes and the local queue are read-only.
use super::*;
use voice_analysis::{emotion, similarity};

struct Take<'a> {
    key: &'a str,
    text: &'a str,
    seed: u64,
    reference: PathBuf,
    wav: PathBuf,
}

fn queued<'a>(line: &'a str, dir: &Path, studio: &Path, cue: &Cue) -> Result<Option<Take<'a>>> {
    let columns: Vec<_> = line.split('\t').collect();
    let [key, seed, reference, text] = columns.as_slice() else {
        bail!("Неверная строка в queue.tsv");
    };
    let Some((id, trial)) = key.split_once("-q") else {
        bail!("Неизвестный ключ пробы");
    };
    ensure!(
        hex(id, 24) && (1..=3).contains(&trial.len()) && trial.bytes().all(|c| c.is_ascii_digit())
    );
    if id != cue.id {
        return Ok(None);
    }
    let raw = studio.join(format!("opening/raw/{id}.wav"));
    ensure!(
        Path::new(reference).canonicalize()? == raw,
        "Образец взят из другой реплики"
    );
    ensure!(!asr::words(text).is_empty() && text.len() <= 2048);
    let wav = dir.join(format!("{key}.wav"));
    ensure!(
        wav.canonicalize()? == wav && wav.metadata()?.len() <= 4 << 20,
        "Проверь WAV {key}"
    );
    Ok(Some(Take {
        key,
        text,
        seed: seed.parse()?,
        reference: raw,
        wav,
    }))
}

// If the cue started in a previous route, keep its entire opening sentence,
// including the part audible here. The cut must lie in an actual pause.
fn prefix(
    cue: &Cue,
    src: &asr::Transcript,
    data: &[i16],
    offset: usize,
) -> Result<(usize, String)> {
    if offset == 0 {
        return Ok((0, String::new()));
    }
    let first = cue
        .text
        .split_once(". ")
        .context("Нет границы предложения")?
        .0;
    let words = asr::words(first);
    let n = words.len();
    ensure!(n > 0 && n < src.words.len() && asr::words(&src.text).starts_with(&words));
    let a = (src.words[n - 1].end * 48000.) as usize;
    let b = (src.words[n].start * 48000.) as usize;
    let cut = cuts(data, &src.words, 90.)
        .into_iter()
        .find(|&x| {
            x >= a.max(offset) + 10 * MS
                && x + 10 * MS <= b.min(data.len())
                && power(&data[x - 10 * MS..x + 10 * MS]) < 160. * 160.
        })
        .context("Нет безопасной паузы между предложениями")?;
    Ok((cut, format!("{first}. ")))
}

// Reconstruct every overlapping actor from independent stems. Do not mix if
// the sum was clipped or any sample disagrees with the original programme.
fn neighbours(studio: &Path, s: &Segment, cue: &Cue) -> Result<(Vec<i16>, Vec<Span>)> {
    let span = cue.start * MS..cue.end * MS;
    let mut shared = vec![0i16; span.len()];
    let mut busy = Vec::new();
    for other in s.cues.iter().filter(|o| o.id != cue.id) {
        let overlap = intersect(&span, &(other.start * MS..other.end * MS));
        if overlap.is_empty() {
            continue;
        }
        let original = clip(studio, other)?;
        let part = local(&overlap, span.start);
        for (frame, x) in shared[part.clone()]
            .iter_mut()
            .zip(&original[local(&overlap, other.start * MS)])
        {
            *frame = frame.checked_add(*x).context("Перегрузка соседней роли")?;
        }
        busy.push(part);
    }
    for gap in &s.gaps {
        let overlap = intersect(&span, gap);
        if !overlap.is_empty() {
            busy.push(local(&overlap, span.start));
        }
    }
    busy.sort_by_key(|r| r.start);
    let mut merged: Vec<Span> = vec![];
    for r in busy {
        if let Some(last) = merged.last_mut()
            && last.end >= r.start
        {
            last.end = last.end.max(r.end);
        } else {
            merged.push(r);
        }
    }
    Ok((shared, merged))
}

fn check_voice(files: &Files, reference: &Path, wav: &Path) -> Result<(f64, f64)> {
    let a = asr::vector(files.model, reference)?;
    let b = asr::vector(files.model, wav)?;
    let voice = similarity::cosine(&a, &b)?;
    let dir = files
        .model
        .parent()
        .context("Нет каталога моделей")?
        .join("emotion");
    let exe = files.studio.join("emotion/bin/Emotion.exe");
    let a = emotion::detect(&dir, &exe, reference)?;
    let b = emotion::detect(&dir, &exe, wav)?;
    emotion::top(&a)?;
    emotion::top(&b)?;
    let mut affinity = 0.;
    for (key, value) in a.as_object().context("Нет эмоций")? {
        affinity +=
            (value.as_f64().context("Нет оценки")? * b[key].as_f64().context("Нет эмоции")?).sqrt();
    }
    Ok((voice, affinity.clamp(0., 1.)))
}

struct Replacement {
    check: Value,
    pcm: Vec<i16>,
    speed: f64,
    rank: f64,
}

fn mix(track: &[i16], old: &[i16], new: &[i16], others: &[i16]) -> Result<Vec<i16>> {
    ensure!(track.len() == old.len() && old.len() == new.len() && old.len() == others.len());
    let mut out = Vec::with_capacity(track.len());
    for i in 0..track.len() {
        ensure!(
            Some(track[i]) == old[i].checked_add(others[i]),
            "Не удалось выделить роль"
        );
        ensure!(
            others[i] == 0 || new[i] == 0,
            "Голоса накладываются после монтажа"
        );
        out.push(
            new[i]
                .checked_add(others[i])
                .context("Перегрузка при монтаже")?,
        );
    }
    Ok(out)
}

fn attempt(
    files: &Files,
    s: &Segment,
    cue: &Cue,
    current: &[i16],
    track: &[i16],
    take: &Take,
) -> Result<Replacement> {
    let start = cue.start * MS;
    ensure!(
        cue.end * MS <= s.span.end,
        "Реплика обрывается на границе канала"
    );
    let offset = s.span.start.saturating_sub(start);
    let old = recognise(files.model, files.stage, current, &cue.text)?;
    let (freeze, first) = prefix(cue, &old, current, offset)?;
    let (others, busy) = neighbours(files.studio, s, cue)?;
    let use_range = freeze..current.len();
    let windows = slots(use_range.clone(), &busy);
    let temp = tempfile::tempdir_in(files.stage)?;
    let mut raw = audio::convert(&take.wav, &temp.path().join("input.wav"), "anull")?;
    similarity::active(&raw)?;
    let levels = audio::measure(&raw);
    let target = audio::measure(&current[use_range.clone()]).rms;
    let gain = 10f64.powf(
        (target - levels.rms)
            .clamp(-16., 16.)
            .min(-1. - levels.peak)
            / 20.,
    );
    for x in &mut raw {
        *x = (f64::from(*x) * gain).round() as i16;
    }
    let spoken = recognise(files.model, files.stage, &raw, take.text)?;
    ensure!(spoken.exact, "GigaAM до монтажа «{}»", spoken.text);
    let mut last = None;
    let mut found = None;
    for floor in [90., 170., 245.] {
        let cuts = cuts(&raw, &spoken.words, floor);
        let (short, edges) = tighten(&raw, &cuts, floor);
        for (pcm, points) in [(&raw, &cuts), (&short, &edges)] {
            let Some(plan) = layout(pcm, points, &windows, 1.25, floor) else {
                continue;
            };
            match render(files.stage, pcm, current, use_range.clone(), plan, 1.25) {
                Ok(rendered) => {
                    found = Some(rendered);
                    break;
                }
                Err(e) => last = Some(e),
            }
        }
        if found.is_some() {
            break;
        }
    }
    let (new, mut speed) = found
        .ok_or_else(|| last.unwrap_or_else(|| anyhow::anyhow!("Нет окна для полной реплики")))?;
    if freeze > 0 && cue.ratio > 1. {
        speed = speed.max(cue.ratio * 1.025);
    }
    ensure!(speed <= 1.250001 && new[..freeze] == current[..freeze]);
    ensure!(
        busy.iter()
            .map(|r| intersect(r, &use_range))
            .all(|r| r.is_empty() || new[r].iter().all(|&x| x == 0))
    );
    let target_samples = local(&(start + freeze..start + current.len()), s.span.start);
    let updated = mix(
        &track[target_samples.clone()],
        &current[freeze..],
        &new[freeze..],
        &others[freeze..],
    )?;
    let mut next = track.to_vec();
    next[target_samples].copy_from_slice(&updated);
    let phrase = format!("{}{}", first, take.text);
    let actual = recognise(files.model, files.stage, &new, &phrase)?;
    ensure!(actual.exact, "GigaAM после монтажа «{}»", actual.text);
    let output = &new[use_range];
    similarity::active(output)?;
    let level = audio::measure(output);
    ensure!(
        level.peak <= -0.5 && (level.rms - target).abs() <= 7.,
        "Изменилась громкость голоса"
    );
    let file = temp.path().join("voice.wav");
    audio::write(&file, output)?;
    let (voice, emotion) = check_voice(files, &take.reference, &file)?;
    println!(
        "  {} голос {:.1}, эмоции {:.1}, темп {:.2}",
        take.key,
        voice * 100.,
        emotion * 100.,
        speed
    );
    ensure!(voice >= 0.3, "Низкое сходство голоса");
    let check = json!({"id":cue.id,"role":cue.role,"text":phrase,"before":old.text,"after":actual.text,
        "newText":take.text,"speed":speed,"seed":take.seed,"source":take.key,"voiceScore":voice*100.,
        "emotionScore":emotion*100.,"prefixMs":freeze/MS});
    Ok(Replacement {
        check,
        pcm: next,
        speed,
        rank: 0.65 * voice + 0.25 * emotion - 0.4 * (speed - 1.),
    })
}

pub(super) fn replace(
    dir: &Path,
    files: &Files,
    s: &Segment,
    cue: &Cue,
    current: &[i16],
    track: &[i16],
) -> Result<Option<(Value, Vec<i16>, f64)>> {
    let path = dir.join("queue.tsv");
    ensure!(path.canonicalize()? == path);
    let lines = String::from_utf8(bounded(&path, 1 << 20)?)?;
    let mut best: Option<Replacement> = None;
    for line in lines.lines() {
        let Some(take) = queued(line, dir, files.studio, cue)? else {
            continue;
        };
        match attempt(files, s, cue, current, track, &take) {
            Ok(candidate) if best.as_ref().is_none_or(|b| candidate.rank > b.rank) => {
                best = Some(candidate)
            }
            Ok(_) => {}
            Err(error) => println!("  {} пропущено {error}", take.key),
        }
    }
    Ok(best.map(|r| (r.check, r.pcm, r.speed)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlapping_neighbour_survives_and_ambiguous_mixes_are_rejected() -> Result<()> {
        let old = [10, 20, 30, 40];
        let others = [-54, 67, 0, 0];
        let track = [-44, 87, 30, 40];
        let new = [0, 0, 5, 50];
        assert_eq!(mix(&track, &old, &new, &others)?, [-54, 67, 5, 50]);
        assert!(mix(&[0, 87, 30, 40], &old, &new, &others).is_err());
        assert!(mix(&track, &old, &[0, 4, 0, 0], &others).is_err());
        assert!(mix(&[32767], &[32767], &[0], &[2]).is_err());
        Ok(())
    }
    #[test]
    fn prefix_keeps_previous_sentence_and_rejects_midword_cuts() -> Result<()> {
        let cue = Cue {
            id: "".into(),
            role: "".into(),
            bank: "".into(),
            text: "Да. Далее.".into(),
            start: 0,
            end: 700,
            ratio: 1.,
        };
        let transcript: asr::Transcript = serde_json::from_value(json!({
            "text":"да далее","exact":true,"model":"test","words":[
                {"text":"да","start":0.0,"end":0.3},
                {"text":"далее","start":0.42,"end":0.7}]}))?;
        let mut audio = vec![2000; 700 * MS];
        assert!(prefix(&cue, &transcript, &audio, 110 * MS).is_err());
        audio[300 * MS..420 * MS].fill(0);
        assert_eq!(
            prefix(&cue, &transcript, &audio, 110 * MS)?,
            (360 * MS, "Да. ".into())
        );
        assert!(prefix(&cue, &transcript, &audio, 500 * MS).is_err());
        Ok(())
    }
}
