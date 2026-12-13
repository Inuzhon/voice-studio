use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{path::Path, process::Command};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Metrics {
    pub samples: usize,
    pub peak: f64,
    pub rms: f64,
    pub lead_ms: usize,
    pub tail_ms: usize,
}
fn db(v: f64) -> f64 {
    20. * v.max(0.000001).log10()
}
pub fn measure(pcm: &[i16]) -> Metrics {
    let mut peak = 0f64;
    let mut power = 0f64;
    let mut first = pcm.len();
    let mut last = 0;
    for (i, &sample) in pcm.iter().enumerate() {
        let a = (sample as f64).abs() / 32768.;
        peak = peak.max(a);
        power += a * a;
        if a > 0.00562 {
            first = first.min(i);
            last = i + 1;
        }
    }
    Metrics {
        samples: pcm.len(),
        peak: db(peak),
        rms: db((power / pcm.len().max(1) as f64).sqrt()),
        lead_ms: first / 48,
        tail_ms: (pcm.len() - last) / 48,
    }
}
pub fn read(path: &Path) -> Result<Vec<i16>> {
    let mut r = hound::WavReader::open(path)?;
    let spec = r.spec();
    ensure!(
        spec.channels == 1
            && spec.sample_rate == 48000
            && spec.bits_per_sample == 16
            && r.len() <= 48_000 * 600,
        "Нужен PCM16, моно 48 кГц, до 10 минут"
    );
    let samples = r.samples::<i16>().collect::<Result<Vec<_>, _>>()?;
    ensure!(!samples.is_empty(), "Пустой WAV");
    Ok(samples)
}
pub fn write(path: &Path, data: &[i16]) -> Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    write_pcm(file, data)
}

/// Produce the same canonical bytes for hashing without a temporary file.
pub fn encoded(data: &[i16]) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(44 + data.len() * 2);
    write_pcm(std::io::Cursor::new(&mut bytes), data)?;
    Ok(bytes)
}

fn write_pcm(file: impl std::io::Write + std::io::Seek, data: &[i16]) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::new(file, spec)?;
    for s in data {
        writer.write_sample(*s)?
    }
    writer.finalize()?;
    Ok(())
}
pub fn convert(file: &Path, out: &Path, filter: &str) -> Result<Vec<i16>> {
    decode(file, out, filter, "wav")
}
pub fn decode(file: &Path, out: &Path, filter: &str, format: &str) -> Result<Vec<i16>> {
    ensure!(matches!(format, "wav" | "mp3"), "Недопустимый формат звука");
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
            "-protocol_whitelist",
            "file",
            "-f",
            format,
            "-i",
        ])
        .arg(file)
        .args([
            "-vn",
            "-ac",
            "1",
            "-ar",
            "48000",
            "-acodec",
            "pcm_s16le",
            "-af",
            filter,
            "-t",
            "601",
        ])
        .arg(out)
        .output()
        .context("Установи FFmpeg и добавь его в PATH")?;
    ensure!(
        result.status.success(),
        "FFmpeg: {}",
        String::from_utf8_lossy(&result.stderr)
            .chars()
            .take(500)
            .collect::<String>()
    );
    read(out)
}

#[derive(Deserialize, Serialize, Clone, Copy, Debug)]
#[serde(default)]
pub struct Settings {
    pub trim: bool,
    pub normalize: bool,
    pub fit: bool,
    pub offset: u32,
    pub gain: f64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            trim: false,
            normalize: true,
            fit: true,
            offset: 0,
            gain: 0.,
        }
    }
}

pub struct ResultAudio {
    pub metrics: Metrics,
    pub raw_ms: u64,
    pub ratio: f64,
    pub gain: f64,
}
pub fn align(dir: &Path, raw: &Path, reference: &Path, options: Settings) -> Result<ResultAudio> {
    let original = measure(&read(reference)?);
    let temp = tempfile::tempdir_in(dir)?;
    let normalized = temp.path().join("input.wav");
    let mut audio = convert(raw, &normalized, "anull")?;
    let raw_ms = audio.len() as u64 / 48;
    let input = measure(&audio);
    ensure!(input.peak > -50., "В записи почти полная тишина");
    ensure!(
        options.offset < 600_000 && options.gain.abs() <= 24.,
        "Проверь сдвиг или громкость"
    );
    let offset = options.offset as usize * 48;
    ensure!(offset < original.samples, "Сдвиг длиннее окна реплики");
    let target = original.samples - offset;
    if options.trim {
        let start = input.lead_ms.saturating_sub(40) * 48;
        let end = audio.len() - input.tail_ms.saturating_sub(70) * 48;
        ensure!(start < end, "Не нашёл активной речи");
        audio = audio[start..end].to_vec();
    }
    let ratio = audio.len() as f64 / target as f64;
    let change = options.fit && (ratio - 1.).abs() > 0.004;
    if change {
        ensure!(
            (0.5..=2.0).contains(&ratio),
            "Темп {:.2}× вне 0,5–2×. Сократи текст, убери паузы или отключи подгонку для короткой записи.",
            ratio
        );
        let work = temp.path().join("window.wav");
        write(&work, &audio)?;
        audio = convert(
            &work,
            &temp.path().join("tempo.wav"),
            &format!("atempo={ratio:.8}"),
        )?;
    }
    // Speech is not cut to force duration. Atempo may differ by one analysis window.
    if audio.len() > target {
        let over = audio.len() - target;
        if audio[target..].iter().any(|x| x.unsigned_abs() > 180) {
            ensure!(
                change && over <= 2400 && over * 20 < target,
                "Дубль выходит за границу на {} мс. Перепиши текст или включи подгонку.",
                over / 48
            );
            // Correct the small residual by interpolation, keeping both ends.
            let step = (audio.len() - 1) as f64 / (target - 1) as f64;
            audio = (0..target)
                .map(|i| {
                    let p = i as f64 * step;
                    let k = (p as usize).min(audio.len() - 2);
                    (audio[k] as f64 + (audio[k + 1] as f64 - audio[k] as f64) * (p - k as f64))
                        .round() as i16
                })
                .collect();
        } else {
            audio.truncate(target);
        }
    }
    let mut pcm = vec![0i16; original.samples];
    pcm[offset..offset + audio.len()].copy_from_slice(&audio);
    let before = measure(&pcm);
    ensure!(before.peak > -50., "Пустой результат");
    let adjustment = if options.normalize {
        (original.rms - before.rms).clamp(-18., 18.)
    } else {
        0.
    };
    let gain = (options.gain + adjustment).min(-1. - before.peak);
    let factor = 10f64.powf(gain / 20.);
    for s in &mut pcm {
        *s = (*s as f64 * factor).round() as i16;
    }
    let metrics = measure(&pcm);
    write(&dir.join("ready.wav"), &pcm)?;
    Ok(ResultAudio {
        metrics,
        raw_ms,
        ratio: if change { ratio } else { 1. },
        gain,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn silence_and_min() {
        assert_eq!(measure(&[0; 480]).lead_ms, 10);
        assert_eq!(measure(&[i16::MIN, 0]).peak, 0.);
    }
    #[test]
    fn never_cut_and_preserve_window() {
        let temp = tempfile::tempdir().unwrap();
        let d = temp.path();
        let p = d.join("a.wav");
        let r = d.join("r.wav");
        let sound: Vec<_> = (0..48000)
            .map(|i| ((i as f64 * 0.1).sin() * 31000.) as i16)
            .collect();
        write(&p, &sound).unwrap();
        write(&r, &sound[..36000]).unwrap();
        let settings = Settings {
            fit: false,
            ..Default::default()
        };
        assert!(align(d, &p, &r, settings).is_err());
        let next = tempfile::tempdir().unwrap();
        let audio = align(
            next.path(),
            &p,
            &r,
            Settings {
                offset: 50,
                gain: 12.,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(audio.metrics.samples, 36000);
        assert!(audio.metrics.peak < -0.99);
        assert!(audio.metrics.lead_ms >= 50);
    }
}
