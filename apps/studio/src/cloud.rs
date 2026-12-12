//! One explicitly selected cloud render per job. Only text, model and a
//! provider-side voice ID go to TTS. Casting uses a separate owner-only workflow.
use crate::{arg, team::Author};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::path::Path;
pub use voice_providers::status;
use voice_providers::{self as providers, ELEVEN, ROUTER};

pub(crate) mod actors;

fn owner(author: &Author) -> Result<()> {
    ensure!(
        author.owner(),
        "Внешний синтез доступен только владельцу на компьютере студии"
    );
    Ok(())
}
pub fn manage(author: &Author, v: &Value) -> Result<Value> {
    owner(author)?;
    let provider = arg(v, "provider")?;
    ensure!(providers::supports(provider), "Неизвестный провайдер");
    match arg(v, "action")? {
        "save" => providers::change_key(provider, Some(arg(v, "key")?.trim()))?,
        "remove" => providers::change_key(provider, None)?,
        "catalog" if provider == ROUTER => return providers::openrouter_catalog(),
        "voices" if provider == ELEVEN => return providers::eleven::voices(),
        _ => bail!("Недоступная операция"),
    }
    Ok(status())
}

pub struct Order(providers::Order);

pub fn prepare(author: &Author, engine: &str, v: &Value, text: &str) -> Result<Option<Box<Order>>> {
    if !providers::supports(engine) {
        ensure!(
            v["cloud"].is_null(),
            "Параметры провайдера переданы локальной модели"
        );
        return Ok(None);
    }
    owner(author)?;
    ensure!(
        v["confirmed"] == true && v["casting"].is_null(),
        "Подтверди отдельный внешний запрос без повторов"
    );
    let options = serde_json::from_value(v["cloud"].clone()).context("Выбери модель и голос")?;
    let tag = v["emotionTag"].as_str().unwrap_or("");
    let order = providers::prepare(engine, options, text, tag)?;
    Ok(Some(Box::new(Order(order))))
}

impl Order {
    pub fn label(&self) -> String {
        self.0.label()
    }

    pub fn render(&self, text: &str, out: &Path) -> Result<()> {
        self.render_inner(text, out, false).map(|_| ())
    }

    pub fn render_inner(&self, text: &str, out: &Path, metered: bool) -> Result<Option<u32>> {
        let response = self.0.render(text, metered)?;
        decode(&response.bytes, &response.format, out)?;
        Ok(response.cost)
    }
}

fn decode(bytes: &[u8], kind: &str, out: &Path) -> Result<()> {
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
    let pcm = crate::audio::decode(&raw, &ready, "anull", kind)?;
    ensure!(
        (4800..=48000 * 120).contains(&pcm.len()) && crate::audio::measure(&pcm).peak > -60.,
        "Провайдер вернул тишину или недопустимую длину"
    );
    std::fs::hard_link(ready, out)?;
    Ok(())
}
#[cfg(test)]
mod tests;
