//! One explicitly selected cloud render per job. Only text, model and a
//! provider-side voice ID go to TTS. Casting uses a separate owner-only workflow.
use crate::{arg, team::Author};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
pub use voice_engine::Order;
use voice_engine::decode;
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
    let order = Order::prepare(engine, options, text, tag)?;
    Ok(Some(Box::new(order)))
}
#[cfg(test)]
mod tests;
