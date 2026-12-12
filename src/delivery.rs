//! Compare the timing, relative pitch and loudness of two equally long takes.
//! All measures are acoustic proxies, not estimates of an emotional state.
//! The stored contour stays bounded regardless of the recording's duration.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::Path;

const HOP: usize = 960; // 20 ms at 48 kHz
const BINS: usize = 64;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Delivery {
    pub original: Profile,
    pub take: Profile,
    pub timing: f64,
    pub contour: Option<f64>,
    pub dynamics: Option<f64>,
    pub mismatch_ms: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Profile {
    pub duration_ms: u32,
    pub start_ms: Option<u32>,
    pub end_ms: Option<u32>,
    pub active_ms: u32,
    pub pauses: u32,
    pub pause_ms: u32,
    pub median_hz: Option<u16>,
    pub range_st: Option<f64>,
    pub range_db: Option<f64>,
    // One point per shared time bin. Null means no reliable measurement.
    // Tenths of a semitone relative to the speaker's own median.
    pub pitch: Vec<Option<i16>>,
    // Decibels relative to the median active frame, excluding long pauses.
    pub energy: Vec<Option<i16>>,
}

pub fn compare(original: &Path, ready: &Path) -> Result<Delivery> {
    let a = crate::audio::read(original)?;
    let n = a.len();
    let first = analyse(&a);
    drop(a);
    let b = crate::audio::read(ready)?;
    ensure!(n == b.len(), "Для оценки подачи нужны дорожки одной длины");
    Ok(pair(first, analyse(&b), n))
}

struct Analysis {
    profile: Profile,
    active: Vec<bool>,
}

fn quantile(sorted: &[f64], percent: usize) -> f64 {
    sorted[(sorted.len() - 1) * percent / 100]
}

fn db(samples: &[i16]) -> f64 {
    let mut sum = 0.;
    let mut power = 0.;
    for &s in samples {
        let x = f64::from(s) / 32768.;
        sum += x;
        power += x * x;
    }
    let n = samples.len() as f64;
    10. * (power / n - (sum / n).powi(2)).max(1e-12).log10()
}

// DC is removed, groups of eight samples are averaged, then normalized
// autocorrelation over equal-length lag pairs at 6 kHz. The earliest
// convincing maximum avoids reporting a multiple of the true period.
fn frequency(samples: &[i16], center: usize) -> Option<f64> {
    const N: usize = 240;
    const LO: usize = 14;
    const HI: usize = 92;
    let start = center
        .saturating_sub(N * 4)
        .min(samples.len().checked_sub(N * 8)?);
    let mut x = [0.; N];
    for (out, window) in x.iter_mut().zip(samples[start..].as_chunks::<8>().0) {
        *out = window.iter().map(|&s| f64::from(s)).sum::<f64>() / 8.;
    }
    let dc = x.iter().sum::<f64>() / N as f64;
    for v in &mut x {
        *v -= dc;
    }
    let mut r = [0.; HI + 2];
    for lag in LO - 1..=HI + 1 {
        let (mut xy, mut xx, mut yy) = (0., 0., 0.);
        // Center the overlap inside the measurement window.
        let base = (HI + 1 - lag) / 2;
        for i in base..base + N - HI - 1 {
            let (a, b) = (x[i], x[i + lag]);
            xy += a * b;
            xx += a * a;
            yy += b * b;
        }
        r[lag] = xy / (xx * yy).sqrt().max(1.);
    }
    let peak = r[LO..=HI].iter().copied().fold(0., f64::max);
    let lag = (LO..=HI)
        .find(|&k| r[k] >= (peak * 0.9).max(0.65) && r[k] >= r[k - 1] && r[k] > r[k + 1])?;
    let (a, b, c) = (r[lag - 1], r[lag], r[lag + 1]);
    let offset = 0.5 * (a - c) / (a - 2. * b + c);
    let hz = 6000. / (lag as f64 + offset);
    (65.0..=425.0).contains(&hz).then_some(hz)
}

fn ms(samples: usize) -> u32 {
    ((samples + 24) / 48) as u32
}

pub(crate) fn median_voice(pcm: &[i16]) -> Option<u16> {
    if pcm.len() < 9600 {
        return None;
    }
    let profile = analyse(pcm).profile;
    if profile.active_ms < 160 {
        return None;
    }
    profile.median_hz
}
fn analyse(pcm: &[i16]) -> Analysis {
    let levels: Vec<_> = pcm.chunks(HOP).map(db).collect();
    let n = levels.len();
    let mut sorted = levels.clone();
    sorted.sort_unstable_by(f64::total_cmp);
    let threshold = (quantile(&sorted, 90) - 30.)
        .max(sorted[n - 1] - 42.)
        .max(-52.);
    let mut active: Vec<_> = levels.iter().map(|&x| x >= threshold).collect();
    let first = active.iter().position(|&x| x);
    let last = active.iter().rposition(|&x| x);
    let (mut pauses, mut pause_ms) = (0, 0);
    if let (Some(first), Some(last)) = (first, last) {
        let mut start = first;
        for i in first..=last {
            if active[i] {
                if i - start >= 6 {
                    pauses += 1;
                    pause_ms += ms((i - start) * HOP);
                } else {
                    active[start..i].fill(true);
                }
                start = i + 1;
            }
        }
    }
    sorted.retain(|&x| x >= threshold);
    let range_db =
        (sorted.len() >= 5).then(|| (quantile(&sorted, 90) - quantile(&sorted, 10)).round());
    let center_db = if sorted.is_empty() {
        0.
    } else {
        quantile(&sorted, 50)
    };
    let bins = n.min(BINS);
    let mut energy = Vec::with_capacity(bins);
    let mut hz_by_bin = Vec::with_capacity(bins);
    for bin in 0..bins {
        let start = bin * n / bins;
        let end = (bin + 1) * n / bins;
        let dbs = &levels[start..end];
        let mut audible: Vec<f64> = dbs.iter().copied().filter(|&x| x >= threshold).collect();
        audible.sort_unstable_by(f64::total_cmp);
        energy.push(
            (audible.len() * 2 >= dbs.len())
                .then(|| (quantile(&audible, 50) - center_db).round() as i16),
        );
        let mut hz = Vec::with_capacity(3);
        let probes = dbs.len().min(3);
        for i in 0..probes {
            let k = start + (2 * i + 1) * dbs.len() / (2 * probes);
            if levels[k] >= threshold
                && let Some(f) = frequency(pcm, k * HOP + HOP / 2)
            {
                hz.push(f);
            }
        }
        hz.sort_unstable_by(f64::total_cmp);
        hz_by_bin.push((!hz.is_empty()).then(|| quantile(&hz, 50)));
    }
    // A one-frame octave error breaks the graph more honestly than drawing
    // a spurious glissando. Genuine long-distance jumps stay unconstrained.
    if n <= bins * 4 {
        let raw = hz_by_bin.clone();
        for (i, dst) in hz_by_bin.iter_mut().enumerate() {
            let Some(current) = raw[i] else { continue };
            let supported = (i.saturating_sub(1)..=(i + 1).min(bins - 1)).any(|k| {
                k != i && raw[k].is_some_and(|hz| (hz / current).log2().abs() * 12. <= 7.)
            });
            if !supported {
                *dst = None;
            }
        }
    }
    let mut voiced: Vec<f64> = hz_by_bin.iter().copied().flatten().collect();
    voiced.sort_unstable_by(f64::total_cmp);
    let median = (voiced.len() >= 5).then(|| quantile(&voiced, 50));
    let range_st = median
        .map(|_| (120. * (quantile(&voiced, 90) / quantile(&voiced, 10)).log2()).round() / 10.);
    let pitch = hz_by_bin
        .into_iter()
        .map(|f| {
            f.zip(median)
                .map(|(f, mid)| (120. * (f / mid).log2()).round() as i16)
        })
        .collect();
    let start_ms = first.map(|i| ms(i * HOP));
    let end_ms = last.map(|i| ms(((i + 1) * HOP).min(pcm.len())));
    let active_ms = end_ms.unwrap_or(0) - start_ms.unwrap_or(0) - pause_ms;
    let profile = Profile {
        duration_ms: ms(pcm.len()),
        start_ms,
        end_ms,
        active_ms,
        pauses,
        pause_ms,
        median_hz: median.map(|v| v.round() as u16),
        range_st,
        range_db,
        pitch,
        energy,
    };
    Analysis { profile, active }
}

fn proximity(a: &[Option<i16>], b: &[Option<i16>], scale: f64) -> Option<f64> {
    let mut error = 0.;
    let mut count = 0;
    for (x, y) in a.iter().zip(b) {
        if let (Some(x), Some(y)) = (x, y) {
            error += (f64::from(x.abs_diff(*y)) / scale).min(1.);
            count += 1;
        }
    }
    (count >= 5).then(|| 1. - error / count as f64)
}

fn pair(a: Analysis, b: Analysis, n: usize) -> Delivery {
    let mut union = 0;
    let mut mismatch = 0;
    for (i, (&x, &y)) in a.active.iter().zip(&b.active).enumerate() {
        if x || y {
            let len = HOP.min(n - i * HOP);
            union += len;
            if x != y {
                mismatch += len;
            }
        }
    }
    let timing = if union == 0 {
        0.
    } else {
        1. - mismatch as f64 / union as f64
    };
    Delivery {
        timing,
        mismatch_ms: ms(mismatch),
        contour: proximity(&a.profile.pitch, &b.profile.pitch, 60.),
        dynamics: proximity(&a.profile.energy, &b.profile.energy, 12.),
        original: a.profile,
        take: b.profile,
    }
}

// Normalization stays aligned with asr::words. A bounded two-row Levenshtein
// matrix prevents pathological project files from monopolizing the UI.
fn word_match(expected: &str, heard: &str) -> f64 {
    let (a, b) = (crate::asr::words(expected), crate::asr::words(heard));
    if a.is_empty() || a.len().max(b.len()) > 512 {
        return 0.;
    }
    (1. - edits(&a, &b) as f64 / a.len() as f64).max(0.)
}
pub(crate) fn edits(a: &[String], b: &[String]) -> usize {
    let mut prev = (0..=b.len()).collect::<Vec<usize>>();
    let mut next = vec![0; b.len() + 1];
    for (i, word) in a.iter().enumerate() {
        next[0] = i + 1;
        for (j, guess) in b.iter().enumerate() {
            next[j + 1] = (prev[j] + usize::from(word != guess)).min(1 + prev[j + 1].min(next[j]));
        }
        std::mem::swap(&mut prev, &mut next);
    }
    prev[b.len()]
}

fn unit(x: f64) -> f64 {
    if x.is_finite() { x.clamp(0., 1.) } else { 0. }
}

/// Editorial points, not probability. Missing measurements award no points.
/// The UI labels unverified words separately. See docs/delivery.md.
pub fn rank(t: &crate::catalog::Take) -> f64 {
    let words = t.transcript.as_ref().map_or(0., |r| {
        if r.exact && !t.draft.text.trim().is_empty() {
            40.
        } else {
            25. * word_match(&t.draft.text, &r.text)
        }
    });
    let voice = if let Some(p) = &t.profile {
        unit(p.percent / 100.)
    } else if let Some(s) = &t.similarity {
        let weight = 0.5 + 0.5 * unit(s.active_ms as f64 / 2000.);
        unit(s.cosine) * weight
    } else {
        0.
    };
    let tempo = unit(1. - t.ratio.log2().abs());
    let delivery = t.delivery.as_ref().map_or(0., |d| {
        13. * unit(d.timing)
            + 7. * unit(d.contour.unwrap_or(0.))
            + 5. * unit(d.dynamics.unwrap_or(0.))
    });
    let score = words + 25. * voice + 10. * tempo + delivery;
    (score.clamp(0., 100.) * 10.).round() / 10.
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(f: f64, frames: usize) -> Vec<i16> {
        (0..frames * HOP)
            .map(|i| (16_000. * (std::f64::consts::TAU * f * i as f64 / 48_000.).sin()) as i16)
            .collect()
    }

    #[test]
    fn pitch_is_relative_and_mute_sections_have_no_pitch() {
        let low = tone(100., 22);
        let mut high = tone(200., 22);
        for sample in &mut high {
            *sample /= 4;
        }
        let d = pair(analyse(&low), analyse(&high), low.len());
        assert_eq!(d.original.median_hz, Some(100));
        assert_eq!(d.take.median_hz, Some(200));
        assert_eq!(d.contour, Some(1.));
        assert_eq!(d.dynamics, Some(1.));
        let silence = analyse(&vec![500; low.len()]);
        assert_eq!(silence.profile.start_ms, None);
        assert!(silence.profile.pitch.iter().all(Option::is_none));
        let empty = pair(analyse(&low), silence, low.len());
        assert_eq!(empty.contour, None);
        assert_eq!(empty.dynamics, None);
        assert_eq!(empty.timing, 0.);
    }

    #[test]
    fn lifted_and_falling_tones_are_distinguishable() {
        let mut a = tone(120., 12);
        a.extend(tone(200., 12));
        let b: Vec<_> = a.iter().rev().copied().collect();
        let d = pair(analyse(&a), analyse(&b), a.len());
        assert!(d.original.range_st.unwrap() > 8.);
        assert!(d.contour.unwrap() < 0.1);
        assert_eq!(d.timing, 1.);
    }

    #[test]
    fn shift_and_pauses_are_measured_before_compression() {
        let a = tone(200., 80);
        let mut b = a.clone();
        b[..5 * HOP].fill(0);
        b[13 * HOP..18 * HOP].fill(0);
        b[30 * HOP..36 * HOP].fill(0);
        b[51 * HOP..61 * HOP].fill(0);
        b[75 * HOP..].fill(0);
        let d = pair(analyse(&a), analyse(&b), a.len());
        assert_eq!(d.take.pitch.len(), 64);
        assert_eq!(d.take.start_ms, Some(100));
        assert_eq!(d.take.end_ms, Some(1500));
        assert_eq!(d.take.pauses, 2);
        assert_eq!(d.take.pause_ms, 320);
        assert_eq!(d.take.active_ms, 1080);
        assert_eq!(d.mismatch_ms, 520);
        assert!((d.timing - 1080. / 1600.).abs() < 0.0001);
        assert!(analyse(&[0]).profile.median_hz.is_none());
    }

    #[test]
    fn word_edits_cost_points_and_missing_evidence_never_wins() {
        assert_eq!(word_match("Я всё вижу", "я все вижу!"), 1.);
        assert_eq!(word_match("я вижу тебя здесь", "я вижу здесь"), 0.75);
        assert_eq!(
            word_match("я вижу тебя здесь", "я не вижу тебя здесь"),
            0.75
        );
        assert_eq!(word_match("я вижу тебя здесь", "я вижу тебя там"), 0.75);
        let mut t: crate::catalog::Take = serde_json::from_value(serde_json::json!({
            "id":"a", "source":"WAV", "draft":{"text":"я вижу тебя здесь"},
            "metrics":{"samples":48000,"peak":-1.0,"rms":-22.0,"lead_ms":0,"tail_ms":0},
            "created":1,"raw_ms":1000,"ratio":1.0,"gain":0.0,"offset":0
        }))
        .unwrap();
        assert_eq!(rank(&t), 10.);
        let a = tone(180., 50);
        t.delivery = Some(pair(analyse(&a), analyse(&a), a.len()));
        t.similarity = Some(crate::similarity::Score {
            cosine: 1.,
            second: None,
            active_ms: 2400,
            version: "test".into(),
        });
        assert_eq!(rank(&t), 60.);
        t.transcript = Some(
            serde_json::from_value(serde_json::json!({
                "exact":false,"model":"test","text":"я вижу тебя там","words":[]
            }))
            .unwrap(),
        );
        assert_eq!(rank(&t), 78.8);
        t.transcript.as_mut().unwrap().exact = true;
        assert_eq!(rank(&t), 100.);
        t.ratio = 0.5;
        assert_eq!(rank(&t), 90.);
    }

    #[test]
    #[ignore = "Set DELIVERY_ORIGINAL and DELIVERY_TAKE to two equal mono PCM16 48 kHz WAV files"]
    fn compare_local_recordings() -> Result<()> {
        let start = std::time::Instant::now();
        let d = compare(
            Path::new(&std::env::var("DELIVERY_ORIGINAL")?),
            Path::new(&std::env::var("DELIVERY_TAKE")?),
        )?;
        eprintln!("{:?} in {:?}", d, start.elapsed());
        Ok(())
    }
}
