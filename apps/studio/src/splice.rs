//! Sample-accurate, non-destructive edits. Only the selected audio is processed.
//! Unaffected samples never go through an encoder, resampler or gain stage.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{ops::Range, path::Path, process::Command};

const RATE: usize = 48_000;
const LIMIT: usize = 600 * RATE;
const QUIET: f32 = 0.001; // -60 dBFS. Err on the side of keeping breaths.

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Edit {
    pub match_pitch: bool,
    pub start: usize,
    pub end: usize,
    pub mode: String,
    pub src_start: usize,
    pub src_end: usize,
    pub offset: i64,
    pub gain: f64,
    pub tempo: f64,
    pub pitch: f64,
    pub fade: usize,
    pub fit: bool,
    pub normalize: bool,
    pub trim: bool,
}

impl Default for Edit {
    fn default() -> Self {
        Self {
            start: 0,
            end: 0,
            mode: "replace".into(),
            match_pitch: false,
            src_start: 0,
            src_end: 0,
            offset: 0,
            gain: 0.0,
            tempo: 1.0,
            pitch: 0.0,
            fade: 0,
            fit: false,
            normalize: false,
            trim: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    pub start: usize,
    pub end: usize,
    pub src_start: usize,
    pub src_end: usize,
    pub dst_start: usize,
    pub dst_end: usize,
    pub tempo: f64,
    pub pitch: f64,
    pub gain: f64,
    pub fade: usize,
    pub warnings: Vec<String>,
}

fn wav_spec() -> hound::WavSpec {
    hound::WavSpec {
        channels: 1,
        sample_rate: RATE as u32,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    }
}

fn base_pcm(path: &Path) -> Result<Vec<i16>> {
    let mut wav = hound::WavReader::open(path)?;
    ensure!(
        wav.spec() == wav_spec(),
        "Нужен готовый WAV 48 кГц, PCM16, моно"
    );
    ensure!(
        (1..=LIMIT).contains(&(wav.len() as usize)),
        "Пустая или слишком длинная дорожка"
    );
    Ok(wav.samples::<i16>().collect::<Result<_, _>>()?)
}

fn floats(pcm: &[i16]) -> Vec<f32> {
    pcm.iter().map(|&s| f32::from(s) / 32768.).collect()
}

fn save(out: &Path, samples: &[i16]) -> Result<()> {
    // An incomplete render stays private, even if the disk fills up mid-write.
    let file = tempfile::NamedTempFile::new_in(
        out.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let mut w = hound::WavWriter::new(std::io::BufWriter::new(file.as_file()), wav_spec())?;
    for &s in samples {
        w.write_sample(s)?;
    }
    w.finalize()?;
    file.persist_noclobber(out)
        .context("Не удалось сохранить новый дубль")?;
    Ok(())
}

fn convert(src: &Path, dst: &Path, filter: &str, limit: usize) -> Result<Vec<f32>> {
    let mut cmd = Command::new("ffmpeg");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let result = cmd
        .args([
            "-nostdin",
            "-v",
            "error",
            "-n",
            "-xerror",
            "-protocol_whitelist",
            "file",
            "-f",
            "wav",
            "-i",
        ])
        .arg(src)
        .args([
            "-vn",
            "-ac",
            "1",
            "-ar",
            "48000",
            "-c:a",
            "pcm_f32le",
            "-af",
            filter,
            "-t",
        ])
        .arg((limit / RATE + 1).to_string())
        .arg(dst)
        .output()
        .context("Установи FFmpeg с фильтром rubberband")?;
    ensure!(
        result.status.success(),
        "FFmpeg не смог обработать фрагмент. {}",
        String::from_utf8_lossy(&result.stderr)
            .chars()
            .take(400)
            .collect::<String>()
    );
    let mut wav = hound::WavReader::open(dst)?;
    ensure!(
        (1..=limit).contains(&(wav.len() as usize)),
        "Пустой WAV или превышен лимит длительности"
    );
    let data: Vec<f32> = wav.samples().collect::<Result<_, _>>()?;
    ensure!(
        data.iter().all(|v| v.is_finite()),
        "Некорректные отсчёты WAV"
    );
    Ok(data)
}

fn active(s: &[f32]) -> Option<Range<usize>> {
    let start = s.iter().position(|v| v.abs() > QUIET)?;
    let end = s.iter().rposition(|v| v.abs() > QUIET)? + 1;
    Some(start..end)
}

fn source(
    work: &Path,
    base: &[i16],
    patch: Option<&Path>,
    e: &Edit,
    r: &mut Report,
) -> Result<Vec<f32>> {
    let mut samples = if e.mode == "replace" {
        let path = patch.context("Выбери запись для вставки")?;
        let input = if hound::WavReader::open(path).is_ok_and(|wav| wav.spec() == wav_spec()) {
            floats(&base_pcm(path)?)
        } else {
            convert(path, &work.join("source.wav"), "anull", LIMIT)?
        };
        r.src_start = e.src_start;
        r.src_end = if e.src_end == 0 {
            input.len()
        } else {
            e.src_end
        };
        ensure!(
            r.src_start < r.src_end && r.src_end <= input.len(),
            "Проверь выделение во вставляемой записи"
        );
        input[r.src_start..r.src_end].to_vec()
    } else {
        floats(&base[e.start..e.end])
    };
    if e.trim && e.mode != "move" {
        let speech = active(&samples).context("Не нашёл звук для обрезки пауз")?;
        let left = speech.start.saturating_sub(15 * 48);
        let right = (speech.end + 30 * 48).min(samples.len());
        r.src_start += left;
        r.src_end -= samples.len() - right;
        samples.truncate(right);
        samples.drain(..left);
    }
    if e.mode == "replace" {
        ensure!(
            active(&samples).is_some(),
            "Во вставляемой записи тишина. Для удаления используй заглушение"
        );
    }
    Ok(samples)
}

// Rubber Band uses a variable analysis delay. Silence on both sides lets it
// finish the final syllable. Centre its active interval at the expected time.
fn stretch(work: &Path, src: Vec<f32>, n: usize, r: &mut Report) -> Result<Vec<f32>> {
    if n == src.len() && r.pitch == 0.0 {
        return Ok(src);
    }
    ensure!(
        n.min(src.len()) >= 40 * 48,
        "Для изменения темпа или тона выдели хотя бы 40 мс"
    );
    let Some(speech) = active(&src) else {
        return Ok(vec![0.; n]);
    };
    let path = work.join("fragment.wav");
    let mut writer = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
            ..wav_spec()
        },
    )?;
    for &v in &src {
        writer.write_sample(v)?;
    }
    writer.finalize()?;
    let pitch = 2f64.powf(r.pitch / 12.);
    let filter = format!(
        "adelay=7200S:all=1,apad=pad_len=7200,rubberband=tempo={:.10}:pitch={pitch:.10}:formant=preserved:pitchq=quality",
        r.tempo
    );
    let data = convert(&path, &work.join("processed.wav"), &filter, LIMIT + RATE)?;
    let actual = active(&data).context("Обработка потеряла звук. Выдели более длинный фрагмент")?;
    let expected_center = (speech.start + speech.end) as f64 / (2. * r.tempo);
    let offset = ((actual.start + actual.end) as f64 / 2. - expected_center)
        .round()
        .max(0.) as usize;
    let mut start = offset.min(actual.start);
    let mut end = start + n;
    if actual.end > end {
        start = actual.end.saturating_sub(n).min(actual.start);
        end = actual.end;
    }
    ensure!(
        end <= data.len(),
        "Не удалось восстановить длину фрагмента после обработки"
    );
    let slice = &data[start..end];
    if slice.len() == n {
        return Ok(slice.to_vec());
    }
    // A cut inside a vowel produces low-level pre/post ringing in the guards.
    // Anchor on its body, allowing at most one short analysis window of ringing
    // on either side. Resampling the whole slice here would shift the pitch.
    let threshold = (slice.iter().fold(0f32, |p, &x| p.max(x.abs())) * 0.1).max(QUIET);
    let first = slice
        .iter()
        .position(|x| x.abs() >= threshold)
        .context("Слабый сигнал")?;
    let last = slice
        .iter()
        .rposition(|x| x.abs() >= threshold)
        .context("Слабый сигнал")?
        + 1;
    let extra = slice.len() - n;
    let left = if last - first <= n {
        offset
            .saturating_sub(start)
            .clamp(last.saturating_sub(n), first.min(extra))
    } else {
        first + (last - first - n) / 2
    };
    ensure!(
        left.max(extra - left) <= 2048 && (last - first).saturating_sub(n) <= (48 * 12).min(n / 12),
        "Границы речи изменились после растяжения. Захвати паузы с обеих сторон или расширь выделение"
    );
    if last - first > n {
        r.warnings.push(
            "Звук вплотную к краям выделения. Проверь переходы, при необходимости захвати паузы"
                .into(),
        );
    }
    Ok(slice[left..left + n].to_vec())
}

// Compute level over active 20 ms blocks so pause placement does not change gain.
fn level(samples: &[f32]) -> Option<f64> {
    let (mut sum, mut count) = (0., 0);
    for window in samples[active(samples)?].chunks(960) {
        let power = window.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>();
        if power / window.len() as f64 > 1e-5 {
            sum += power;
            count += window.len();
        }
    }
    (count != 0).then(|| 10. * (sum / count as f64).log10())
}

fn volume(input: &mut [f32], original: &[i16], e: &Edit, r: &mut Report) {
    let mut gain = e.gain;
    if e.normalize {
        if let (Some(a), Some(b)) = (level(&floats(original)), level(input)) {
            gain += (a - b).clamp(-18., 18.);
        } else {
            r.warnings
                .push("Недостаточно активной речи для выравнивания громкости".into());
        }
    }
    let peak = input.iter().fold(0f32, |p, &x| p.max(x.abs()));
    if peak == 0. {
        return;
    }
    let max = -20. * f64::from(peak).log10();
    if gain > max || (gain > 0. && gain > max - 0.5) {
        gain = max - 0.5;
        r.warnings.push(format!(
            "Чтобы избежать перегрузки, усиление ограничено до {gain:.1} дБ"
        ));
    }
    r.gain = gain;
    let factor = 10f64.powf(gain / 20.) as f32;
    for v in input {
        *v *= factor;
    }
}

fn place(mut input: Vec<f32>, base: &[i16], e: &Edit, r: &mut Report) -> Result<Vec<f32>> {
    let replace = e.mode == "replace";
    let shift = if replace && e.fit { 0 } else { e.offset };
    ensure!(
        shift.unsigned_abs() <= base.len() as u64,
        "Сдвиг длиннее дорожки"
    );
    let mut pos = e.start as i64 + shift;
    if replace {
        if shift < 0 {
            let skip = (-shift) as usize;
            ensure!(
                skip < input.len() && active(&input[..skip]).is_none(),
                "Сдвиг срежет начало фразы. Уменьши его или измени окно"
            );
            input.drain(..skip);
            pos = e.start as i64;
            r.warnings
                .push("Слева за границу ушла только тишина".into());
        }
        ensure!(pos < e.end as i64, "Сдвиг выносит вставку за выделение");
        let room = e.end - pos as usize;
        if input.len() > room {
            ensure!(
                active(&input[room..]).is_none(),
                "Вставка длиннее окна на {:.1} мс. Включи подгонку или расширь выделение",
                (input.len() - room) as f64 / 48.
            );
            input.truncate(room);
            r.warnings
                .push("Справа за границу ушла только тишина".into());
        }
    }
    ensure!(
        pos >= 0 && pos as usize + input.len() <= base.len(),
        "Фрагмент выходит за край реплики"
    );
    r.dst_start = pos as usize;
    r.dst_end = r.dst_start + input.len();
    let overlaps = (r.dst_start..r.dst_end)
        .any(|i| !(e.start..e.end).contains(&i) && base[i].unsigned_abs() > 32);
    ensure!(
        !overlaps,
        "Сдвиг или растяжение затронет соседний звук. Освободи место в паузе"
    );
    Ok(input)
}

fn mix(a: i16, b: i16, weight: f64) -> i16 {
    (f64::from(a) + weight * (f64::from(b) - f64::from(a))).round() as i16
}

// Smooth inner edges against silence. At the two outer boundaries blend with
// the original signal, leaving every sample outside the union exactly intact.
fn seams(old: &[i16], new: &mut [i16], r: &mut Report, requested: usize) {
    let src = r.start..r.end;
    let dst = r.dst_start..r.dst_end;
    let union = src.start.min(dst.start)..src.end.max(dst.end);
    let disjoint = dst.end < src.start || src.end < dst.start;
    let shortest = src.len().min(dst.len());
    let n = requested.min(shortest / 2);
    if n != requested {
        r.warnings
            .push("Шов сокращён до половины длины фрагмента".into());
    }
    r.fade = n;
    let weight = |i: usize, len: usize| {
        let phase = std::f64::consts::PI * i as f64 / len as f64;
        0.5 - 0.5 * phase.cos()
    };
    if !disjoint {
        for i in 0..n {
            if dst.start > src.start {
                new[dst.start + i] = mix(0, new[dst.start + i], weight(i, n));
            }
            if dst.end < src.end {
                new[dst.end - 1 - i] = mix(0, new[dst.end - 1 - i], weight(i, n));
            }
        }
    }
    let mut blend = |window: Range<usize>| {
        for i in 0..n {
            let left = window.start + i;
            let right = window.end - 1 - i;
            if window.start > 0 {
                new[left] = mix(old[left], new[left], weight(i, n));
            }
            if window.end < new.len() {
                new[right] = mix(old[right], new[right], weight(i, n));
            }
        }
    };
    if disjoint {
        blend(src);
        blend(dst);
    } else {
        blend(union);
    }
}

pub fn render(
    work: &Path,
    base: &Path,
    patch: Option<&Path>,
    out: &Path,
    edit: &Edit,
) -> Result<Report> {
    let e = edit;
    ensure!(
        matches!(e.mode.as_str(), "replace" | "move" | "adjust" | "mute"),
        "Неизвестный режим монтажа"
    );
    ensure!(
        e.gain.abs() <= 24. && e.pitch.abs() <= 12. && e.tempo.is_finite(),
        "Проверь усиление, темп и высоту тона"
    );
    ensure!(!out.try_exists()?, "Файл дубля уже существует");
    let old = base_pcm(base)?;
    ensure!(
        e.start < e.end && e.end <= old.len(),
        "Выдели фрагмент внутри реплики"
    );
    let mut r = Report {
        start: e.start,
        end: e.end,
        dst_start: e.start,
        dst_end: e.end,
        src_start: e.start,
        src_end: e.end,
        tempo: 1.,
        pitch: 0.,
        gain: 0.,
        fade: 0,
        warnings: Vec::new(),
    };
    let mut new = old.clone();
    new[e.start..e.end].fill(0);
    if e.mode != "mute" {
        let temp = tempfile::tempdir_in(work)?;
        let src = source(temp.path(), &old, patch, e, &mut r)?;
        let fit = e.mode == "replace" && e.fit;
        if e.mode != "move" {
            r.tempo = if fit {
                src.len() as f64 / (e.end - e.start) as f64
            } else {
                e.tempo
            };
            r.pitch = e.pitch;
        }
        ensure!(
            (0.5..=2.).contains(&r.tempo),
            "Темп {:.2}× выходит за диапазон 0,5–2×. Измени границы или длительность дубля",
            r.tempo
        );
        if !(0.8..=1.25).contains(&r.tempo) {
            r.warnings
                .push("Сильное изменение темпа. Проверь естественность речи".into());
        }
        let n = if fit {
            e.end - e.start
        } else {
            (src.len() as f64 / r.tempo).round() as usize
        };
        ensure!(n <= LIMIT, "Слишком длинная запись после растяжения");
        if e.mode == "replace" && e.match_pitch {
            let source_pcm = src
                .iter()
                .map(|&v| (v * 32768.).round() as i16)
                .collect::<Vec<_>>();
            match (
                crate::delivery::median_voice(&old[e.start..e.end]),
                crate::delivery::median_voice(&source_pcm),
            ) {
                (Some(a), Some(b)) => {
                    let correction = 12. * (a as f64 / b as f64).log2();
                    if correction.abs() <= 7. {
                        r.pitch = (r.pitch + correction.clamp(-2., 2.)).clamp(-12., 12.);
                    } else {
                        r.warnings
                            .push("Большая разница тона. Оставлена ручная настройка".into());
                    }
                }
                _ => r
                    .warnings
                    .push("Мало голосового звука для автоподстройки тона".into()),
            }
        }
        let audio = stretch(temp.path(), src, n, &mut r)?;
        let mut audio = place(audio, &old, e, &mut r)?;
        if e.mode != "move" {
            volume(&mut audio, &old[e.start..e.end], e, &mut r);
        }
        for (dst, s) in new[r.dst_start..r.dst_end].iter_mut().zip(audio) {
            *dst = (s * 32768.).round() as i16;
        }
    }
    if old != new {
        let shortest = (e.end - e.start).min(r.dst_end - r.dst_start);
        ensure!(shortest >= 4, "Слишком короткий фрагмент для плавного шва");
        let mut fade = e.fade;
        if fade == 0 {
            let hard = [e.start, e.end, r.dst_start, r.dst_end].iter().any(|&i| {
                if i == 0 || i == old.len() {
                    return false;
                }
                let delta = |j: usize| i32::from(old[j]) - i32::from(new[j]);
                (delta(i) - delta(i - 1)).abs() > 32
            });
            if hard {
                fade = 96.min(shortest / 4);
                r.warnings
                    .push("На резком стыке добавлен короткий плавный переход".into());
            }
        }
        seams(&old, &mut new, &mut r, fade);
    }
    save(out, &new)?;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: usize, n: usize, hz: f64) -> Vec<i16> {
        (0..n)
            .map(|i| (10000. * (std::f64::consts::TAU * hz * i as f64 / rate as f64).sin()) as i16)
            .collect()
    }

    fn run(input: &[i16], donor: Option<&[i16]>, e: Edit) -> Result<(Report, Vec<i16>)> {
        let d = tempfile::tempdir()?;
        let src = d.path().join("исходный дубль.wav");
        let dst = d.path().join("новый дубль.wav");
        let patch = d.path().join("запись.wav");
        save(&src, input)?;
        if let Some(data) = donor {
            save(&patch, data)?;
        }
        let result = render(d.path(), &src, donor.map(|_| patch.as_path()), &dst, &e);
        assert_eq!(input, base_pcm(&src)?);
        assert_eq!(result.is_ok(), dst.is_file());
        let r = result?;
        let out = base_pcm(&dst)?;
        assert_eq!(out.len(), input.len());
        for i in 0..input.len() {
            if !(e.start..e.end).contains(&i) && !(r.dst_start..r.dst_end).contains(&i) {
                assert_eq!(out[i], input[i], "неожиданное изменение отсчёта {i}");
            }
        }
        Ok((r, out))
    }

    #[test]
    fn pitch_match_is_opt_in_and_limited() -> Result<()> {
        let tone = |hz: f64| {
            (0..RATE)
                .map(|i| {
                    (12000. * (std::f64::consts::TAU * i as f64 * hz / RATE as f64).sin()) as i16
                })
                .collect::<Vec<_>>()
        };
        let base = tone(200.);
        let donor = tone(250.);
        let edit = Edit {
            start: 0,
            end: RATE,
            fade: 120,
            ..Edit::default()
        };
        let plain = run(&base, Some(&donor), edit.clone())?;
        assert_eq!(plain.0.pitch, 0.);
        let (report, shifted) = run(
            &base,
            Some(&donor),
            Edit {
                match_pitch: true,
                ..edit
            },
        )?;
        assert!((report.pitch + 2.).abs() < 0.01);
        assert!((216..=230).contains(&crate::delivery::median_voice(&shifted).unwrap()));
        Ok(())
    }

    #[test]
    fn defaults_and_destructive_bounds() -> Result<()> {
        let e: Edit = serde_json::from_str(r#"{"mode":"adjust","start":4,"end":10}"#)?;
        assert_eq!(e.tempo, 1.);
        let pcm = vec![i16::MIN; 20];
        assert_eq!(run(&pcm, None, e.clone())?.1, pcm);
        for bad in [
            Edit {
                start: 10,
                ..e.clone()
            },
            Edit {
                end: usize::MAX,
                ..e.clone()
            },
            Edit {
                pitch: f64::NAN,
                ..e.clone()
            },
            Edit {
                offset: i64::MIN,
                ..e.clone()
            },
            Edit {
                tempo: 0.,
                ..e.clone()
            },
            Edit {
                pitch: 3.,
                ..e.clone()
            },
            Edit {
                end: 5,
                mode: "mute".into(),
                ..e.clone()
            },
        ] {
            assert!(run(&pcm, None, bad).is_err());
        }
        let dir = tempfile::tempdir()?;
        let base = dir.path().join("test.wav");
        save(&base, &pcm)?;
        assert!(render(dir.path(), &base, None, &base, &e).is_err());
        assert_eq!(base_pcm(&base)?, pcm);
        Ok(())
    }

    #[test]
    fn mute_preserves_edges_and_gain_is_limited() -> Result<()> {
        let pcm = vec![20000; 2000];
        let e = Edit {
            mode: "mute".into(),
            start: 200,
            end: 1800,
            fade: 120,
            ..Edit::default()
        };
        let (_, muted) = run(&pcm, None, e.clone())?;
        assert_eq!(muted[200], 20000);
        assert_eq!(muted[1799], 20000);
        assert!(muted[320..1680].iter().all(|&s| s == 0));
        let (r, boosted) = run(
            &pcm,
            None,
            Edit {
                mode: "adjust".into(),
                gain: 20.,
                ..e
            },
        )?;
        assert!(r.gain < 5. && !r.warnings.is_empty());
        assert!(boosted[1000] > 30000 && boosted[1000] < i16::MAX);
        Ok(())
    }

    #[test]
    fn move_respects_gaps_and_other_speakers() -> Result<()> {
        let mut pcm = vec![0; 6000];
        pcm[500..1500].fill(2000);
        pcm[2000..2800].fill(-12000);
        let e = Edit {
            mode: "move".into(),
            start: 500,
            end: 1500,
            offset: 3000,
            ..Edit::default()
        };
        let (r, moved) = run(&pcm, None, e.clone())?;
        assert_eq!((r.dst_start, r.dst_end), (3500, 4500));
        assert_eq!(moved[1000], 0);
        assert_eq!(moved[4000], 2000);
        assert_eq!(moved[2000..2800], pcm[2000..2800]);
        assert!(
            run(
                &pcm,
                None,
                Edit {
                    offset: 600,
                    ..e.clone()
                }
            )
            .is_err()
        );
        let (_, left) = run(&pcm, None, Edit { offset: -300, ..e })?;
        assert_eq!(left[450], 2000);
        assert_eq!(left[1300], 0);
        Ok(())
    }

    #[test]
    fn partial_replacement_cannot_drop_words() -> Result<()> {
        let pcm = vec![4000; 8000];
        let mut donor = vec![0; 4000];
        donor[1000..3000].fill(-2000);
        let e = Edit {
            start: 2500,
            end: 5500,
            src_start: 500,
            src_end: 3500,
            normalize: true,
            ..Edit::default()
        };
        let (r, x) = run(&pcm, Some(&donor), e.clone())?;
        assert!((r.gain - 6.02).abs() < 0.1);
        assert_eq!((r.src_start, r.src_end), (500, 3500));
        assert_eq!(x[4000], -4000);
        assert_eq!(x[2800], 0);
        assert_eq!(x[5200], 0);
        assert!(
            run(
                &pcm,
                Some(&donor),
                Edit {
                    offset: 501,
                    ..e.clone()
                }
            )
            .is_err()
        );
        assert!(
            run(
                &pcm,
                Some(&donor),
                Edit {
                    offset: -501,
                    ..e.clone()
                }
            )
            .is_err()
        );
        let (r, x) = run(
            &pcm,
            Some(&donor),
            Edit {
                offset: 500,
                ..e.clone()
            },
        )?;
        assert_eq!(r.dst_start, 3000);
        assert_eq!(x[3700], -4000);
        assert!(run(&pcm, Some(&donor), Edit { src_end: 4001, ..e }).is_err());
        Ok(())
    }

    #[test]
    fn trim_keeps_margins_and_never_compresses_overlong_donor() -> Result<()> {
        let pcm = vec![0; 18000];
        let mut donor = vec![0; 16000];
        donor[4000..12000].fill(2000);
        let edit = Edit {
            start: 1000,
            end: 16000,
            trim: true,
            offset: 800,
            ..Edit::default()
        };
        let (r, out) = run(&pcm, Some(&donor), edit.clone())?;
        assert_eq!((r.src_start, r.src_end), (4000 - 720, 12000 + 1440));
        assert_eq!((r.dst_start, r.dst_end), (1800, 1800 + 8000 + 2160));
        assert_eq!(out.iter().filter(|&&s| s == 2000).count(), 8000);
        assert!(
            run(
                &pcm,
                Some(&donor),
                Edit {
                    end: 3000,
                    fit: true,
                    ..edit.clone()
                }
            )
            .is_err()
        );
        assert!(run(&pcm, Some(&pcm), edit).is_err());
        Ok(())
    }

    #[test]
    fn adjust_then_shift_only_uses_the_silent_gap() -> Result<()> {
        let mut pcm = vec![0; 36000];
        pcm[3000..17400].copy_from_slice(&tone(48000, 14400, 440.));
        let edit = Edit {
            start: 3000,
            end: 17400,
            mode: "adjust".into(),
            tempo: 0.75,
            gain: -6.,
            offset: 480,
            fade: 120,
            ..Edit::default()
        };
        let (r, out) = run(&pcm, None, edit)?;
        assert_eq!((r.dst_start, r.dst_end), (3480, 22680));
        assert!(out[6000..18000].iter().all(|s| s.unsigned_abs() < 6600));
        let hz = out[6000..18000]
            .windows(2)
            .filter(|x| x[0] <= 0 && x[1] > 0)
            .count()
            * 4;
        assert!((428..=452).contains(&hz), "фактическая частота {hz}");
        Ok(())
    }

    #[test]
    #[ignore = "set SPLICE_SAMPLE to a synthetic 2.4 s TTS WAV"]
    fn synthetic_speech() -> Result<()> {
        let path = std::env::var_os("SPLICE_SAMPLE").context("SPLICE_SAMPLE")?;
        let temp = tempfile::tempdir()?;
        let base = temp.path().join("base.wav");
        let out = temp.path().join("out.wav");
        let pcm = tone(48000, 185000, 220.);
        save(&base, &pcm)?;
        let e = Edit {
            start: 32000,
            end: 32000 + 91461,
            fit: true,
            normalize: true,
            trim: true,
            fade: 240,
            ..Edit::default()
        };
        let r = render(temp.path(), &base, Some(Path::new(&path)), &out, &e)?;
        let data = base_pcm(&out)?;
        assert_eq!(data.len(), pcm.len());
        assert_eq!(data[..e.start], pcm[..e.start]);
        assert_eq!(data[e.end..], pcm[e.end..]);
        assert!(level(&floats(&data[e.start..e.end])).is_some());
        println!("{r:?}");
        Ok(())
    }

    #[test]
    fn pitch_on_a_voiced_selection_preserves_edges() -> Result<()> {
        let pcm = tone(48000, 48000, 440.);
        for n in [4800, 9600, 19200, 38400] {
            let e = Edit {
                mode: "adjust".into(),
                start: 4800,
                end: 4800 + n,
                pitch: 2.,
                fade: 240,
                ..Edit::default()
            };
            let (r, x) = run(&pcm, None, e)?;
            assert_eq!(r.dst_end, 4800 + n);
            assert_eq!(x[4800], pcm[4800]);
            assert_eq!(x[4799 + n], pcm[4799 + n]);
            let hz = x[4800 + n / 5..4800 + 4 * n / 5]
                .windows(2)
                .filter(|x| x[0] <= 0 && x[1] > 0)
                .count()
                * 48000
                * 5
                / (n * 3);
            assert!((475..=515).contains(&hz), "фактический тон {hz}");
        }
        Ok(())
    }

    #[test]
    fn resample_44100_and_fit_with_pitch_preserve_time_and_words() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let base = dir.path().join("base.wav");
        let patch = dir.path().join("tts.wav");
        let out = dir.path().join("out.wav");
        let repeat = dir.path().join("repeat.wav");
        let pcm = tone(48000, 48000, 120.);
        save(&base, &pcm)?;
        let mut writer = hound::WavWriter::create(
            &patch,
            hound::WavSpec {
                sample_rate: 44100,
                ..wav_spec()
            },
        )?;
        let mut donor = tone(44100, 26460, 440.);
        donor[..4410].fill(0);
        donor[22050..].fill(0);
        for x in donor {
            writer.write_sample(x)?;
        }
        writer.finalize()?;
        let e = Edit {
            start: 12000,
            end: 36000,
            fit: true,
            tempo: 1.55,
            offset: 2400,
            pitch: 4.,
            fade: 240,
            ..Edit::default()
        };
        let r = render(dir.path(), &base, Some(&patch), &out, &e)?;
        assert_eq!((r.dst_start, r.dst_end, r.src_end), (12000, 36000, 28800));
        assert_eq!(r.tempo, 1.2);
        let data = base_pcm(&out)?;
        assert_eq!(data.len(), 48000);
        assert_eq!(data[..12000], pcm[..12000]);
        assert_eq!(data[36000..], pcm[36000..]);
        let hz = data[19200..28800]
            .windows(2)
            .filter(|x| x[0] <= 0 && x[1] > 0)
            .count()
            * 5;
        assert!((530..=580).contains(&hz), "фактический тон {hz}");
        render(dir.path(), &base, Some(&patch), &repeat, &e)?;
        assert_eq!(data, base_pcm(&repeat)?);
        Ok(())
    }
}
