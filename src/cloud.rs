//! One explicitly selected cloud render per job. Only text, model and a
//! provider-side voice ID go to TTS. Casting uses a separate owner-only workflow.
use crate::{arg, team::Author};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
pub(crate) mod actors;
mod transport;
mod vault;
use transport::Request;
const ELEVEN: &str = "ElevenLabs";
const ROUTER: &str = "OpenRouter";
const FISH: &str = "Fish Audio";
const YA: &str = "Yandex SpeechKit";
const PROVIDERS: [&str; 4] = [ELEVEN, ROUTER, FISH, YA];

pub fn status() -> Value {
    Value::Object(
        PROVIDERS
            .into_iter()
            .map(|name| (name.into(), json!(vault::read(name).is_ok())))
            .collect(),
    )
}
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
    ensure!(PROVIDERS.contains(&provider), "Неизвестный провайдер");
    match arg(v, "action")? {
        "save" => vault::change(provider, Some(arg(v, "key")?.trim()))?,
        "remove" => vault::change(provider, None)?,
        "catalog" if provider == ROUTER => {
            let bytes = Request::get("https://openrouter.ai/api/v1/audio/speech/models").send()?;
            return catalog(&serde_json::from_slice(&bytes)?);
        }
        "voices" if provider == ELEVEN => {
            let mut r = Request::get("https://api.elevenlabs.io/v2/voices?page_size=100");
            r.headers
                .push(format!("xi-api-key: {}", vault::read(provider)?));
            let info: Value = serde_json::from_slice(&r.send()?)?;
            let voices = info["voices"]
                .as_array()
                .context("Нет списка голосов")?
                .iter()
                .filter_map(|voice| {
                    let id = voice["voice_id"].as_str()?;
                    simple(id).then(|| json!({"id":id,"name":voice["name"].as_str().unwrap_or(id)}))
                })
                .take(100)
                .collect::<Vec<_>>();
            return Ok(json!({"voices":voices,"more":info["has_more"]==true}));
        }
        _ => bail!("Недоступная операция"),
    }
    Ok(status())
}
fn simple(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}
fn slug(s: &str) -> bool {
    (1..=160).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.:/".contains(&c))
}
fn voice_name(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= 200
        && !s.chars().any(|c| c.is_control() || "<>\"'".contains(c))
}
fn catalog(doc: &Value) -> Result<Value> {
    let mut list = Vec::new();
    for m in doc["data"]
        .as_array()
        .context("Нет каталога речи")?
        .iter()
        .take(500)
    {
        let Some(id) = m["id"].as_str().filter(|s| slug(s)) else {
            continue;
        };
        let Some(output) = m["output_modalities"]
            .as_array()
            .and_then(|a| a.iter().find(|f| f["type"] == "speech"))
        else {
            continue;
        };
        let p = &output["supported_parameters"];
        let formats = &p["response_format"]["values"];
        let Some(format) = ["wav", "mp3"]
            .into_iter()
            .find(|&f| formats.as_array().is_some_and(|a| a.iter().any(|v| v == f)))
        else {
            continue;
        };
        let voices: Vec<_> = p["voice"]["values"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|s| voice_name(s))
            .take(1000)
            .collect();
        if voices.is_empty() {
            continue;
        }
        list.push(json!({"id":id,"format":format,"voices":voices}));
    }
    ensure!(!list.is_empty(), "В каталоге нет подходящих моделей");
    Ok(json!(list))
}
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Settings {
    model: String,
    voice: String,
    format: String,
}
pub struct Order {
    provider: String,
    options: Settings,
    tag: String,
    fingerprint: blake3::Hash,
}
fn encoded(text: &str) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            s.push(char::from(b))
        } else {
            let _ = write!(s, "%{b:02X}");
        }
    }
    s
}
fn build(provider: &str, options: &Settings, text: &str, key: &str) -> Result<Request> {
    let Settings {
        model,
        voice,
        format,
    } = options;
    ensure!(
        !text.trim().is_empty() && text.chars().count() <= 5000,
        "Для внешнего синтеза нужно от 1 до 5000 символов"
    );
    ensure!(slug(model) && voice_name(voice), "Проверь модель и голос");
    let mut headers = vec!["Content-Type: application/json".to_owned()];
    let (url, body) = match provider {
        ROUTER => {
            ensure!(
                model.contains('/') && matches!(format.as_str(), "wav" | "mp3"),
                "Проверь формат OpenRouter"
            );
            headers.push(format!("Authorization: Bearer {key}"));
            (
                "https://openrouter.ai/api/v1/audio/speech".into(),
                json!({"model":model,"voice":voice,"input":text,"response_format":format})
                    .to_string(),
            )
        }
        ELEVEN => {
            ensure!(
                matches!(
                    model.as_str(),
                    "eleven_v3"
                        | "eleven_v4"
                        | "eleven_v4_turbo"
                        | "eleven_multilingual_v2"
                        | "eleven_flash_v2_5"
                        | "eleven_turbo_v2_5"
                ) && simple(voice)
                    && format == "mp3",
                "Нужны модель ElevenLabs и идентификатор голоса"
            );
            headers.push(format!("xi-api-key: {key}"));
            (
                format!(
                    "https://api.elevenlabs.io/v1/text-to-speech/{voice}?output_format=mp3_44100_128"
                ),
                json!({"model_id":model,"text":text}).to_string(),
            )
        }
        FISH => {
            ensure!(
                matches!(model.as_str(), "s3-pro" | "s2.1-pro" | "s2-pro" | "s1")
                    && simple(voice)
                    && format == "wav",
                "Проверь модель и ID голоса Fish Audio"
            );
            headers.push(format!("Authorization: Bearer {key}"));
            headers.push(format!("model: {model}"));
            (
                "https://api.fish.audio/v1/tts".into(),
                json!({"text":text,"reference_id":voice,"format":"wav"}).to_string(),
            )
        }
        YA => {
            ensure!(
                model == "v1" && format == "mp3" && simple(voice),
                "Проверь голос SpeechKit API v1"
            );
            headers[0] = "Content-Type: application/x-www-form-urlencoded".into();
            headers.push(format!("Authorization: Api-Key {key}"));
            let body = format!("lang=ru-RU&format=mp3&voice={voice}&text={}", encoded(text));
            ensure!(body.len() <= 15000, "Слишком длинная фраза для SpeechKit");
            (
                "https://tts.api.cloud.yandex.net/speech/v1/tts:synthesize".into(),
                body,
            )
        }
        _ => bail!("Неизвестный провайдер"),
    };
    Ok(Request {
        url,
        headers,
        body: Some(body),
    })
}
pub fn prepare(author: &Author, engine: &str, v: &Value, text: &str) -> Result<Option<Box<Order>>> {
    if !PROVIDERS.contains(&engine) {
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
    let options: Settings =
        serde_json::from_value(v["cloud"].clone()).context("Выбери модель и голос")?;
    let tag = v["emotionTag"].as_str().unwrap_or("");
    ensure!(
        tag.is_empty()
            || (engine == ELEVEN
                && matches!(
                    options.model.as_str(),
                    "eleven_v3" | "eleven_v4" | "eleven_v4_turbo"
                )
                && tag.len() <= 32
                && tag.bytes().all(|c| c.is_ascii_lowercase() || c == b' ')),
        "Подача доступна для Eleven v3 и v4"
    );
    build(engine, &options, &crate::emotion::prompt(text, tag), "")?;
    let key = vault::read(engine)?;
    Ok(Some(Box::new(Order {
        provider: engine.into(),
        options,
        tag: tag.into(),
        fingerprint: blake3::hash(key.as_bytes()),
    })))
}
impl Order {
    pub fn label(&self) -> String {
        let label = format!(
            "{} · {} · {}",
            self.provider, self.options.model, self.options.voice
        );
        if self.tag.is_empty() {
            label
        } else {
            format!("{label} · [{}]", self.tag)
        }
    }
    pub fn render(&self, text: &str, out: &Path) -> Result<()> {
        self.render_inner(text, out, false).map(|_| ())
    }
    pub fn render_inner(&self, text: &str, out: &Path, metered: bool) -> Result<Option<u32>> {
        let key = vault::read(&self.provider)?;
        ensure!(
            blake3::hash(key.as_bytes()) == self.fingerprint,
            "Ключ изменён. Подтверди отправку заново."
        );
        let req = build(
            &self.provider,
            &self.options,
            &crate::emotion::prompt(text, &self.tag),
            &key,
        )?;
        let (data, cost) = if metered {
            req.metered()?
        } else {
            (req.send()?, None)
        };
        decode(&data, &self.options.format, out)?;
        Ok(cost)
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
