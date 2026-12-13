//! Assemble independently spoken radio fragments at 48 kHz. Only the quiet
//! margins may overlap. The voiced spans keep their original sample positions
//! relative to one another within each fragment, including internal pauses.

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::f32::consts::FRAC_PI_2;

pub mod fit;

const MS: usize = 48;
const BLOCK: usize = 2 * MS;

#[derive(Debug, Clone)]
pub struct Joined {
    pub audio: Vec<f32>,
    pub joins: Vec<Join>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Join {
    /// Midpoint of the overlap, or of any inserted silence, in output samples.
    pub at: usize,
    /// Heuristic review priority, 0 (low) to 1 (high), not a probability.
    pub risk: f32,
    /// Distance between detected active spans, including the overlap once.
    pub gap_ms: u32,
    /// Absolute difference between output samples at and before `at`.
    pub jump: f32,
    pub crossfade_ms: f32,
    pub silence_ms: f32,
    pub left_trim_ms: f32,
    pub right_trim_ms: f32,
    /// Remaining difference in active levels after matching.
    pub level_delta_db: f32,
    pub noise_delta_db: f32,
    /// Edge energy relative to normal speech before applying the fades.
    pub edge_ratio: f32,
}

struct Shape {
    start: usize,
    end: usize,
    level: f32,
    gain: f32,
    head: f32,
    tail: f32,
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32).sqrt()
}

fn db(amplitude: f32) -> f32 {
    amplitude.max(1e-6).log10() * 20.
}

fn floor(values: &mut [f32]) -> f32 {
    let index = values.len() / 10;
    *values.select_nth_unstable_by(index, f32::total_cmp).1
}

// Some encoders leave a quiet impulse at the very first or last sample.
// Ignore it only at the physical file edge, with 32 ms of silence between
// the impulse and the next sound. Interior consonants are never filtered.
fn edge_impulse(blocks: impl Iterator<Item = f32>, threshold: f32, level: f32) -> usize {
    let limit = (level * 0.1).min(0.008);
    let mut edge = blocks.take(20);
    if edge.by_ref().take(4).all(|x| x < limit) && edge.all(|x| x < threshold) {
        4
    } else {
        0
    }
}

fn describe(samples: &[f32]) -> Result<Shape> {
    ensure!(samples.len() >= BLOCK, "fragment shorter than 2 ms");
    ensure!(
        samples.iter().all(|v| (-1.0..=1.0).contains(v)),
        "invalid PCM sample"
    );
    // Exclude long silence when estimating the speech level. A single loud
    // plosive should not determine the gain applied to a whole sentence.
    let mut levels: Vec<_> = samples.chunks(20 * MS).map(rms).collect();
    let peak = levels.iter().copied().fold(0., f32::max);
    ensure!(peak >= 0.00025, "silent fragment");
    levels.retain(|&v| v >= peak * 0.1);
    let index = levels.len() * 3 / 5;
    let level = *levels.select_nth_unstable_by(index, f32::total_cmp).1;
    // Estimate both ends independently. Cap the threshold even if speech
    // reaches the edge, so that a voiced onset isn't mistaken for room tone.
    let blocks: Vec<_> = samples.chunks(BLOCK).map(rms).collect();
    let n = blocks.len().min(80);
    let head = floor(&mut blocks[..n].to_vec());
    let tail = floor(&mut blocks[blocks.len() - n..].to_vec());
    let threshold = |noise: f32| (noise * 2.).clamp(0.00025, (level * 0.035).clamp(0.00025, 0.006));
    let window = if blocks.len() > 40 {
        let a = edge_impulse(blocks.iter().copied(), threshold(head), level);
        let b = edge_impulse(blocks.iter().rev().copied(), threshold(tail), level);
        a..blocks.len() - b
    } else {
        0..blocks.len()
    };
    let start = window
        .clone()
        .find(|&i| blocks[i] >= threshold(head))
        .unwrap_or(0)
        * BLOCK;
    let end = window
        .rev()
        .find(|&i| blocks[i] >= threshold(tail))
        .map_or(samples.len(), |i| ((i + 1) * BLOCK).min(samples.len()));
    Ok(Shape {
        start,
        end,
        level,
        gain: 1.,
        head,
        tail,
    })
}

struct Seam {
    tail: usize,
    head: usize,
    overlap: usize,
    silence: usize,
}

fn plan(left: &[f32], right: &[f32], gap: usize) -> Seam {
    let tail = left.len().min(gap);
    let head = right.len().min(gap);
    let overlap = (tail + head).saturating_sub(gap).min(16 * MS);
    if overlap < BLOCK {
        let head = head.min(gap - tail);
        return Seam {
            tail,
            head,
            overlap: 0,
            silence: gap - tail - head,
        };
    }
    // Search near the middle of the requested gap. Prefer low-energy
    // windows with matching midpoints, retaining natural background sound.
    let low = gap - head;
    let high = tail - overlap;
    let center = ((gap - overlap) / 2).clamp(low, high);
    let cost = |offset: usize| {
        let a = &left[offset..offset + overlap];
        let start = right.len() - (gap - offset);
        let b = &right[start..start + overlap];
        rms(a) + rms(b) + (a[overlap / 2] - b[overlap / 2]).abs() * 0.25
    };
    let mut offset = center;
    let mut best = cost(center);
    for candidate in
        (low.max(center.saturating_sub(12 * MS))..=high.min(center + 12 * MS)).step_by(MS / 2)
    {
        let score = cost(candidate);
        if score < best {
            offset = candidate;
            best = score;
        }
    }
    Seam {
        tail: offset + overlap,
        head: gap - offset,
        overlap,
        silence: 0,
    }
}

fn fade(samples: &mut [f32], handle: usize, overlap: usize, from_end: bool) {
    // Equal-power for overlapping room tone, a raised cosine to/from silence.
    // If speech is hard cut, protect it with at most a 2 ms end correction.
    let len = if overlap > 0 {
        overlap
    } else {
        handle.clamp(BLOCK, 12 * MS).min(samples.len().div_ceil(2))
    };
    for i in 0..len {
        let w = (FRAC_PI_2 * i as f32 / len.saturating_sub(1).max(1) as f32).sin();
        let index = if from_end { samples.len() - 1 - i } else { i };
        samples[index] *= if overlap > 0 { w } else { w * w };
    }
}

/// Join normalized mono PCM at 48 kHz. Pass exactly one desired gap per
/// adjacent pair. Durations refer to detected speech boundaries, not files.
/// A single fragment also gets its excess margins removed and ends faded.
pub fn assemble(parts: &[Vec<f32>], gaps_ms: &[u32]) -> Result<Joined> {
    ensure!(!parts.is_empty(), "no radio fragments");
    ensure!(
        gaps_ms.len() == parts.len() - 1,
        "expected one gap per join"
    );
    let total = parts.iter().map(|p| p.len() as u64).sum::<u64>()
        + gaps_ms.iter().map(|&g| g as u64 * MS as u64).sum::<u64>();
    ensure!(total <= 600 * 48_000, "radio assembly exceeds 10 minutes");
    let mut spans = parts
        .iter()
        .enumerate()
        .map(|(i, part)| describe(part).with_context(|| format!("radio fragment {i}")))
        .collect::<Result<Vec<_>>>()?;
    let mut levels: Vec<_> = spans.iter().map(|s| db(s.level)).collect();
    levels.sort_unstable_by(f32::total_cmp);
    let target = (levels[levels.len() / 2] + levels[(levels.len() - 1) / 2]) * 0.5;
    for span in &mut spans {
        let change = ((target - db(span.level)) * 0.8).clamp(-5., 5.);
        span.gain = 10f32.powf(change / 20.);
    }
    let seams: Vec<_> = gaps_ms
        .iter()
        .enumerate()
        .map(|(i, &gap)| {
            plan(
                &parts[i][spans[i].end..],
                &parts[i + 1][..spans[i + 1].start],
                gap as usize * MS,
            )
        })
        .collect();
    let mut audio = Vec::with_capacity(total as usize);
    let mut joins = Vec::with_capacity(seams.len());
    for (i, (part, span)) in parts.iter().zip(&spans).enumerate() {
        let previous = i.checked_sub(1).map(|p| &seams[p]);
        let next = seams.get(i);
        let head = previous.map_or(span.start.min(16 * MS), |s| s.head);
        let tail = next.map_or((part.len() - span.end).min(24 * MS), |s| s.tail);
        let mut buf: Vec<_> = part[span.start - head..span.end + tail]
            .iter()
            .map(|x| x * span.gain)
            .collect();
        fade(&mut buf, head, previous.map_or(0, |s| s.overlap), false);
        fade(&mut buf, tail, next.map_or(0, |s| s.overlap), true);
        if let Some(seam) = previous {
            let left = &spans[i - 1];
            let old = &parts[i - 1];
            audio.resize(audio.len() + seam.silence, 0.);
            let pos = audio.len() - seam.overlap;
            let at = pos + seam.overlap / 2 - seam.silence / 2;
            for (dst, src) in audio[pos..].iter_mut().zip(&buf) {
                *dst += src;
            }
            audio.extend_from_slice(&buf[seam.overlap..]);
            let edge_ratio = (rms(&old[old.len().saturating_sub(3 * MS)..]) / left.level)
                .max(rms(&part[..part.len().min(3 * MS)]) / span.level);
            let level_delta_db = (db(left.level * left.gain) - db(span.level * span.gain)).abs();
            let noise_delta_db =
                (db(left.tail * left.gain).max(-65.) - db(span.head * span.gain).max(-65.)).abs();
            joins.push(Join {
                at,
                gap_ms: gaps_ms[i - 1],
                jump: 0.,
                risk: 0.,
                crossfade_ms: seam.overlap as f32 / MS as f32,
                silence_ms: seam.silence as f32 / MS as f32,
                left_trim_ms: (old.len() - left.end - seam.tail) as f32 / MS as f32,
                right_trim_ms: (span.start - head) as f32 / MS as f32,
                level_delta_db,
                noise_delta_db,
                edge_ratio,
            });
        } else {
            audio.extend_from_slice(&buf);
        }
    }
    // Apply common headroom after gain matching to avoid clipping plosives.
    let peak = audio.iter().map(|x| x.abs()).fold(0., f32::max);
    if peak > 0.985 {
        audio.iter_mut().for_each(|x| *x *= 0.985 / peak);
    }
    for join in &mut joins {
        join.jump = (audio[join.at] - audio[join.at - 1]).abs();
        join.risk = (0.62 * join.edge_ratio.min(1.)
            + 0.18 * (join.level_delta_db / 8.).min(1.)
            + 0.11 * (join.noise_delta_db / 15.).min(1.)
            + 0.35 * (join.jump / 0.01).min(1.))
        .min(1.);
    }
    Ok(Joined { audio, joins })
}

#[cfg(test)]
mod tests;
