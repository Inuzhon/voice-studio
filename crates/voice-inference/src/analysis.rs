use crate::{audio, gigaam};
use anyhow::{Context, Result, ensure};
use kaldi_fbank::{FbankOptions, OnlineFbank, WindowType};
use ort::{environment::Environment, session::Session, value::Tensor};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

#[derive(Default)]
pub struct Analysis {
    env: Option<Environment>,
    speaker: Option<Session>,
    speech: Option<Session>,
    emotion: Option<(Session, Head)>,
}

pub fn environment() -> Result<Environment> {
    let dll = std::env::current_exe()?.with_file_name("onnxruntime.dll");
    ensure!(
        dll.is_file(),
        "Рядом с voice-inference нужен onnxruntime.dll"
    );
    Ok(ort::init_from(dll)?.build()?)
}

impl Analysis {
    fn open(&mut self, root: &Path, graph: &str, threads: usize) -> Result<Session> {
        audio::verify(root, graph)?;
        if self.env.is_none() {
            self.env = Some(environment()?);
        }
        Ok(Session::builder(self.env.as_ref().unwrap())?
            .with_intra_threads(threads)
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .with_inter_threads(1)
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .commit_from_file(root.join(graph))?)
    }

    pub fn speaker(&mut self, root: &Path, path: &Path) -> Result<Value> {
        let mut pcm = audio::samples(path, 16000, 4000)?;
        let (frames, features) = fbank(&mut pcm)?;
        if self.speaker.is_none() {
            self.speaker = Some(self.open(root, "speaker/voxceleb_resnet34_LM.onnx", 2)?);
        }
        let input = Tensor::from_array(([1usize, frames, 80], features))?;
        let results = self
            .speaker
            .as_mut()
            .unwrap()
            .run(ort::inputs!["feats"=>input])?;
        let (_, v) = results
            .get("embs")
            .context("Нет embs")?
            .try_extract_tensor::<f32>()?;
        ensure!(
            v.len() == 256 && v.iter().all(|x| x.is_finite()) && v.iter().any(|&x| x != 0.),
            "Неверный вектор WeSpeaker"
        );
        Ok(json!({"vector":v}))
    }

    pub fn speech(&mut self, root: &Path, path: &Path) -> Result<Value> {
        let pcm = audio::samples(path, 16000, 320)?;
        let (frames, features) = gigaam::features(&pcm)?;
        if self.speech.is_none() {
            self.speech = Some(self.open(root, voice_inference::GIGAAM, 3)?);
        }
        let results = self.speech.as_mut().unwrap().run(ort::inputs![
            "features"=>Tensor::from_array(([1usize,64,frames],features))?,
            "feature_lengths"=>Tensor::from_array(([1usize],vec![frames as i64]))?
        ])?;
        let (shape, logits) = results
            .get("raw_log_probs")
            .context("Нет выхода raw CTC")?
            .try_extract_tensor::<f32>()?;
        let (_, length) = results
            .get("encoded_lengths")
            .context("Нет длины CTC")?
            .try_extract_tensor::<i64>()?;
        ensure!(
            shape.len() == 3 && shape[0] == 1 && shape[2] == 61 && length.len() == 1,
            "Неожиданный граф GigaAM"
        );
        gigaam::decode(logits, length[0].try_into()?, pcm.len())
    }

    pub fn emotion(&mut self, root: &Path, path: &Path) -> Result<Value> {
        let pcm = audio::samples(path, 16000, 4000)?;
        if self.emotion.is_none() {
            let file = "emotion/emotion2vec_head.json";
            audio::verify(root, file)?;
            let head = serde_json::from_slice(&std::fs::read(root.join(file))?)?;
            self.emotion = Some((
                self.open(root, "emotion/emotion2vec_plus_base.onnx", 3)?,
                head,
            ));
        }
        let (session, head) = self.emotion.as_mut().unwrap();
        let results = session.run(ort::inputs![Tensor::from_array((
            [1usize, pcm.len()],
            pcm
        ))?])?;
        let (dims, features) = results[0].try_extract_tensor::<f32>()?;
        ensure!(
            dims.len() == 3 && dims[0] == 1 && dims[1] > 0 && dims[2] > 0,
            "Неверная форма emotion2vec+"
        );
        head.distribution(features, dims[2] as usize)
    }
}

fn fbank(pcm: &mut [f32]) -> Result<(usize, Vec<f32>)> {
    for s in pcm.iter_mut() {
        *s *= 32768.;
    }
    let mut opts = FbankOptions::default();
    opts.frame_opts.dither = 0.;
    opts.frame_opts.window_type = WindowType::Hamming;
    opts.mel_opts.num_bins = 80;
    let mut bank = OnlineFbank::new(opts);
    bank.accept_waveform(16000., pcm);
    bank.input_finished();
    let count = bank.num_frames_ready();
    ensure!(count > 0, "Недостаточно кадров WeSpeaker");
    let mut mean = [0f64; 80];
    let mut data = Vec::with_capacity(count as usize * 80);
    for i in 0..count {
        let row = bank.get_frame(i);
        for (sum, &v) in mean.iter_mut().zip(row) {
            *sum += v as f64;
        }
        data.extend_from_slice(row);
    }
    for (i, x) in data.iter_mut().enumerate() {
        *x -= (mean[i % 80] / count as f64) as f32;
    }
    Ok((count as usize, data))
}

#[derive(Deserialize)]
struct Head {
    labels: Vec<String>,
    bias: Vec<f64>,
    weight: Vec<Vec<f64>>,
}
impl Head {
    fn distribution(&self, features: &[f32], width: usize) -> Result<Value> {
        ensure!(
            self.labels.len() == 9
                && self.bias.len() == 9
                && self.weight.len() == 9
                && self.weight.iter().all(|row| row.len() == width),
            "Неверные веса классификатора"
        );
        let frames = features.len() / width;
        let mut mean = vec![0f64; width];
        for (i, x) in features.iter().enumerate() {
            mean[i % width] += *x as f64 / frames as f64;
        }
        let logits: Vec<_> = self
            .weight
            .iter()
            .zip(&self.bias)
            .map(|(row, b)| b + row.iter().zip(&mean).map(|(w, m)| w * m).sum::<f64>())
            .collect();
        let max = logits.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let scores: Vec<_> = logits.iter().map(|x| (x - max).exp()).collect();
        let total: f64 = scores.iter().sum();
        ensure!(
            total.is_finite() && total > 0.,
            "Недействительные оценки эмоций"
        );
        Ok(Value::Object(
            self.labels
                .iter()
                .cloned()
                .zip(scores.into_iter().map(|x| json!(x / total)))
                .collect(),
        ))
    }
}

#[test]
fn filterbank_is_centered_per_band() -> Result<()> {
    let mut input: Vec<_> = (0..16000).map(|i| (i as f32 / 83.).sin()).collect();
    let (n, f) = fbank(&mut input)?;
    assert_eq!((n, f.len()), (98, 98 * 80));
    for i in 0..80 {
        assert!(f[i..].iter().step_by(80).sum::<f32>().abs() < 0.001);
    }
    Ok(())
}
