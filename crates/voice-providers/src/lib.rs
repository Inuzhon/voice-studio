//! External speech providers and credentials of the current Windows user.
//! Callers authorize the user and confirm each job before preparing an order.
//! Only text, model and the provider-side voice ID go to TTS.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
pub mod eleven;
mod transport;
mod vault;
use transport::Request;
pub const ELEVEN: &str = "ElevenLabs";
/// A definitive quota rejection. Connection failures are deliberately not
/// represented by this type because their billing outcome is unknown.
#[derive(Debug)]
pub struct QuotaExceeded;
impl std::fmt::Display for QuotaExceeded {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Недостаточно кредитов ElevenLabs")
    }
}
impl std::error::Error for QuotaExceeded {}

pub const ROUTER: &str = "OpenRouter";
const FISH: &str = "Fish Audio";
const YA: &str = "Yandex SpeechKit";
const PROVIDERS: [&str; 4] = [ELEVEN, ROUTER, FISH, YA];

pub fn supports(name: &str) -> bool {
    PROVIDERS.contains(&name)
}

/// Store a key for a known provider, or delete it with `None`.
pub fn change_key(provider: &str, value: Option<&str>) -> Result<()> {
    ensure!(supports(provider), "Неизвестный провайдер");
    vault::change(provider, value)
}

pub fn status() -> Value {
    Value::Object(
        PROVIDERS
            .into_iter()
            .map(|name| (name.into(), json!(vault::read(name).is_ok())))
            .collect(),
    )
}

pub fn openrouter_catalog() -> Result<Value> {
    let bytes = Request::get("https://openrouter.ai/api/v1/audio/speech/models").send()?;
    catalog(&serde_json::from_slice(&bytes)?)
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
pub struct Settings {
    pub model: String,
    pub voice: String,
    pub format: String,
    #[serde(default)]
    pub tuning: Option<Tuning>,
}

#[derive(Clone, Copy, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Tuning {
    pub stability: u8,
    pub similarity: u8,
    pub seed: Option<u32>,
}

/// Validated synthesis settings bound to the current credential fingerprint.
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
        tuning,
    } = options;
    if let Some(t) = tuning {
        ensure!(
            provider == ELEVEN && model == "eleven_v4" && t.stability <= 100 && t.similarity <= 100,
            "Проверь настройки Eleven v4"
        );
    }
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
            let mut payload = json!({"model_id":model,"text":text});
            if let Some(t) = tuning {
                payload["voice_settings"] = json!({"stability":f64::from(t.stability)/100.0,"similarity_boost":f64::from(t.similarity)/100.0});
                if let Some(seed) = t.seed {
                    payload["seed"] = json!(seed);
                }
            }
            (
                format!(
                    "https://api.elevenlabs.io/v1/text-to-speech/{voice}?output_format=mp3_44100_128"
                ),
                payload.to_string(),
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

pub fn prompt(text: &str, tag: &str) -> String {
    if tag.is_empty() {
        text.to_owned()
    } else {
        format!("[{tag}] {text}")
    }
}

pub struct Rendered {
    pub bytes: Vec<u8>,
    pub format: String,
    pub cost: Option<u32>,
}

/// Validate without sending anything or retaining a copy of the key.
pub fn prepare(engine: &str, options: Settings, text: &str, tag: &str) -> Result<Order> {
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
    build(engine, &options, &prompt(text, tag), "")?;
    let key = vault::read(engine)?;
    Ok(Order {
        provider: engine.into(),
        options,
        tag: tag.into(),
        fingerprint: blake3::hash(key.as_bytes()),
    })
}
impl Order {
    pub fn label(&self) -> String {
        let label = format!(
            "{} · {} · {}",
            self.provider, self.options.model, self.options.voice
        );
        let label = match self.options.tuning {
            Some(t) => format!("{label} · {} / {}", t.stability, t.similarity),
            None => label,
        };
        if self.tag.is_empty() {
            label
        } else {
            format!("{label} · [{}]", self.tag)
        }
    }

    /// Submit one request, with no automatic retry if the provider fails.
    pub fn render(&self, text: &str, metered: bool) -> Result<Rendered> {
        let key = vault::read(&self.provider)?;
        ensure!(
            blake3::hash(key.as_bytes()) == self.fingerprint,
            "Ключ изменён. Подтверди отправку заново."
        );
        let req = build(
            &self.provider,
            &self.options,
            &prompt(text, &self.tag),
            &key,
        )?;
        let (bytes, cost) = if metered {
            req.metered()?
        } else {
            (req.send()?, None)
        };
        Ok(Rendered {
            bytes,
            format: self.options.format.clone(),
            cost,
        })
    }
}
#[cfg(test)]
mod tests;
