use crate::audio;
use anyhow::{Context, Result, bail, ensure};
use candle_core::{DType, Device};
use serde_json::{Value, json};
use std::path::Path;
use talechime_qwen3_tts::{AudioBuffer, Language, Qwen3TTS, SynthesisOptions, VoiceClonePrompt};
use voice_inference::{Model, Request};

enum Engine {
    Qwen(Box<Qwen3TTS>, Option<(blake3::Hash, VoiceClonePrompt)>),
    Vox(
        Box<voxcpm::Model>,
        Option<(blake3::Hash, voxcpm::Reference)>,
    ),
}

#[derive(Default)]
pub struct Synth {
    // At most one resident TTS model and one reference, even on a long queue.
    current: Option<(Model, bool, Engine)>,
}

impl Synth {
    fn load(&mut self, root: &Path, model: Model, cuda: bool) -> Result<&mut Engine> {
        if self
            .current
            .as_ref()
            .is_none_or(|(m, c, _)| (*m, *c) != (model, cuda))
        {
            self.current = None;
            let device = if cuda {
                talechime_qwen3_tts::device::cuda(0)?
            } else {
                Device::Cpu
            };
            #[cfg(feature = "cuda")]
            if cuda {
                let stream = device.as_cuda_device()?.cuda_stream();
                let gpu = stream.context();
                ensure!(gpu.compute_capability()?.0 >= 8, "Требуется CUDA с BF16");
                let gib = if model == Model::Qwen { 4 } else { 6 };
                ensure!(
                    gpu.mem_get_info()?.0 >= gib << 30,
                    "Для загрузки модели нужно {gib} ГиБ видеопамяти"
                );
            }
            audio::verify(root, model.folder())?;
            let dir = root.join(model.folder());
            let engine = match model {
                Model::Qwen | Model::Qwen17 => Engine::Qwen(
                    Box::new(Qwen3TTS::from_pretrained(
                        dir.to_str().context("Путь к Qwen должен быть в UTF-8")?,
                        device,
                    )?),
                    None,
                ),
                Model::Vox => Engine::Vox(
                    Box::new(voxcpm::Model::load_original(
                        &dir,
                        &device,
                        if cuda { DType::BF16 } else { DType::F32 },
                        &|| false,
                    )?),
                    None,
                ),
            };
            self.current = Some((model, cuda, engine));
        }
        Ok(&mut self.current.as_mut().unwrap().2)
    }

    pub fn render(&mut self, root: &Path, req: &Request) -> Result<Value> {
        let Request::Synth {
            model,
            cuda,
            text,
            style,
            reference,
            output,
            seed,
        } = req
        else {
            bail!("Нужна реплика")
        };
        let text = text.trim();
        ensure!(
            !text.is_empty()
                && !text.contains('\0')
                && text.len() <= 8192
                && style.chars().count() <= 500,
            "Проверь длину реплики и описания"
        );
        ensure!(
            output.is_absolute()
                && !output.try_exists()?
                && output
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("wav")),
            "Нужен новый WAV по абсолютному пути"
        );
        let parent = output.parent().context("Нет папки дубля")?;
        ensure!(
            fs2::available_space(parent)? > 100_000_000,
            "Недостаточно места для дубля"
        );
        let vox = *model == Model::Vox;
        ensure!(
            if vox {
                text.chars().count() <= 1500
            } else {
                reference.is_some() && style.is_empty()
            },
            "Для Qwen нужен образец, для VoxCPM2 до 1500 символов"
        );
        let rate = if vox { 16000 } else { 24000 };
        let input = reference
            .as_deref()
            .map(|p| {
                if !vox {
                    audio::check_reference(p)?;
                }
                audio::samples(p, rate, rate as usize / 5)
            })
            .transpose()?;
        let key = input.as_deref().map(|samples| {
            let mut hash = blake3::Hasher::new();
            for s in samples {
                hash.update(&s.to_le_bytes());
            }
            hash.finalize()
        });
        let (pcm, rate) = match self.load(root, *model, *cuda)? {
            Engine::Qwen(net, cached) => {
                if cached.as_ref().map(|p| p.0) != key {
                    let audio = AudioBuffer::new(input.context("Нужен образец")?, rate);
                    *cached = Some((key.unwrap(), net.create_voice_clone_prompt(&audio, None)?));
                }
                let opts = SynthesisOptions {
                    max_length: 240,
                    top_p: 1.,
                    seed: Some((*seed).into()),
                    ..Default::default()
                };
                let (out, codes) = net.synthesize_voice_clone_debug(
                    text,
                    &cached.as_ref().unwrap().1,
                    Language::Russian,
                    Some(opts),
                )?;
                ensure!(
                    out.sample_rate == 24000 && codes.len() < 240,
                    "Оборванный дубль Qwen"
                );
                (out.samples, 24000)
            }
            Engine::Vox(net, cached) => {
                let reference = if let Some(samples) = input {
                    if cached.as_ref().map(|p| p.0) != key {
                        *cached = Some((key.unwrap(), net.reference(&samples, None, &|| false)?));
                    }
                    cached.as_ref().map(|p| &p.1)
                } else {
                    None
                };
                let prompt = if style.trim().is_empty() {
                    text.to_owned()
                } else {
                    format!("({}){text}", style.replace(['(', ')', '（', '）'], ""))
                };
                let opts = voxcpm::Options {
                    seed: (*seed).into(),
                    ..Default::default()
                };
                let mut pcm = Vec::new();
                let outcome = net.generate(&prompt, reference, &opts, &|| false, |chunk| {
                    pcm.extend_from_slice(chunk);
                    Ok(())
                })?;
                ensure!(outcome == voxcpm::Outcome::Eos, "Оборванный дубль VoxCPM2");
                (pcm, voxcpm::SAMPLE_RATE)
            }
        };
        audio::publish(output, rate, &pcm)?;
        Ok(json!({"rate":rate,"samples":pcm.len(),"seed":seed}))
    }
}
