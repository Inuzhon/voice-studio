use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, process::Command};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Score {
    pub cosine: f64,
    pub second: Option<f64>,
    pub active_ms: usize,
    pub version: String,
}
impl Score {
    pub fn percent(&self) -> f64 {
        (self.cosine.max(0.) * 1000.).round() / 10.
    }
}

pub(crate) fn active(pcm: &[i16]) -> Result<usize> {
    ensure!(
        (12000..=1440000).contains(&pcm.len()),
        "Для сравнения нужно от 0,25 до 30 с"
    );
    // AC energy per 20 ms, excluding DC, above -50 dBFS and within 35 dB of the loudest frame.
    let power: Vec<_> = pcm
        .as_chunks::<960>()
        .0
        .iter()
        .map(|w| {
            let mean = w.iter().map(|&s| s as f64).sum::<f64>() / 960.;
            w.iter().map(|&s| (s as f64 - mean).powi(2)).sum::<f64>() / 960.
        })
        .collect();
    let limit =
        (power.iter().copied().fold(0., f64::max) * 0.00031623).max(32768f64.powi(2) * 1e-5);
    let ms = power.iter().filter(|v| **v >= limit).count() * 20;
    ensure!(ms >= 240, "Слишком мало звука для слепка");
    Ok(ms)
}
pub(crate) fn cosine(a: &[f32], b: &[f32]) -> Result<f64> {
    ensure!(a.len() == b.len(), "Разные размерности векторов");
    let dot = |x: &[f32], y: &[f32]| {
        x.iter()
            .zip(y)
            .map(|(&l, &r)| l as f64 * r as f64)
            .sum::<f64>()
    };
    let v = dot(a, b) / (dot(a, a) * dot(b, b)).sqrt();
    ensure!(v.is_finite(), "Некорректный слепок");
    Ok(v.clamp(-1., 1.))
}
fn secondary(root: &Path, path: &Path) -> Result<Vec<f32>> {
    let dir = root.join("zonos");
    let work = tempfile::tempdir_in(root)?;
    let out = work.path().join("speaker.npy");
    let mut cmd = Command::new(dir.join("build/Release/spk-encoder-cli.exe"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let status = cmd
        .env("SPK_THREADS", "6")
        .arg(dir.join("model/gguf/spk-encoder.gguf"))
        .arg("--audio")
        .arg(path)
        .arg(&out)
        .arg("--cpu")
        .output()?;
    ensure!(status.status.success(), "MECT-B2 не вернул вектор");
    read_mect(&fs::read(out)?)
}
fn read_mect(data: &[u8]) -> Result<Vec<f32>> {
    ensure!(
        data.starts_with(b"\x93NUMPY\x01\x00") && data.len() >= 10,
        "Неверный NPY"
    );
    let start = 10 + u16::from_le_bytes([data[8], data[9]]) as usize;
    ensure!(
        start + 192 * 4 == data.len() && std::str::from_utf8(&data[10..start])?.contains("'<f4'"),
        "Неизвестный формат NPY"
    );
    Ok(data[start..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|x| f32::from_le_bytes(*x))
        .collect())
}
struct Sample<'a> {
    file: &'a Path,
    hash: String,
    ms: usize,
}
pub(crate) fn warm_original(root: &Path, wav: &Path) -> Result<bool> {
    let sample = Sample::new(wav)?;
    let npy = root
        .join("cast100/zonos/emb")
        .join(format!("{}.npy", sample.hash));
    if !npy.is_file() {
        return Ok(false);
    }
    let cached = read_mect(&fs::read(npy)?)?;
    let dir = root.join("fingerprints/mect-b2-v1").join(&sample.hash[..2]);
    let dest = dir.join(format!("{}.json", sample.hash));
    if dest.exists() {
        let current: Vec<f32> = serde_json::from_slice(&fs::read(&dest)?)?;
        ensure!(
            cosine(&current, &cached)? > 0.999,
            "Другой слепок исходника"
        );
    } else {
        cosine(&cached, &cached)?;
        fs::create_dir_all(&dir)?;
        let tmp = tempfile::NamedTempFile::new_in(&dir)?;
        serde_json::to_writer(tmp.as_file(), &cached)?;
        if let Err(e) = tmp.persist_noclobber(&dest)
            && !dest.is_file()
        {
            return Err(e.into());
        }
    }
    Ok(true)
}
impl<'a> Sample<'a> {
    fn new(file: &'a Path) -> Result<Self> {
        let ms = active(&crate::audio::read(file)?)?;
        Ok(Self {
            file,
            ms,
            hash: blake3::hash(&fs::read(file)?).to_hex().to_string(),
        })
    }
    fn vector(&self, root: &Path, second: bool) -> Result<Vec<f32>> {
        let (model, dim) = if second {
            ("mect-b2-v1", 192)
        } else {
            ("wespeaker-7bb2f06e-v1", 256)
        };
        let dir = root.join("fingerprints").join(model).join(&self.hash[..2]);
        let dest = dir.join(format!("{}.json", self.hash));
        if let Ok(bytes) = fs::read(&dest)
            && let Ok(v) = serde_json::from_slice::<Vec<f32>>(&bytes)
            && v.len() == dim
            && cosine(&v, &v).is_ok()
        {
            return Ok(v);
        }
        let v = if second {
            secondary(root, self.file)?
        } else {
            crate::asr::vector(&root.join("gigaam"), self.file)?
        };
        ensure!(v.len() == dim, "Неверная размерность слепка");
        cosine(&v, &v)?;
        fs::create_dir_all(&dir)?;
        let tmp = tempfile::NamedTempFile::new_in(&dir)?;
        serde_json::to_writer(tmp.as_file(), &v)?;
        tmp.persist(dest)?;
        Ok(v)
    }
}
/// The same cached WeSpeaker embedding and signal checks used in pairwise scores.
/// The digest identifies duplicate recordings, including library copies.
pub fn embedding(root: &Path, file: &Path) -> Result<(Vec<f32>, usize, String)> {
    let sample = Sample::new(file)?;
    Ok((sample.vector(root, false)?, sample.ms, sample.hash))
}
pub fn compare(root: &Path, original: &Path, ready: &Path) -> Result<Score> {
    let a = Sample::new(original).context("Оригинал")?;
    let b = Sample::new(ready).context("Дубль")?;
    let pair = |second| cosine(&a.vector(root, second)?, &b.vector(root, second)?);
    let cosine = pair(false)?;
    let second = pair(true).inspect_err(|e| eprintln!("MECT-B2: {e:#}")).ok();
    Ok(Score {
        cosine,
        second,
        active_ms: a.ms.min(b.ms),
        version: "WeSpeaker ResNet34-LM / v1".into(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn angles() {
        assert_eq!(cosine(&[1., 2.], &[3., 6.]).unwrap(), 1.);
        assert_eq!(cosine(&[1., 0.], &[0., 2.]).unwrap(), 0.);
        assert!(cosine(&[0.], &[1.]).is_err());
        assert!(active(&[0; 48000]).is_err());
        assert!(active(&[4096; 48000]).is_err());
    }
    #[test]
    #[ignore = "Installed models and a studio line with takes"]
    fn local_match() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var_os("VOICE_STUDIO_DATA").unwrap());
        let project = crate::catalog::load_project(&root)?;
        let (id, entry) = project
            .iter()
            .find(|(_, e)| e.takes.len() >= 2)
            .context("Нужны два дубля")?;
        let dir = root.join("clips").join(id);
        let source = dir.join("original.wav");
        let s = compare(&root, &source, &source)?;
        assert_eq!(s.percent(), 100.);
        assert!(s.second.unwrap() > 0.99999);
        for take in &entry.takes {
            let s = compare(&root, &source, &dir.join(&take.id).join("ready.wav"))?;
            eprintln!("{} {s:?}", take.source);
            assert!(s.second.is_some());
        }
        Ok(())
    }
}
