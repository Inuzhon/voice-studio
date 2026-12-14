use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

pub fn verify(root: &Path, prefix: &str) -> Result<()> {
    let mut found = false;
    for entry in voice_inference::FILES
        .lines()
        .filter(|s| s.starts_with(prefix))
    {
        let mut fields = entry.split_ascii_whitespace();
        let name = fields.next().context("Нет пути модели")?;
        let size = fields
            .next()
            .context("Нет размера модели")?
            .parse::<u64>()?;
        let sha = fields.next().context("Нет SHA-256")?;
        let mut f = std::io::BufReader::with_capacity(
            256 * 1024,
            fs::File::open(root.join(name)).with_context(|| format!("Нет файла модели {name}"))?,
        );
        let mut hash = Sha256::new();
        ensure!(
            std::io::copy(&mut f, &mut hash)? == size && format!("{:x}", hash.finalize()) == sha,
            "Не совпала SHA-256 для {name}"
        );
        found = true;
    }
    ensure!(found, "Нет модели в каталоге");
    Ok(())
}

pub fn check_reference(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute() && path.metadata()?.len() <= 52 * 1024 * 1024,
        "Нужен образец WAV до 52 МиБ"
    );
    let wav = hound::WavReader::open(path)?;
    let spec = wav.spec();
    ensure!(
        (1..=2).contains(&spec.channels)
            && (8000..=192000).contains(&spec.sample_rate)
            && (spec.sample_rate.div_ceil(5)..=spec.sample_rate * 30).contains(&wav.duration()),
        "Нужен образец WAV длительностью 0,2–30 с, моно или стерео, 8–192 кГц"
    );
    Ok(())
}

pub fn samples(path: &Path, rate: u32, min: usize) -> Result<Vec<f32>> {
    ensure!(path.is_file(), "Нет WAV с образцом");
    let r = hound::WavReader::open(path)?;
    let spec = r.spec();
    ensure!(
        (8_000..=192_000).contains(&spec.sample_rate)
            && (1..=8).contains(&spec.channels)
            && r.duration() <= spec.sample_rate * 30,
        "Нужен WAV до 30 секунд"
    );
    drop(r);
    let mut cmd = Command::new("ffmpeg");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-f",
            "wav",
            "-i",
        ])
        .arg(std::path::absolute(path)?)
        .args([
            "-t",
            "30",
            "-vn",
            "-ac",
            "1",
            "-ar",
            &rate.to_string(),
            "-f",
            "f32le",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .output()?;
    ensure!(
        out.status.success() && out.stdout.len().is_multiple_of(4),
        "FFmpeg не прочитал WAV"
    );
    let pcm: Vec<_> = out
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| f32::from_le_bytes(*p))
        .collect();
    ensure!(
        (min..=30 * rate as usize).contains(&pcm.len())
            && pcm.iter().all(|v| v.is_finite())
            && pcm.iter().any(|v| v.abs() >= 0.0001),
        "Пустая, короткая или повреждённая запись"
    );
    Ok(pcm)
}

pub fn publish(path: &Path, rate: u32, pcm: &[f32]) -> Result<()> {
    ensure!(
        !path.try_exists()?
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("wav")),
        "Нужен новый WAV"
    );
    ensure!(
        !pcm.is_empty()
            && pcm.len() <= rate as usize * 600
            && pcm.iter().all(|x| x.is_finite())
            && pcm.iter().any(|v| v.abs() > 0.003),
        "Пустой или повреждённый дубль"
    );
    let parent = path.parent().context("Нет папки дубля")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    let mut wav = hound::WavWriter::new(
        std::io::BufWriter::new(temp.as_file_mut()),
        hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for x in pcm {
        wav.write_sample((x * 32768.0).round() as i16)?;
    }
    wav.finalize()?;
    temp.persist_noclobber(path)?;
    Ok(())
}

#[test]
fn publish_only_finite_non_silent_new_wavs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("take.wav");
    assert!(publish(&path, 24000, &[0.0; 500]).is_err());
    assert!(publish(&path, 24000, &[1., f32::NAN]).is_err());
    publish(&path, 24000, &[0.1; 8000])?;
    assert!(publish(&path, 48000, &[1.; 5]).is_err());
    let r = hound::WavReader::open(path)?;
    assert_eq!((r.spec().sample_rate, r.duration()), (24000, 8000));
    Ok(())
}
