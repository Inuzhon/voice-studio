//! ElevenLabs casting. A project path, the actor profile and the game WAV stay local.
use super::{ELEVEN, Request, simple, vault};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

fn arg<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().with_context(|| format!("Нет поля {k}"))
}

fn request(endpoint: &str) -> Result<Request> {
    let mut r = Request::get(&format!("https://api.elevenlabs.io/{endpoint}"));
    r.headers
        .push(format!("xi-api-key: {}", vault::read(ELEVEN)?));
    Ok(r)
}
fn response(r: Request) -> Result<Value> {
    serde_json::from_slice(&r.send()?).context("ElevenLabs вернул некорректный ответ")
}
fn fetch_voices() -> Result<Value> {
    response(request("v2/voices?page_size=100")?)
}

fn verified_clone(data: &Value, id: &str) -> bool {
    let check = &data["voice_verification"];
    data["voice_id"] == id
        && data["category"] == "cloned"
        && check["is_verified"] == true
        && check["requires_verification"] == false
}

/// Recheck a pending clone without changing the creation receipt or sending audio.
fn check_clone(id: &str) -> Result<()> {
    let data = response(request(&format!("v1/voices/{id}"))?)?;
    let status = &data["voice_verification"];
    ensure!(
        verified_clone(&data, id),
        "ElevenLabs пока не подтвердил верификацию голоса (is_verified={:?}, requires_verification={:?})",
        status["is_verified"].as_bool(),
        status["requires_verification"].as_bool()
    );
    Ok(())
}

/// A pending receipt is usable only after explicit verification by ElevenLabs.
pub fn check_receipt(voice: &Value) -> Result<()> {
    let id = arg(voice, "id")?;
    ensure!(simple(id), "Неверный ID голоса");
    match voice["verification"].as_bool() {
        Some(false) => Ok(()),
        Some(true) => check_clone(id),
        None => anyhow::bail!("В квитанции отсутствует статус проверки голоса"),
    }
}

/// Compact provider-side voice menu. No signed preview URLs leave the library.
pub fn voices() -> Result<Value> {
    let info = fetch_voices()?;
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
    Ok(json!({"voices":voices,"more":info["has_more"]==true}))
}

pub fn quota() -> Result<Value> {
    let data = response(request("v1/user/subscription")?)?;
    Ok(json!({
        "tier":data["tier"],"used":data["character_count"],"limit":data["character_limit"],
        "reset":data["next_character_count_reset_unix"],"slots":data["voice_limit"],
        "instant":data["can_use_instant_voice_cloning"],"professional":data["can_use_professional_voice_cloning"]
    }))
}
use std::{
    collections::HashMap,
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
struct Demos {
    key: blake3::Hash,
    fetched: Instant,
    urls: HashMap<String, String>,
}
static DEMOS: Mutex<Option<Demos>> = Mutex::new(None);
static CREATION: Mutex<()> = Mutex::new(());
fn safe_demo(url: &str, id: &str) -> bool {
    (url.starts_with(&format!(
        "https://storage.googleapis.com/eleven-public-prod/premade/voices/{id}/"
    )) || url.starts_with(&format!(
        "https://api.us.elevenlabs.io/v1/voices/{id}/previews/audio?"
    ))) && url.len() < 8192
        && !url.contains("..")
        && url
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'"'))
}
/// Casting list with categories and a short-lived preview cache.
pub fn list() -> Result<Value> {
    let key = blake3::hash(vault::read(ELEVEN)?.as_bytes());
    let data = fetch_voices()?;
    let mut urls = HashMap::new();
    let mut items = Vec::new();
    for voice in data["voices"]
        .as_array()
        .context("Нет списка голосов")?
        .iter()
        .take(100)
    {
        let Some(id) = voice["voice_id"].as_str().filter(|v| simple(v)) else {
            continue;
        };
        if let Some(url) = voice["preview_url"].as_str().filter(|u| safe_demo(u, id)) {
            urls.insert(id.to_string(), url.to_string());
        }
        items.push(json!({"id":id,"name":voice["name"].as_str().unwrap_or(id),"category":voice["category"].as_str().unwrap_or(""),"demo":urls.contains_key(id)}));
    }
    *DEMOS.lock().unwrap() = Some(Demos {
        key,
        fetched: Instant::now(),
        urls,
    });
    Ok(json!({"voices":items,"more":data["has_more"]==true}))
}
pub fn preview(id: &str) -> Result<Vec<u8>> {
    let key = blake3::hash(vault::read(ELEVEN)?.as_bytes());
    let url = {
        let guard = DEMOS.lock().unwrap();
        guard
            .as_ref()
            .filter(|d| d.fetched.elapsed() < Duration::from_secs(600) && d.key == key)
            .and_then(|d| d.urls.get(id))
            .context("Обнови список голосов в кастинге")?
            .clone()
    };
    let bytes = Request::get(&url).send()?;
    ensure!(
        bytes.starts_with(b"ID3") || matches!(&bytes[..],[0xff,b,..] if b&0xe0==0xe0),
        "Нет демо в MP3"
    );
    Ok(bytes)
}
fn field<'a>(v: &'a Value, k: &str, min: usize, max: usize) -> Result<&'a str> {
    let text = arg(v, k)?.trim();
    ensure!(
        (min..=max).contains(&text.chars().count())
            && !text
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\r'),
        "Длина {k} должна быть от {min} до {max} символов"
    );
    Ok(text)
}
fn design_body(v: &Value) -> Result<Value> {
    Ok(
        json!({"voice_description":field(v,"description",20,1000)?,"text":field(v,"text",100,1000)?,"model_id":"eleven_ttv_v3","stream_previews":false}),
    )
}
fn post(endpoint: &str, body: Value) -> Result<Value> {
    let mut r = request(endpoint)?;
    r.headers.push("Content-Type: application/json".into());
    r.body = Some(body.to_string());
    response(r)
}
fn design(v: &Value) -> Result<Value> {
    let result = post("v1/text-to-voice/design", design_body(v)?)?;
    let mut previews = Vec::new();
    for p in result["previews"]
        .as_array()
        .context("Нет демо. Проверь историю у провайдера перед повтором.")?
        .iter()
        .take(6)
    {
        let id = arg(p, "generated_voice_id")?;
        let audio = arg(p, "audio_base_64")?;
        ensure!(
            simple(id) && !audio.is_empty() && audio.len() <= 10 * 1024 * 1024,
            "Неподдерживаемая проба"
        );
        previews.push(json!({"id":id,"audio":audio}));
    }
    ensure!(!previews.is_empty(), "Нет голосов в ответе");
    Ok(json!({"previews":previews}))
}
fn clean_sample(data: &[u8], dest: &Path) -> Result<()> {
    ensure!(data.len() <= 36 * 1024 * 1024, "Образец больше 36 МиБ");
    let mut input = hound::WavReader::new(std::io::Cursor::new(data)).context("Нужен PCM WAV")?;
    let spec = input.spec();
    ensure!(
        spec.bits_per_sample == 16
            && spec.sample_format == hound::SampleFormat::Int
            && (1..=2).contains(&spec.channels)
            && (16000..=48000).contains(&spec.sample_rate),
        "Нужен PCM16 WAV, 16–48 кГц, один или два канала"
    );
    ensure!(
        (10 * spec.sample_rate..=180 * spec.sample_rate).contains(&input.duration()),
        "Нужна запись длительностью 10–180 секунд"
    );
    // Only PCM is written, without filenames, comments or ancillary metadata.
    let mut out = hound::WavWriter::create(dest, spec)?;
    let mut peak = 0;
    for sample in input.samples::<i16>() {
        let s = sample?;
        peak = peak.max(s.unsigned_abs());
        out.write_sample(s)?;
    }
    out.finalize()?;
    ensure!(peak > 100, "Запись слишком тихая");
    Ok(())
}
fn created(data: Value) -> Result<Value> {
    let id = arg(&data, "voice_id")?;
    ensure!(simple(id), "Проверь сохранённый голос на сайте ElevenLabs");
    Ok(json!({"id":id,"verification":data["requires_verification"]==true}))
}

/// Only an explicitly confirmed clone may upload an audio sample.
pub fn create_voice(root: &Path, v: &Value, file: Option<&[u8]>) -> Result<Value> {
    let action = arg(v, "action")?;
    match action {
        "design" | "create" | "clone" => {}
        _ => bail!("Неизвестный режим кастинга"),
    }
    ensure!(v["confirmed"] == true, "Подтверди действие в ElevenLabs");
    let _guard = CREATION
        .try_lock()
        .map_err(|_| anyhow::anyhow!("Уже выполняется создание голоса"))?;
    if action == "design" {
        return design(v);
    }
    let name = field(v, "name", 1, 64)?;
    ensure!(!name.chars().any(char::is_control), "Недопустимое имя");
    if action == "create" {
        let id = arg(v, "generated")?;
        ensure!(simple(id), "Недопустимый ID пробы");
        return created(post(
            "v1/text-to-voice",
            json!({"voice_name":name,"voice_description":field(v,"description",20,1000)?,"generated_voice_id":id}),
        )?);
    }
    ensure!(
        v["consent"] == true,
        "Нужно разрешение на клонирование и передачу записи"
    );
    let dir = tempfile::tempdir_in(root)?;
    clean_sample(
        file.context("Выбери WAV диктора")?,
        &dir.path().join("sample.wav"),
    )?;
    let bytes = request("v1/voices/add")?.upload_sample(dir.path(), name)?;
    created(serde_json::from_slice(&bytes)?)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_clone_requires_matching_positive_status() {
        let mut data = json!({"voice_id":"sample","category":"cloned"});
        assert!(!verified_clone(&data, "sample"));
        data["voice_verification"] = json!({"is_verified":true,"requires_verification":false});
        assert!(verified_clone(&data, "sample"));
        assert!(!verified_clone(&data, "other"));
        data["voice_verification"]["requires_verification"] = json!(true);
        assert!(!verified_clone(&data, "sample"));
        data["voice_verification"] = json!({"is_verified":false,"requires_verification":false});
        assert!(!verified_clone(&data, "sample"));
        assert!(check_receipt(&json!({"id":"sample"})).is_err());
    }
    #[test]
    fn wav_validation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let out = dir.path().join("sample.wav");
        let mut bytes = std::io::Cursor::new(Vec::new());
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::new(&mut bytes, spec)?;
        for i in 0..160000 {
            writer.write_sample(if i % 80 < 40 { 500_i16 } else { -500_i16 })?
        }
        writer.finalize()?;
        clean_sample(bytes.get_ref(), &out)?;
        assert_eq!(hound::WavReader::open(out.clone())?.duration(), 160000);
        assert!(clean_sample(&bytes.get_ref()[..200], &out).is_err());
        bytes.get_mut()[44..].fill(0);
        assert!(clean_sample(bytes.get_ref(), &out).is_err());
        Ok(())
    }
    #[test]
    fn creation_requires_confirmation_and_clone_consent() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for action in ["design", "create", "clone"] {
            let error = create_voice(dir.path(), &json!({"action":action}), None).unwrap_err();
            assert!(error.to_string().contains("Подтверди"));
        }
        let request = json!({"action":"clone", "name":"demo", "confirmed":true});
        let error = create_voice(dir.path(), &request, Some(b"ignored")).unwrap_err();
        assert!(error.to_string().contains("разрешение"));
        Ok(())
    }

    #[test]
    #[ignore = "System curl and loopback only"]
    fn multipart_to_local_fixture() -> Result<()> {
        use tiny_http::{Method, Response, Server};
        let server = Server::http("127.0.0.1:0").map_err(|e| anyhow::anyhow!("{e}"))?;
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("sample.wav"), b"synthetic-data")?;
        let request = Request::get(&format!("http://{}/v1/voices/add", server.server_addr()));
        let task = std::thread::spawn(move || request.upload_sample(dir.path(), "@проба"));
        let mut incoming = server
            .recv_timeout(Duration::from_secs(8))?
            .context("Нет запроса")?;
        assert_eq!(incoming.method(), &Method::Post);
        let mut body = String::new();
        incoming.as_reader().read_to_string(&mut body)?;
        assert!(body.contains("name=\"name\"\r\n\r\n@проба"));
        assert!(body.contains("name=\"files\"; filename=\"sample.wav\""));
        assert!(body.contains("audio/wav\r\n\r\nsynthetic-data"));
        incoming.respond(Response::from_string("ok").with_status_code(201))?;
        assert_eq!(task.join().unwrap()?, b"ok");
        Ok(())
    }
    #[test]
    fn design_sends_only_the_prompt_and_test_script() -> Result<()> {
        let text = "а".repeat(100);
        let description = "пробный голос на русском языке";
        let body = design_body(
            &json!({"description":description,"text":text,"reference_audio_base64":"blocked","notes":"private"}),
        )?;
        assert_eq!(
            body,
            json!({"voice_description":description,"text":text,"model_id":"eleven_ttv_v3","stream_previews":false})
        );
        assert!(design_body(&json!({"description":description,"text":"коротко"})).is_err());
        assert!(safe_demo(
            "https://storage.googleapis.com/eleven-public-prod/premade/voices/abc/p.mp3",
            "abc"
        ));
        assert!(!safe_demo(
            "https://storage.googleapis.com/other/abc/p.mp3",
            "abc"
        ));
        assert!(!safe_demo(
            "https://api.us.elevenlabs.io/v1/voices/abc/previews/audio?x=1\nheader",
            "abc"
        ));
        assert_eq!(
            created(json!({"voice_id":"abc","requires_verification":true}))?["verification"],
            true
        );
        Ok(())
    }
}
