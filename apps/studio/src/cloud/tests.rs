use super::*;
use serde_json::json;
use std::path::Path;

fn user(id: &str) -> Author {
    Author {
        id: id.into(),
        name: "Тест".into(),
        role: "editor".into(),
    }
}

#[test]
fn no_implicit_billing() {
    let owner = user("owner");
    let editor = user("writer");
    let op = json!({"op":"provider","action":"catalog","provider":ROUTER});
    assert!(crate::team::allow(&editor, &op).is_err());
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
fn malformed_audio_is_rejected() {
    assert!(decode(b"error", "wav", Path::new("unused")).is_err());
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
