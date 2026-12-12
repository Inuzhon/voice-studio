//! A confirmed render is tied to one phrase and cannot be retried automatically.
use anyhow::{Context, Result, ensure};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use voice_core::audio;

pub struct Order {
    provider: voice_providers::Order,
    confirmation: Confirmation,
}

struct Confirmation {
    text: String,
    submitted: AtomicBool,
}

impl Confirmation {
    fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            submitted: AtomicBool::new(false),
        }
    }

    fn claim(&self, text: &str, out: &Path) -> Result<()> {
        ensure!(
            self.text == text,
            "Текст изменился. Подтверди отправку заново."
        );
        ensure!(!out.try_exists()?, "Файл дубля уже существует");
        ensure!(out.parent().is_some_and(Path::is_dir), "Нет каталога дубля");
        ensure!(
            !self.submitted.swap(true, Ordering::Relaxed),
            "Заказ уже отправлен. Проверь списания."
        );
        Ok(())
    }
}

impl Order {
    /// The caller checks permission and confirms this exact request first.
    pub fn prepare(
        engine: &str,
        options: voice_providers::Settings,
        text: &str,
        tag: &str,
    ) -> Result<Self> {
        Ok(Self {
            provider: voice_providers::prepare(engine, options, text, tag)?,
            confirmation: Confirmation::new(text),
        })
    }

    pub fn label(&self) -> String {
        self.provider.label()
    }

    pub fn render_inner(&self, text: &str, out: &Path, metered: bool) -> Result<Option<u32>> {
        self.confirmation.claim(text, out)?;
        let response = self.provider.render(text, metered)?;
        decode(&response.bytes, &response.format, out)?;
        Ok(response.cost)
    }
}

/// Validate a cloud response or preview before publishing its normalized WAV.
pub fn decode(bytes: &[u8], kind: &str, out: &Path) -> Result<()> {
    let valid = match kind {
        "wav" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE"),
        "mp3" => bytes.starts_with(b"ID3") || matches!(bytes,[0xff,b,..] if b&0xe0==0xe0),
        _ => false,
    };
    ensure!(
        valid,
        "Ответ не содержит ожидаемый {kind}. Перед повтором проверь списания."
    );
    let dir = tempfile::tempdir_in(out.parent().context("Нет каталога дубля")?)?;
    let raw = dir.path().join(format!("response.{kind}"));
    std::fs::write(&raw, bytes)?;
    let ready = dir.path().join("decoded.wav");
    let pcm = audio::decode(&raw, &ready, "anull", kind)?;
    ensure!(
        (4800..=48000 * 120).contains(&pcm.len()) && audio::measure(&pcm).peak > -60.,
        "Провайдер вернул тишину или недопустимую длину"
    );
    std::fs::hard_link(ready, out)?;
    Ok(())
}

#[test]
fn one_confirmation_covers_one_attempt_and_one_phrase() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let confirmation = Confirmation::new("Запись");
    let dest = dir.path().join("dub.wav");
    assert!(confirmation.claim("Другой текст", &dest).is_err());
    assert!(
        confirmation
            .claim("Запись", &dir.path().join("missing/dub.wav"))
            .is_err()
    );
    let existing = dir.path().join("existing.wav");
    std::fs::write(&existing, b"preserve")?;
    assert!(confirmation.claim("Запись", &existing).is_err());
    confirmation.claim("Запись", &dest)?;
    assert!(confirmation.claim("Запись", &dest).is_err());
    assert!(!dest.exists());
    Ok(())
}
