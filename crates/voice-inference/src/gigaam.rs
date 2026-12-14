//! GigaAM v4 raw CTC, 16 kHz, periodic Hann, no centering. The frame grid
//! uses the clip duration and the *encoded* length, including blank frames.
use anyhow::{Result, ensure};
use rustfft::{FftPlanner, num_complex::Complex32};
use serde_json::{Value, json};
use std::f32::consts::TAU;

const WINDOW: usize = 320;
const BINS: usize = 64;
const SYMBOLS: &str = " 'abcdefghijklmnopqrstuvwxyzабвгдежзийклмнопрстуфхцчшщъыьэюя";

pub fn features(samples: &[f32]) -> Result<(usize, Vec<f32>)> {
    ensure!(samples.len() >= WINDOW, "Фраза короче 20 мс");
    let frames = samples.windows(WINDOW).step_by(160);
    let count = frames.len();
    let mut out = vec![0.0; BINS * count];
    let mut fft_data = [Complex32::default(); WINDOW];
    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(WINDOW);
    let mut scratch = vec![Complex32::default(); fft.get_inplace_scratch_len()];
    let window: [f32; WINDOW] =
        std::array::from_fn(|i| 0.5 - 0.5 * (TAU * i as f32 / WINDOW as f32).cos());
    let points: [f32; BINS + 2] = std::array::from_fn(|i| {
        700. * ((1. + 8000. / 700f32).powf(i as f32 / (BINS + 1) as f32) - 1.)
    });
    let filters: Vec<Vec<_>> = points
        .windows(3)
        .map(|p| {
            (0..=WINDOW / 2)
                .filter_map(|j| {
                    let f = j as f32 * 50.;
                    let w = ((f - p[0]) / (p[1] - p[0])).min((p[2] - f) / (p[2] - p[1]));
                    (w > 0.).then_some((j, w))
                })
                .collect()
        })
        .collect();
    for (t, frame) in frames.enumerate() {
        for i in 0..WINDOW {
            fft_data[i] = Complex32::new(frame[i] * window[i], 0.);
        }
        fft.process_with_scratch(&mut fft_data, &mut scratch);
        for (m, filter) in filters.iter().enumerate() {
            let energy = filter
                .iter()
                .map(|&(i, w)| fft_data[i].norm_sqr() * w)
                .sum::<f32>();
            out[m * count + t] = energy.clamp(1e-9, 1e9).ln();
        }
    }
    Ok((count, out))
}

pub fn decode(logits: &[f32], frames: usize, samples: usize) -> Result<Value> {
    let alphabet: Vec<_> = SYMBOLS.chars().collect();
    let blank = alphabet.len();
    ensure!(
        frames > 0 && frames <= logits.len() / (blank + 1),
        "Неверное число кадров CTC"
    );
    let step = samples as f64 / 16000. / frames as f64;
    let mut last = blank;
    let mut current = String::new();
    let mut first = 0;
    let mut end = 0;
    let mut words = vec![];
    let mut lines = vec![];
    for (i, scores) in logits.chunks_exact(blank + 1).take(frames).enumerate() {
        ensure!(
            scores.iter().all(|x| x.is_finite()),
            "Некорректный результат CTC"
        );
        let id = (1..=blank).fold(0, |best, j| if scores[j] > scores[best] { j } else { best });
        let repeat = last == id;
        last = id;
        if repeat || id == blank {
            continue;
        }
        let c = alphabet[id];
        if c == ' ' {
            if !current.is_empty() {
                words.push(json!({"text":current,"start":first as f64*step,"end":end as f64*step}));
                lines.push(std::mem::take(&mut current));
            }
        } else {
            if current.is_empty() {
                first = i;
            }
            current.push(c);
            end = i + 1;
        }
    }
    if !current.is_empty() {
        words.push(json!({"text":current,"start":first as f64*step,"end":end as f64*step}));
        lines.push(current);
    }
    Ok(json!({"text":lines.join(" "),"words":words}))
}

#[test]
fn blanks_split_doubled_letters_but_not_words() -> Result<()> {
    assert_eq!(SYMBOLS.chars().count(), 60);
    let mut logits = vec![0.; 8 * 61];
    for (i, id) in [60, 28, 28, 60, 28, 0, 29, 60].into_iter().enumerate() {
        logits[i * 61 + id] = 1.;
    }
    let decoded = decode(&logits, 8, 16000)?;
    assert_eq!(
        decoded,
        json!({"text":"аа б","words":[
        {"text":"аа","start":0.125,"end":0.625},{"text":"б","start":0.75,"end":0.875}]})
    );
    Ok(())
}

#[test]
fn no_padding_at_either_edge() -> Result<()> {
    assert_eq!(features(&[0.; 16000])?.0, 99);
    assert!(features(&[0.; 319]).is_err());
    Ok(())
}
