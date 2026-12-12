//! ElevenLabs casting. A project path, the actor profile and the game WAV stay local.
use super::{ELEVEN, Request, owner, simple, vault};
use crate::{arg, team::Author};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

fn request(endpoint: &str) -> Result<Request> {
    let mut r = Request::get(&format!("https://api.elevenlabs.io/{endpoint}"));
    r.headers
        .push(format!("xi-api-key: {}", vault::read(ELEVEN)?));
    Ok(r)
}
fn response(r: Request) -> Result<Value> {
    serde_json::from_slice(&r.send()?).context("ElevenLabs вернул некорректный ответ")
}
fn voices() -> Result<Value> {
    response(request("v2/voices?page_size=100")?)
}
fn quota() -> Result<Value> {
    let data = response(request("v1/user/subscription")?)?;
    Ok(json!({
        "tier":data["tier"],"used":data["character_count"],"limit":data["character_limit"],
        "reset":data["next_character_count_reset_unix"],"slots":data["voice_limit"],
        "instant":data["can_use_instant_voice_cloning"],"professional":data["can_use_professional_voice_cloning"]
    }))
}
use crate::{audio, profiles, similarity, studio::Studio};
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
fn list() -> Result<Value> {
    let key = blake3::hash(vault::read(ELEVEN)?.as_bytes());
    let data = voices()?;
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
pub fn preview(author: &Author, id: &str) -> Result<Vec<u8>> {
    owner(author)?;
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
fn score(st: &Studio, v: &Value, bytes: &[u8]) -> Result<Value> {
    ensure!(bytes.len() <= 8 * 1024 * 1024, "Демо больше 8 МиБ");
    let dir = tempfile::tempdir_in(&st.config.root)?;
    let wav = dir.path().join("demo.wav");
    super::decode(bytes, "mp3", &wav)?;
    let pcm = audio::read(&wav)?;
    if pcm.len() > 48000 * 30 {
        audio::write(&wav, &pcm[..48000 * 30])?
    }
    let reference = v["reference"].as_str().unwrap_or("");
    if reference.starts_with("profile:") {
        let m = profiles::assess(st, reference, &wav)?;
        return Ok(json!({"percent":m.percent,"warning":m.warning}));
    }
    let original = st.original(arg(v, "id")?)?;
    let (a, duration, _) = similarity::embedding(&st.config.root, &original)?;
    let (b, _, _) = similarity::embedding(&st.config.root, &wav)?;
    let score = (similarity::cosine(&a, &b)?.max(0.) * 1000.).round() / 10.;
    Ok(
        json!({"percent":score,"warning":(duration<2000).then_some("Меньше двух секунд речи в оригинале. Для надёжности выбери профиль.")}),
    )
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
pub fn api(st: &Studio, author: &Author, v: &Value, file: Option<Vec<u8>>) -> Result<Value> {
    owner(author)?;
    let action = arg(v, "action")?;
    match action {
        "list" => return list(),
        "quota" => return quota(),
        "score" => return score(st, v, file.as_deref().context("Нужно демо")?),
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
    let dir = tempfile::tempdir_in(&st.config.root)?;
    clean_sample(
        &file.context("Выбери WAV диктора")?,
        &dir.path().join("sample.wav"),
    )?;
    let bytes = request("v1/voices/add")?.upload_sample(dir.path(), name)?;
    created(serde_json::from_slice(&bytes)?)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wav_validation_and_owner_access() -> Result<()> {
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
        let guest = Author {
            id: "guest".into(),
            name: "Тест".into(),
            role: "editor".into(),
        };
        assert!(preview(&guest, "voice").is_err());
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
    #[test]
    #[ignore = "Read-only integration check with explicit opt-in"]
    fn connected_account() -> Result<()> {
        if std::env::var("STUDIO_TEST_ELEVEN").as_deref() != Ok("1") {
            return Ok(());
        }
        let user = Author {
            id: "owner".into(),
            name: "Тест".into(),
            role: "owner".into(),
        };
        let result = list()?;
        let demos = result["voices"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["demo"] == true)
            .collect::<Vec<_>>();
        println!("{} playable links", demos.len());
        let mut ok = 0;
        for v in demos {
            if preview(&user, arg(v, "id")?).is_ok() {
                ok += 1
            }
        }
        println!("{ok} MP3");
        ensure!(ok > 0);
        Ok(())
    }
    #[test]
    #[ignore = "Local CPU comparison of stock demos. No synthesis or upload."]
    fn audition_main_roles() -> Result<()> {
        if std::env::var("STUDIO_TEST_ELEVEN").as_deref() != Ok("2") {
            return Ok(());
        }
        let config = crate::catalog::Config::load()?;
        let catalog = crate::catalog::Catalog::load(&config.index)?;
        let scratch = tempfile::tempdir_in(&config.root)?;
        let owner = Author {
            id: "owner".into(),
            name: "Тест".into(),
            role: "owner".into(),
        };
        let mut refs = vec![];
        for label in [
            "INT_PROLO_LI_STICKUP_1",
            "INT_PROLO_CIV_NO_01_L_08",
            "INT_PROLO_CIV_NO_01_L_09",
            "INT_PROLO_ES_REACT1_L_03",
            "INT_PROLO_SEECOP1_L_1",
            "INT_CHASE_ATPOS6_S_J_1",
            "INT_CHASE_GOTOPOS1_J_2",
            "INT_CHASE_GOTOPOS7_S_J_1",
            "INT_CHASE_GOTOPOS9_S_J_1",
            "INT_CHASE_ATPOS2_S_2_J_3",
        ] {
            let line = catalog
                .rows
                .iter()
                .find(|r| r.label == label && r.status == "single")
                .context("Нет оригинала")?;
            let wav = voice_studio::archive::extract(
                &config.tools,
                &line.clip()?,
                &scratch.path().join(label),
            )?;
            let (vector, ms, _) = similarity::embedding(&config.root, &wav)?;
            println!("{label} {ms} ms");
            refs.push(vector);
        }
        for (i, j) in [(0, 0), (1, 1), (0, 1)] {
            let mut values = Vec::new();
            for a in 5 * i..5 * i + 5 {
                for b in 5 * j..5 * j + 5 {
                    if a < b {
                        values.push(similarity::cosine(&refs[a], &refs[b])?)
                    }
                }
            }
            values.sort_by(f64::total_cmp);
            let median = (values[(values.len() - 1) / 2] + values[values.len() / 2]) / 2.;
            println!("groups {i}/{j}: median {median:.3}");
        }
        let data = list()?;
        let mut ranks = [vec![], vec![]];
        for v in data["voices"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["category"] == "premade" && v["demo"] == true)
        {
            let demo = preview(&owner, arg(v, "id")?)?;
            let wav = scratch.path().join(format!("{}.wav", arg(v, "id")?));
            super::super::decode(&demo, "mp3", &wav)?;
            let vector = similarity::embedding(&config.root, &wav)?.0;
            for (i, group) in refs.as_chunks::<5>().0.iter().enumerate() {
                let mut values = group
                    .iter()
                    .map(|reference| similarity::cosine(reference, &vector))
                    .collect::<Result<Vec<_>>>()?;
                values.sort_by(f64::total_cmp);
                ranks[i].push((
                    (values[2].max(0.) * 1000.).round() as i32,
                    arg(v, "name")?.split(" - ").next().unwrap(),
                    arg(v, "id")?,
                ));
            }
        }
        for rank in &mut ranks {
            rank.sort_by_key(|x| std::cmp::Reverse(x.0));
            println!("{} demos, top {:?}", rank.len(), &rank[..rank.len().min(4)]);
        }
        Ok(())
    }
}
