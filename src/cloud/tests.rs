use super::*;

fn user(id: &str) -> Author {
    Author {
        id: id.into(),
        name: "Тест".into(),
        role: "editor".into(),
    }
}

fn settings(model: &str, voice: &str, format: &str) -> Settings {
    Settings {
        model: model.into(),
        voice: voice.into(),
        format: format.into(),
    }
}

#[test]
fn no_implicit_billing() {
    let owner = user("owner");
    let editor = user("writer");
    let op = json!({"op":"provider","action":"catalog","provider":ROUTER});
    assert!(editor.allow(&op).is_err());
    assert!(manage(&editor, &op).is_err());
    let mut req = json!({"cloud":{"model":"a/b","voice":"Kore","format":"wav"}});
    assert!(prepare(&owner, ROUTER, &req, "текст").is_err());
    req["confirmed"] = json!(true);
    assert!(prepare(&editor, ROUTER, &req, "текст").is_err());
    assert!(prepare(&owner, "VoxCPM2", &req, "текст").is_err());
    req["casting"] = json!({"rounds":5});
    assert!(prepare(&owner, ROUTER, &req, "текст").is_err());
    req["casting"] = Value::Null;
    req["cloud"]["reference_audio"] = json!("sample");
    assert!(prepare(&owner, ROUTER, &req, "текст").is_err());
    assert!(
        prepare(&editor, "Qwen3-TTS", &json!({}), "текст")
            .unwrap()
            .is_none()
    );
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
    assert!(decode(b"error", "wav", Path::new("unused")).is_err());
    Ok(())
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
    let list = manage(
        &user("owner"),
        &json!({"action":"catalog","provider":ROUTER}),
    )?;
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

#[test]
#[ignore = "Requires ffmpeg"]
fn synthetic_audio_roundtrip() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for kind in ["wav", "mp3"] {
        let file = dir.path().join(format!("test.{kind}"));
        let out = dir.path().join(format!("{kind}-converted.wav"));
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=0.5",
                "-ac",
                "2",
            ])
            .arg(&file)
            .status()?;
        assert!(status.success());
        decode(&std::fs::read(file)?, kind, &out)?;
        let pcm = crate::audio::read(&out)?;
        assert!(pcm.len().abs_diff(24000) < 100);
    }
    Ok(())
}
