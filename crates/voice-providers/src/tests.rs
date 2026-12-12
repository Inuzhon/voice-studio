use super::*;

fn settings(model: &str, voice: &str, format: &str) -> Settings {
    Settings {
        model: model.into(),
        voice: voice.into(),
        format: format.into(),
        tuning: None,
    }
}

#[test]
fn v4_tuning_is_explicit_and_bounded() -> Result<()> {
    let mut s = settings("eleven_v4", "voice", "mp3");
    s.tuning = Some(Tuning {
        stability: 30,
        similarity: 95,
        seed: Some(42),
    });
    let body = |s: &Settings| -> Result<Value> {
        Ok(serde_json::from_str(
            &build(ELEVEN, s, "Привет", "demo")?.body.unwrap(),
        )?)
    };
    let v = body(&s)?;
    assert_eq!(v["seed"], 42);
    assert_eq!(
        v["voice_settings"],
        json!({"stability":0.3,"similarity_boost":0.95})
    );
    s.tuning.as_mut().unwrap().seed = None;
    assert!(body(&s)?.get("seed").is_none());
    s.model = "eleven_v3".into();
    assert!(body(&s).is_err());
    s.model = "eleven_v4".into();
    s.tuning.as_mut().unwrap().stability = 101;
    assert!(body(&s).is_err());
    Ok(())
}
#[test]
fn provider_contracts() -> Result<()> {
    let t = "Фраза \"да\"\n+ &";
    let key = "test-only";
    let req = build(ROUTER, &settings("a/b", "Kore", "wav"), t, key)?;
    assert_eq!(req.url, "https://openrouter.ai/api/v1/audio/speech");
    assert_eq!(req.headers[1], "Authorization: Bearer test-only");
    assert_eq!(
        serde_json::from_str::<Value>(&req.body.unwrap())?,
        json!({"input":t,"model":"a/b","voice":"Kore","response_format":"wav"})
    );
    let req = build(ELEVEN, &settings("eleven_v3", "abc_123", "mp3"), t, key)?;
    assert!(req.url.ends_with("/abc_123?output_format=mp3_44100_128"));
    assert_eq!(req.headers[1], "xi-api-key: test-only");
    assert_eq!(
        serde_json::from_str::<Value>(&req.body.unwrap())?,
        json!({"text":t,"model_id":"eleven_v3"})
    );
    let req = build(FISH, &settings("s3-pro", "my-id", "wav"), t, key)?;
    assert_eq!(req.headers[2], "model: s3-pro");
    assert_eq!(
        serde_json::from_str::<Value>(&req.body.unwrap())?,
        json!({"text":t,"reference_id":"my-id","format":"wav"})
    );
    let req = build(YA, &settings("v1", "jane", "mp3"), "я +&", key)?;
    assert_eq!(req.headers[1], "Authorization: Api-Key test-only");
    assert_eq!(
        req.body.unwrap(),
        "lang=ru-RU&format=mp3&voice=jane&text=%D1%8F%20%2B%26"
    );
    assert!(build(YA, &settings("v1", "jane", "mp3"), &"я".repeat(3000), key).is_err());
    assert!(build(ELEVEN, &settings("eleven_v3", "../x", "mp3"), t, key).is_err());
    assert!(build(FISH, &settings("s3-pro\nheader", "abc", "wav"), t, key).is_err());
    assert!(
        Request::get("https://openrouter.ai.example.invalid/")
            .send()
            .is_err()
    );
    Ok(())
}

#[test]
fn only_compatible_voices() -> Result<()> {
    let model = |id: &str, formats: Value, voices: Value| json!({"id":id,"output_modalities":[{"type":"speech","supported_parameters":{"response_format":{"values":formats},"voice":{"values":voices}}}]});
    let doc = json!({"data":[
        model("one/normal",json!(["mp3","wav"]),json!(["ru-RU-Lev:MAI-Voice-2.1","<script>"])),
        model("two/pcm",json!(["pcm"]),json!(["name"])),
        model("three/clone",json!(["mp3"]),json!([]))
    ]});
    assert_eq!(
        catalog(&doc)?,
        json!([{"id":"one/normal","format":"wav","voices":["ru-RU-Lev:MAI-Voice-2.1"]}])
    );
    Ok(())
}

#[test]
fn invalid_orders_are_rejected_before_credentials_are_read() {
    let standard = || settings("eleven_multilingual_v2", "abc", "mp3");
    let expressive = || settings("eleven_v3", "abc", "mp3");
    assert!(prepare(ELEVEN, standard(), "текст", "angry").is_err());
    assert!(prepare(ELEVEN, expressive(), "текст", "angry]\n").is_err());
    assert!(prepare(ELEVEN, expressive(), &"я".repeat(5000), "angry").is_err());
    assert!(prepare("unknown", expressive(), "текст", "").is_err());
    assert!(change_key("unknown", Some("synthetic-value")).is_err());
    assert_eq!(prompt("текст", ""), "текст");
    assert_eq!(prompt("текст", "angry"), "[angry] текст");
}

#[test]
#[ignore = "System curl and loopback only"]
fn post_to_local_fixture() -> Result<()> {
    use std::{thread, time::Duration};
    use tiny_http::{Method, Response, Server};
    let server = Server::http("127.0.0.1:0").map_err(|e| anyhow::anyhow!("{e}"))?;
    let addr = server.server_addr();
    let t = "Я говорю \"тест\".\nurl = \"https://example.invalid\"";
    let mut request = build(ROUTER, &settings("a/b", "Kore", "wav"), t, "synthetic-only")?;
    request.url = format!("http://{addr}/speech");
    let task = thread::spawn(move || request.send());
    let mut incoming = server
        .recv_timeout(Duration::from_secs(8))?
        .context("Нет запроса")?;
    assert_eq!(incoming.method(), &Method::Post);
    assert!(
        incoming
            .headers()
            .iter()
            .any(|h| h.field.equiv("Authorization") && h.value == "Bearer synthetic-only")
    );
    let body: Value = serde_json::from_reader(incoming.as_reader())?;
    assert_eq!(body["input"], t);
    incoming.respond(Response::from_data(vec![0, 255, 1, 2]))?;
    assert_eq!(task.join().unwrap()?, [0, 255, 1, 2]);
    Ok(())
}

#[test]
#[ignore = "Public OpenRouter catalog, no credentials"]
fn public_catalog_smoke() -> Result<()> {
    let list = openrouter_catalog()?;
    assert!(!list[0]["voices"][0].as_str().unwrap().is_empty());
    println!("{} models", list.as_array().unwrap().len());
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "Temporary unique Windows credential"]
fn credential_roundtrip() -> Result<()> {
    let name = format!("test-{:032x}", rand::random::<u128>());
    assert!(vault::read(&name).is_err());
    vault::change(&name, Some("synthetic-value"))?;
    let result = vault::read(&name);
    vault::change(&name, None)?;
    assert_eq!(result?, "synthetic-value");
    assert!(vault::read(&name).is_err());
    Ok(())
}
