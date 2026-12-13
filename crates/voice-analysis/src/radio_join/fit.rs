//! Fit an entire radio transmission to its playback window without truncating
//! any voiced material. Only long, low-energy gaps can be shortened directly.

use super::{BLOCK, MS, rms};
use anyhow::{Context, Result, ensure};
use std::io::{self, Write};
use std::ops::Range;
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct Fitted {
    pub audio: Vec<f32>,
    /// Positions in the final, fitted audio at 48 kHz.
    pub cuts: Vec<usize>,
    /// Applied tempo factor after silent margins were compacted.
    pub speed: f32,
    /// Actual trailing zero samples added for an undersized source.
    pub pad_samples: usize,
}

fn quiet(frame: &[f32]) -> bool {
    frame.iter().all(|x| x.abs() < 0.001) && rms(frame) < 0.0004
}

fn removable(src: &[f32], cuts: &[usize]) -> Vec<Range<usize>> {
    let mut runs = Vec::new();
    let mut start = 0;
    let mut cut = 0;
    // Keep the entire blend and the immediate room tone around it.
    for (i, frame) in src.chunks(BLOCK).enumerate() {
        let pos = i * BLOCK;
        while cut < cuts.len() && cuts[cut] + 30 * MS <= pos {
            cut += 1;
        }
        let protected = cut < cuts.len() && cuts[cut] < pos + frame.len() + 30 * MS;
        if protected || !quiet(frame) {
            if start < pos {
                runs.push(start..pos);
            }
            start = pos + frame.len();
        }
    }
    if start < src.len() {
        runs.push(start..src.len());
    }
    let mut ranges = Vec::new();
    for r in runs {
        let allowed = if r.start == 0 {
            0..r.end.saturating_sub(12 * MS)
        } else if r.end == src.len() {
            r.start + 18 * MS..r.end
        } else if r.len() >= 150 * MS {
            // Preserve a natural 120 ms pause and its transitions.
            r.start + 60 * MS..r.end - 60 * MS
        } else {
            continue;
        };
        if !allowed.is_empty() {
            ranges.push(allowed);
        }
    }
    ranges
}

fn compact(src: &[f32], target: usize, cuts: &[usize]) -> (Vec<f32>, Vec<usize>) {
    let mut ranges = removable(src, cuts);
    // Spend excess room at the outer edges first, then the longest pauses.
    ranges.sort_by_key(|r| (r.start > 0 && r.end < src.len(), std::cmp::Reverse(r.len())));
    let mut excess = src.len() - target;
    let mut removed = Vec::new();
    for range in ranges {
        if excess == 0 {
            break;
        }
        let n = excess.min(range.len());
        let pos = if range.start == 0 {
            0
        } else if range.end == src.len() {
            range.end - n
        } else {
            range.start + (range.len() - n) / 2
        };
        removed.push(pos..pos + n);
        excess -= n;
    }
    removed.sort_by_key(|r| r.start);
    let mut audio = Vec::with_capacity(target + excess);
    let mut prev = 0;
    for r in &removed {
        audio.extend_from_slice(&src[prev..r.start]);
        if r.start > 0 && r.end < src.len() {
            // Blend two low-energy handles without changing the saved length.
            let n = 4 * MS;
            let pos = audio.len() - n;
            for i in 0..n {
                let mix = i as f32 / (n - 1) as f32;
                let dst = &mut audio[pos + i];
                *dst += (src[r.end - n + i] - *dst) * mix;
            }
        }
        prev = r.end;
    }
    audio.extend_from_slice(&src[prev..]);
    let cuts = cuts
        .iter()
        .map(|&cut| {
            cut - removed
                .iter()
                .take_while(|r| r.end <= cut)
                .map(|r| r.len())
                .sum::<usize>()
        })
        .collect();
    (audio, cuts)
}

// Use a single stateful transform for the whole sentence. Feeding uncompressed
// float samples through pipes also keeps intermediate files out of the studio.
fn stretch(src: &[f32], speed: f64) -> Result<Vec<f32>> {
    ensure!(speed <= 100., "tempo beyond the Rubber Band range");
    // Rubber Band can delay transients. Give it ~200 ms of context on each
    // side after stretching, so the final syllable is fully flushed.
    let guard = (9_600. * speed).ceil() as usize;
    let filter = format!(
        "adelay={guard}S:all=1,apad=pad_len={guard},rubberband=tempo={speed:.10}:formant=preserved:pitchq=quality"
    );
    let mut cmd = Command::new("ffmpeg");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .args([
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-filter_threads",
            "1",
            "-protocol_whitelist",
            "pipe",
            "-f",
            "f32le",
            "-ac",
            "1",
            "-ar",
            "48000",
            "-i",
            "pipe:0",
            "-af",
            &filter,
            "-f",
            "f32le",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Установи FFmpeg с фильтром rubberband")?;
    let mut input = child.stdin.take().context("FFmpeg stdin")?;
    let stdout = std::thread::scope(|scope| -> Result<_> {
        let sender = scope.spawn(move || -> io::Result<()> {
            let mut chunk = Vec::with_capacity(32_768);
            for block in src.chunks(8192) {
                chunk.clear();
                chunk.extend(block.iter().flat_map(|x| x.to_le_bytes()));
                input.write_all(&chunk)?;
            }
            Ok(())
        });
        let output = child.wait_with_output()?;
        let written = sender
            .join()
            .map_err(|_| anyhow::anyhow!("PCM writer failed"))?;
        ensure!(
            output.status.success(),
            "FFmpeg rubberband: {}",
            String::from_utf8_lossy(&output.stderr)
                .chars()
                .take(400)
                .collect::<String>()
        );
        written?;
        Ok(output.stdout)
    })?;
    let (frames, partial) = stdout.as_chunks::<4>();
    ensure!(partial.is_empty() && !frames.is_empty(), "bad FFmpeg frame");
    let audio: Vec<_> = frames
        .iter()
        .map(|&bytes| f32::from_le_bytes(bytes))
        .collect();
    ensure!(audio.iter().all(|x| x.is_finite()), "bad FFmpeg sample");
    Ok(audio)
}

fn active(src: &[f32]) -> Result<Range<usize>> {
    let peak = src.iter().map(|x| x.abs()).fold(0., f32::max);
    let threshold = (peak * 0.002).clamp(0.0001, 0.0007);
    let first = src
        .iter()
        .position(|x| x.abs() >= threshold)
        .context("no speech")?;
    let last = src
        .iter()
        .rposition(|x| x.abs() >= threshold)
        .context("no speech")?;
    Ok(first..last + 1)
}

fn midpoint(span: &Range<usize>) -> f64 {
    (span.start + span.end) as f64 / 2.
}

fn remap(audio: &[f32], cuts: &[usize], speed: f64, shift: f64) -> Vec<usize> {
    // Rubber Band may move a transient slightly. Keep each join in the nearest
    // quiet region around its predicted position, respecting adjacent joins.
    let mut positions = Vec::with_capacity(cuts.len());
    let mut first = 1;
    let energy = |at: usize| rms(&audio[at.saturating_sub(3 * MS)..(at + 3 * MS).min(audio.len())]);
    for (i, &cut) in cuts.iter().enumerate() {
        let last = audio.len() - (cuts.len() - i);
        let estimate = (((cut as f64 / speed) + shift).round().max(0.) as usize).clamp(first, last);
        let mut best = estimate;
        let mut score = energy(estimate);
        if score > 0.0004 {
            let low = estimate.saturating_sub(20 * MS).max(first);
            let high = (estimate + 20 * MS).min(last);
            for candidate in (low..=high).step_by(MS) {
                let value = energy(candidate) + candidate.abs_diff(estimate) as f32 * 0.000001;
                if value < score {
                    best = candidate;
                    score = value;
                }
            }
        }
        positions.push(best);
        first = best + 1;
    }
    positions
}

/// Fit normalized mono 48 kHz samples to exactly `target` samples.
/// The caller decides how much acceleration is acceptable. No voiced tail is
/// cut to meet a deadline. An undersized signal is padded only at the end.
pub fn fit(samples: &[f32], target: usize, cuts: &[usize]) -> Result<Fitted> {
    const LIMIT: usize = 600 * 48_000;
    ensure!(
        (1..=LIMIT).contains(&samples.len()) && (1..=LIMIT).contains(&target),
        "invalid radio length"
    );
    ensure!(
        samples.iter().all(|v| (-1.0..=1.0).contains(v)),
        "invalid PCM sample"
    );
    ensure!(
        cuts.len() < target
            && cuts.iter().all(|&x| x > 0 && x < samples.len())
            && cuts.windows(2).all(|p| p[0] < p[1]),
        "invalid radio cut positions"
    );
    let (mut audio, cuts) = if samples.len() <= target {
        (samples.to_vec(), cuts.to_vec())
    } else {
        compact(samples, target, cuts)
    };
    if audio.len() <= target {
        let pad_samples = target - audio.len();
        audio.resize(target, 0.);
        return Ok(Fitted {
            audio,
            cuts,
            speed: 1.,
            pad_samples,
        });
    }
    let source = active(&audio)?;
    let mut speed = audio.len() as f64 / target as f64;
    for _ in 0..4 {
        let rendered = stretch(&audio, speed)?;
        let speech = active(&rendered)?;
        if speech.len() > target {
            // Stretch again from the unmodified source if the real transform
            // used more room than predicted. Never drop a terminal consonant.
            speed *= (speech.len() + (4 * MS).min(target / 10)) as f64 / target as f64;
            continue;
        }
        let offset = midpoint(&speech) - midpoint(&source) / speed;
        let start = (offset.round().max(0.) as usize)
            .clamp(speech.end.saturating_sub(target), speech.start);
        ensure!(start + target <= rendered.len(), "short Rubber Band output");
        let mut result = rendered[start..start + target].to_vec();
        let peak = result.iter().map(|x| x.abs()).fold(0., f32::max);
        if peak > 0.985 {
            result.iter_mut().for_each(|x| *x *= 0.985 / peak);
        }
        let cuts = remap(&result, &cuts, speed, offset - start as f64);
        return Ok(Fitted {
            audio: result,
            cuts,
            speed: speed as f32,
            pad_samples: 0,
        });
    }
    anyhow::bail!("Не удалось уложить реплику без обрыва речи")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(ms: usize, hz: f32) -> Vec<f32> {
        (0..ms * MS)
            .map(|i| (std::f32::consts::TAU * hz * i as f32 / 48000.).sin() * 0.1)
            .collect()
    }

    #[test]
    fn shorter_remains_bit_exact() -> Result<()> {
        let src = tone(100, 160.);
        let fitted = fit(&src, 120 * MS, &[25 * MS])?;
        assert_eq!(fitted.audio[..src.len()], src);
        assert!(fitted.audio[src.len()..].iter().all(|&x| x == 0.));
        assert_eq!(fitted.pad_samples, 20 * MS);
        assert_eq!(fitted.speed, 1.);
        assert_eq!(fitted.cuts, [25 * MS]);
        Ok(())
    }

    #[test]
    fn removes_only_excess_silence_and_transports_cuts() -> Result<()> {
        let mut src = vec![0.; 50 * MS];
        src.extend(tone(150, 200.));
        src.resize(500 * MS, 0.);
        src.extend(tone(250, 300.));
        let fitted = fit(&src, 600 * MS, &[600 * MS])?;
        assert_eq!(fitted.audio.len(), 600 * MS);
        assert_eq!(fitted.speed, 1.);
        assert_eq!(fitted.pad_samples, 0);
        assert_eq!(fitted.cuts, [450 * MS]);
        assert_eq!(&fitted.audio[12 * MS..162 * MS], &src[50 * MS..200 * MS]);
        assert_eq!(&fitted.audio[350 * MS..], &src[500 * MS..]);
        Ok(())
    }

    #[test]
    fn tempo_preserves_pitch_pause_and_last_syllable() -> Result<()> {
        let mut src = vec![0.; 12 * MS];
        src.extend(tone(500, 220.));
        src.resize(582 * MS, 0.);
        src.extend(tone(500, 350.));
        src.resize(1100 * MS, 0.);
        for target in [920 * MS, 701 * MS + 3] {
            let fitted = fit(&src, target, &[547 * MS])?;
            assert_eq!(fitted.audio.len(), target);
            assert!(fitted.speed >= src.len() as f32 / target as f32 - 0.0001);
            let cut = fitted.cuts[0];
            assert!(cut.abs_diff(target / 2) < 30 * MS);
            assert!(rms(&fitted.audio[cut - 6 * MS..cut + 6 * MS]) < 0.003);
            for (segment, expected) in [
                (&fitted.audio[40 * MS..240 * MS], 220.),
                (&fitted.audio[target - 240 * MS..target - 40 * MS], 350.),
            ] {
                let hz = segment
                    .windows(2)
                    .filter(|pair| pair[0] <= 0. && pair[1] > 0.)
                    .count() as f32
                    * 5.;
                assert!((hz - expected).abs() <= 10., "pitch {hz}");
                assert!(rms(segment) > 0.03);
            }
        }
        Ok(())
    }

    #[test]
    fn invalid_lengths_or_positions_fail() {
        assert!(fit(&[], MS, &[]).is_err());
        assert!(fit(&[0.1; MS], 0, &[]).is_err());
        assert!(fit(&[0.1; MS], MS, &[MS]).is_err());
        assert!(fit(&[0.1; MS], MS, &[2, 1]).is_err());
        assert!(fit(&[0.1; MS], MS, &[2, 2]).is_err());
        assert!(fit(&[f32::NAN; MS], MS, &[]).is_err());
    }

    /// Validate an audition rendered by radio_join::tests::render. Each
    /// result is written to a new file beside its own measurement report.
    #[test]
    #[ignore = "set VOICE_RADIO_FIT_IN, VOICE_RADIO_FIT_OUT and VOICE_RADIO_FIT_TARGET"]
    fn pilot() -> Result<()> {
        use std::{env, fs, path::PathBuf};
        use voice_core::audio;

        let src = PathBuf::from(env::var_os("VOICE_RADIO_FIT_IN").context("IN")?);
        let dst = PathBuf::from(env::var_os("VOICE_RADIO_FIT_OUT").context("OUT")?);
        let target: usize = env::var("VOICE_RADIO_FIT_TARGET")?.parse()?;
        let mut count = 0;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            if entry.path().extension().is_none_or(|x| x != "wav") {
                continue;
            }
            let pcm = audio::read(&entry.path())?;
            let samples: Vec<_> = pcm.iter().map(|&x| x as f32 / 32768.).collect();
            let info: serde_json::Value =
                serde_json::from_slice(&fs::read(entry.path().with_extension("json"))?)?;
            let cuts = info["joins"]
                .as_array()
                .context("joins")?
                .iter()
                .map(|j| Ok(j["at"].as_u64().context("at")? as usize))
                .collect::<Result<Vec<_>>>()?;
            let before = std::time::Instant::now();
            let fitted = fit(&samples, target, &cuts)?;
            let took = before.elapsed().as_millis();
            assert_eq!(fitted.audio.len(), target);
            assert_eq!(fitted.cuts.len(), cuts.len());
            assert!(fitted.audio.iter().all(|x| x.abs() <= 1.));
            let out: Vec<_> = fitted
                .audio
                .iter()
                .map(|x| (x * 32768.).round() as i16)
                .collect();
            let wave = audio::encoded(&out)?;
            let path = dst.join(entry.file_name());
            let sidecar = path.with_extension("json");
            let report = serde_json::json!({
                "file": path.file_name().unwrap().to_string_lossy(),
                "speed": fitted.speed, "pad_samples": fitted.pad_samples,
                "cuts": fitted.cuts, "measured": audio::measure(&out),
                "blake3": blake3::hash(&wave).to_hex().as_str(),
                "elapsed_ms": took
            });
            ensure!(
                !path.exists() && !sidecar.exists(),
                "choose a fresh output directory"
            );
            fs::File::create_new(&path)?.write_all(&wave)?;
            ensure!(audio::read(&path)? == out);
            fs::File::create_new(sidecar)?.write_all(&serde_json::to_vec_pretty(&report)?)?;
            println!("{report}");
            count += 1;
        }
        ensure!(count > 0, "no input WAVs");
        Ok(())
    }
}
