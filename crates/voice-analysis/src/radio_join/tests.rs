use super::*;
use std::{fs, time::Instant};

fn padded(amplitude: f32, padding: usize) -> Vec<f32> {
    let mut samples = vec![0.; (padding * 2 + 120) * MS];
    samples[padding * MS..(padding + 120) * MS].fill(amplitude);
    samples
}

#[test]
fn quiet_margins_overlap_without_moving_speech() -> Result<()> {
    let parts = [padded(0.1, 200), padded(-0.1, 90), padded(0.1, 40)];
    let result = assemble(&parts, &[70, 180])?;
    assert_eq!(result.audio.len(), (16 + 3 * 120 + 70 + 180 + 24) * MS);
    assert_eq!(result.joins.len(), 2);
    let first = &result.joins[0];
    assert_eq!(first.gap_ms, 70);
    assert_eq!(first.crossfade_ms, 16.);
    assert_eq!(first.at, (16 + 120 + 35) * MS);
    assert_eq!(first.jump, 0.);
    assert_eq!(first.risk, 0.);
    assert_eq!(result.joins[1].silence_ms, 50.);
    assert_eq!(result.audio[(16 + 120 + 70) * MS], -0.1);
    assert_eq!(result.audio[(16 + 240 + 250) * MS], 0.1);
    Ok(())
}

#[test]
fn breathing_and_internal_pauses_survive() -> Result<()> {
    let mut phrase = padded(0.2, 200);
    phrase[140 * MS..174 * MS].fill(0.0007);
    phrase[225 * MS..265 * MS].fill(0.);
    phrase[320 * MS..336 * MS].fill(-0.0009);
    let joined = assemble(&[phrase.clone()], &[])?;
    assert!(joined.joins.is_empty());
    assert_eq!(
        &joined.audio[16 * MS..212 * MS],
        &phrase[140 * MS..336 * MS]
    );
    assert_eq!(joined.audio.len(), (16 + 196 + 24) * MS);
    Ok(())
}

#[test]
fn isolated_encoder_edge_does_not_extend_the_pause() -> Result<()> {
    let mut a = padded(0.08, 160);
    let mut b = a.clone();
    a[436 * MS..].fill(0.003);
    b[..2 * MS].fill(0.001);
    let joined = assemble(&[a, b], &[70])?;
    assert_eq!(joined.audio.len(), (16 + 120 + 70 + 120 + 24) * MS);
    assert_eq!(joined.joins[0].crossfade_ms, 16.);
    Ok(())
}

#[test]
fn cut_speech_is_flagged_even_with_a_zero_jump() -> Result<()> {
    let joined = assemble(&[padded(0.25, 0), padded(-0.25, 0)], &[0])?;
    assert_eq!(joined.audio.len(), 240 * MS);
    assert!(joined.joins[0].risk > 0.6);
    assert_eq!(joined.joins[0].at, 120 * MS);
    assert_eq!(joined.joins[0].jump, 0.);
    assert!(joined.audio.windows(2).all(|p| (p[0] - p[1]).abs() < 0.005));
    assert_eq!(joined.audio[0], 0.);
    assert_eq!(*joined.audio.last().unwrap(), 0.);
    Ok(())
}

#[test]
fn smooth_noise_and_match_levels_without_clipping() -> Result<()> {
    let mut a = padded(0.04, 100);
    a[220 * MS..].fill(0.0003);
    a[152 * MS] = 1.;
    let mut b = padded(0.16, 100);
    b[..100 * MS].fill(-0.0003);
    let joined = assemble(&[a, b], &[35])?;
    let diagnostics = &joined.joins[0];
    assert!(diagnostics.level_delta_db < 3.);
    assert!(diagnostics.jump < 0.00001);
    assert!(diagnostics.crossfade_ms > 0.);
    assert!(joined.audio.iter().all(|v| v.abs() <= 0.986));
    Ok(())
}

#[test]
fn invalid_input_fails_without_allocating_large_gaps() {
    assert!(assemble(&[], &[]).is_err());
    assert!(assemble(&[vec![]], &[]).is_err());
    assert!(assemble(&[padded(0., 0)], &[]).is_err());
    assert!(assemble(&[padded(f32::NAN, 0)], &[]).is_err());
    assert!(assemble(&[padded(1.01, 0)], &[]).is_err());
    assert!(assemble(&[padded(0.4, 0)], &[80]).is_err());
    assert!(assemble(&[padded(0.4, 0), padded(0.2, 20)], &[u32::MAX]).is_err());
}

#[test]
fn short_and_asymmetric_margins_handle_every_gap() -> Result<()> {
    for padding in [0, 1, 2, 5, 65] {
        let parts = [padded(0.08, 21), padded(-0.08, padding), padded(0.08, 37)];
        for gap in [0, 1, 2, 3, 10, 15, 16, 22, 38, 125] {
            let joined = assemble(&parts, &[gap, gap])?;
            assert!(joined.joins[0].at < joined.joins[1].at);
            assert!(joined.joins.iter().all(|j| (0.0..=1.0).contains(&j.risk)));
            // Odd millisecond padding rounds each boundary out to the 2 ms grid.
            let speech_ms = 122 + 120 + 2 * (padding % 2) + 122;
            assert_eq!(
                joined.audio.len(),
                (16 + speech_ms + 2 * gap as usize + 24) * MS
            );
        }
    }
    Ok(())
}

/// Render a listening sample with a JSON sidecar. PARTS is an OS-separated
/// path list of MP3 or WAV inputs. GAP is in ms, OUT must be a new .wav.
#[test]
#[ignore = "set VOICE_RADIO_JOIN_PARTS, VOICE_RADIO_JOIN_GAP and VOICE_RADIO_JOIN_OUT"]
fn render() -> Result<()> {
    use std::{env, io::Write, path::PathBuf};
    use voice_core::audio;

    let paths = env::split_paths(&env::var_os("VOICE_RADIO_JOIN_PARTS").context("PARTS")?)
        .collect::<Vec<_>>();
    let gap: u32 = env::var("VOICE_RADIO_JOIN_GAP")?.parse()?;
    let out = PathBuf::from(env::var_os("VOICE_RADIO_JOIN_OUT").context("OUT")?);
    let sidecar = out.with_extension("json");
    ensure!(
        out.extension().is_some_and(|ext| ext == "wav"),
        "expected WAV output"
    );
    ensure!(
        !out.exists() && !sidecar.exists(),
        "choose a new output name"
    );
    let temp = tempfile::tempdir_in(out.parent().context("output directory")?)?;
    let mut parts = Vec::new();
    let mut info = Vec::new();
    for (i, path) in paths.iter().enumerate() {
        let pcm = match path.extension().and_then(|ext| ext.to_str()) {
            Some("wav") => audio::read(path)?,
            Some("mp3") => {
                audio::decode(path, &temp.path().join(format!("{i}.wav")), "anull", "mp3")?
            }
            _ => anyhow::bail!("expected WAV or MP3"),
        };
        let samples: Vec<_> = pcm.iter().map(|&x| x as f32 / 32768.).collect();
        let shape = describe(&samples)?;
        info.push(serde_json::json!({
            "file": path.file_name().unwrap().to_string_lossy(),
            "input": audio::measure(&pcm),
            "start": shape.start,
            "end": shape.end,
        }));
        parts.push(samples);
    }
    let joined = assemble(&parts, &vec![gap; parts.len().saturating_sub(1)])?;
    let pcm: Vec<_> = joined
        .audio
        .iter()
        .map(|x| (x * 32768.).round() as i16)
        .collect();
    let wav = audio::encoded(&pcm)?;
    let report = serde_json::json!({
        "parts": info,
        "joins": joined.joins,
        "output": audio::measure(&pcm),
        "duration_ms": pcm.len() as f64 / MS as f64,
        "blake3": blake3::hash(&wav).to_hex().as_str(),
    });
    fs::File::create_new(&out)?.write_all(&wav)?;
    ensure!(audio::read(&out)? == pcm, "WAV round trip failed");
    fs::File::create_new(sidecar)?.write_all(&serde_json::to_vec_pretty(&report)?)?;
    println!("{report}");
    Ok(())
}

fn percentile(values: &mut [f32], percent: usize) -> f32 {
    values.sort_unstable_by(f32::total_cmp);
    values[(values.len() - 1) * percent / 100]
}

/// Read-only check using a local folder of mono 48 kHz PCM16 speech clips.
#[test]
#[ignore = "set VOICE_RADIO_JOIN_DIR to a folder containing real speech WAVs"]
fn real() -> Result<()> {
    let mut files: Vec<_> = fs::read_dir(std::env::var("VOICE_RADIO_JOIN_DIR")?)?
        .map(|file| file.map(|e| e.path()))
        .collect::<std::io::Result<_>>()?;
    files.retain(|p| {
        p.extension().is_some_and(|s| s == "wav") && !p.to_string_lossy().ends_with("-original.wav")
    });
    files.sort();
    files.truncate(450);
    let mut jumps = Vec::new();
    let mut risks = Vec::new();
    let mut discarded = 0usize;
    let mut discarded_peak = 0f32;
    let mut crossed = 0usize;
    let mut duration = 0usize;
    let mut elapsed = std::time::Duration::ZERO;
    let mut count = 0;
    for group in files.chunks(3) {
        let mut parts = Vec::new();
        for path in group {
            let samples: Vec<_> = voice_core::audio::read(path)?
                .into_iter()
                .map(|x| x as f32 / 32768.)
                .collect();
            if describe(&samples).is_ok() {
                duration += samples.len();
                parts.push(samples);
                count += 1;
            } else {
                eprintln!("omitted silent or invalid file {}", path.display());
            }
        }
        if parts.is_empty() {
            continue;
        }
        let start = Instant::now();
        let joined = assemble(&parts, &[60, 110][..parts.len() - 1])?;
        elapsed += start.elapsed();
        assert!(joined.audio.iter().all(|v| v.abs() <= 0.986));
        for (i, j) in joined.joins.iter().enumerate() {
            let left = &parts[i];
            let right = &parts[i + 1];
            let l = (j.left_trim_ms * MS as f32).round() as usize;
            let r = (j.right_trim_ms * MS as f32).round() as usize;
            discarded += l + r;
            for x in left[left.len() - l..].iter().chain(&right[..r]) {
                discarded_peak = discarded_peak.max(x.abs());
            }
            jumps.push(j.jump);
            risks.push(j.risk);
            crossed += usize::from(j.crossfade_ms > 0.);
        }
    }
    assert!(!jumps.is_empty());
    println!(
        "files={count}/{} duration={:.3}s joins={} crossfades={} removed={:.3}s removed_peak={:.1}dBFS jump_p95={:.7} jump_max={:.7} risk_p50={:.3} risk_p95={:.3} flagged={} elapsed={elapsed:.2?}",
        files.len(),
        duration as f64 / 48000.,
        jumps.len(),
        crossed,
        discarded as f64 / 48000.,
        db(discarded_peak),
        percentile(&mut jumps, 95),
        percentile(&mut jumps, 100),
        percentile(&mut risks, 50),
        percentile(&mut risks, 95),
        risks.iter().filter(|&&r| r >= 0.5).count()
    );
    Ok(())
}
