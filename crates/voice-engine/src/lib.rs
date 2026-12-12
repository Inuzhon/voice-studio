//! Synthesis for whole takes and fragments. Only a previously confirmed order
//! can select a remote engine. Local batches cannot submit paid requests.
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, path::Path};
use voice_speech::zonos;

pub mod qwen;
mod remote;
mod vox;

pub use remote::{Order, decode};

const VOX: &str = "VoxCPM2";
const ZONOS: &str = "ZONOS3-Mini";

pub fn is_local(name: &str) -> bool {
    matches!(name, VOX | ZONOS) || qwen::is_qwen(name)
}

/// Read installed model status without starting workers or opening the key vault.
pub fn status(root: &Path) -> BTreeMap<&'static str, String> {
    let mut models = BTreeMap::from([
        (VOX, vox::status(&root.join("vox"))),
        (ZONOS, zonos::status(&root.join("zonos"))),
    ]);
    for mode in qwen::Variant::ALL {
        models.insert(mode.name(), qwen::status(root, mode));
    }
    models
}

pub enum Engine<'a> {
    Vox,
    Qwen(qwen::Variant),
    Zonos,
    Remote(&'a Order),
}

impl<'a> Engine<'a> {
    pub fn new(name: &str, order: Option<&'a Order>) -> Result<Self> {
        if let Some(order) = order {
            ensure!(name == order.label(), "Провайдер или голос изменился");
            return Ok(Self::Remote(order));
        }
        Ok(match name {
            VOX => Self::Vox,
            ZONOS => Self::Zonos,
            _ => Self::Qwen(
                qwen::Variant::parse(name)
                    .context("Неизвестная модель или нет подтверждённого заказа")?,
            ),
        })
    }

    pub fn progress(&self) -> &'static str {
        match self {
            Self::Remote(_) => "Получаю речь от провайдера",
            _ => "Синтез речи",
        }
    }

    pub fn style<'s>(&self, style: &'s str, zonos_style: &'s str) -> &'s str {
        match self {
            Self::Zonos => zonos_style,
            Self::Vox => style,
            Self::Qwen(_) | Self::Remote(_) => "",
        }
    }

    pub fn render(
        &self,
        root: &Path,
        text: &str,
        style: &str,
        sample: Option<&Path>,
        out: &Path,
    ) -> Result<()> {
        ensure!(!out.try_exists()?, "Файл дубля уже существует");
        match self {
            Self::Vox => vox::synth(&root.join("vox"), text, style, sample, out),
            Self::Qwen(mode) => qwen::render(
                root,
                *mode,
                text,
                sample.context("Нужен образец голоса")?,
                out,
            ),
            Self::Zonos => zonos::synth(&root.join("zonos"), text, style, sample, out),
            Self::Remote(order) => order.render_inner(text, out, false).map(|_| ()),
        }
    }
}

/// Render a local variant. Cloud model names are rejected even with a stored key.
pub fn synth(
    root: &Path,
    engine: &str,
    text: &str,
    style: &str,
    sample: Option<&Path>,
    out: &Path,
) -> Result<()> {
    Engine::new(engine, None)?.render(root, text, style, sample, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    const QWEN: &str = "Qwen3-TTS";

    #[test]
    fn no_paid_fallback_and_no_launch_on_missing_reference() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let out = dir.path().join("take.wav");
        for name in [
            "ElevenLabs",
            "OpenRouter",
            "Fish Audio",
            "Yandex SpeechKit",
            "unknown",
        ] {
            assert!(!is_local(name));
            assert!(synth(dir.path(), name, "Тест", "", None, &out).is_err());
        }
        let missing = synth(dir.path(), QWEN, "Тест", "", None, &out).unwrap_err();
        assert!(missing.to_string().contains("образец"));
        assert!(dir.path().read_dir()?.next().is_none());
        Ok(())
    }

    #[test]
    fn status_matches_local_routes_and_styles() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let models = status(dir.path());
        assert_eq!(models.len(), 6);
        for mode in qwen::Variant::ALL {
            let id = mode.name();
            assert!(is_local(id) && models.contains_key(id));
            assert!(matches!(Engine::new(id,None)?, Engine::Qwen(actual) if actual == mode));
            assert!(
                synth(
                    dir.path(),
                    id,
                    "Тест",
                    "",
                    None,
                    &dir.path().join("test.wav")
                )
                .unwrap_err()
                .to_string()
                .contains("образец")
            );
        }
        assert!(!is_local("Qwen3-TTS unknown"));
        for (engine, style) in [(VOX, "тихо"), (ZONOS, "seed=3"), (QWEN, "")] {
            assert!(is_local(engine));
            assert!(!models[engine].starts_with("OK"));
            let renderer = Engine::new(engine, None)?;
            assert_eq!(renderer.style("тихо", "seed=3"), style);
        }
        assert!(dir.path().read_dir()?.next().is_none());
        Ok(())
    }
}
