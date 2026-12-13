//! Only fixed HTTPS destinations. Request headers and text travel to
//! system curl over stdin, never through argv, environment or a shell.
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
};

pub(super) struct Request {
    pub url: String,
    pub headers: Vec<String>,
    pub body: Option<String>,
}
impl Request {
    pub fn get(url: &str) -> Self {
        Self {
            url: url.into(),
            headers: vec![],
            body: None,
        }
    }
    fn config(&self) -> String {
        let mut config = format!("url = {}\n", quote(&self.url));
        for header in &self.headers {
            config.push_str(&format!("header = {}\n", quote(header)));
        }
        if let Some(data) = &self.body {
            config.push_str(&format!("data-raw = {}\n", quote(data)));
        }
        config
    }
    pub fn send(self) -> Result<Vec<u8>> {
        Ok(self.transfer(None, false)?.0)
    }
    pub fn metered(self) -> Result<(Vec<u8>, Option<u32>)> {
        self.transfer(None, true)
    }
    pub fn upload_sample(self, dir: &std::path::Path, name: &str) -> Result<Vec<u8>> {
        Ok(self.transfer(Some((dir, name)), false)?.0)
    }
    fn transfer(
        self,
        sample: Option<(&std::path::Path, &str)>,
        metered: bool,
    ) -> Result<(Vec<u8>, Option<u32>)> {
        let preview = self.headers.is_empty()
            && self.body.is_none()
            && sample.is_none()
            && (self
                .url
                .starts_with("https://storage.googleapis.com/eleven-public-prod/")
                || self
                    .url
                    .starts_with("https://api.us.elevenlabs.io/v1/voices/"));
        let allowed = [
            "https://openrouter.ai/",
            "https://api.elevenlabs.io/",
            "https://api.fish.audio/",
            "https://tts.api.cloud.yandex.net/",
        ]
        .iter()
        .any(|base| self.url.starts_with(base))
            || preview;
        #[cfg(test)]
        let allowed = allowed || self.url.starts_with("http://127.0.0.1:");
        ensure!(allowed, "Недопустимый провайдер");
        let mut config = self.config();
        #[cfg(windows)]
        let mut cmd = Command::new(
            std::path::PathBuf::from(
                std::env::var_os("SystemRoot").context("Нет системной папки")?,
            )
            .join("System32/curl.exe"),
        );
        #[cfg(not(windows))]
        let mut cmd = Command::new("curl");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        const MAX: usize = 16 * 1024 * 1024;
        if let Some((dir, name)) = sample {
            ensure!(
                self.body.is_none() && self.url.ends_with("/v1/voices/add"),
                "Недопустимая загрузка"
            );
            cmd.current_dir(dir);
            config.push_str(&format!(
                "form-string = {}\nform = \"files=@sample.wav;type=audio/wav\"\n",
                quote(&format!("name={name}"))
            ));
        }
        cmd.args(["--disable", "--proto", "=https"]);
        #[cfg(test)]
        if self.url.starts_with("http://127.0.0.1:") {
            cmd.args(["--proto", "=http", "--noproxy", "*"]);
        }
        let mut child = cmd
            .args([
                "--silent",
                "--globoff",
                "--connect-timeout",
                "10",
                "--max-time",
                "120",
                "--max-filesize",
                "16777216",
                "--write-out",
                if metered {
                    "%{http_code}\n%header{character-cost}"
                } else {
                    "%{http_code}"
                },
                "--config",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Не удалось запустить системный curl")?;
        let sent = child
            .stdin
            .take()
            .context("Нет входа HTTPS")?
            .write_all(config.as_bytes());
        let mut out = Vec::new();
        let received = child
            .stdout
            .take()
            .context("Нет ответа HTTPS")?
            .take((MAX + 64) as u64)
            .read_to_end(&mut out);
        let status = child.wait()?;
        sent?;
        received?;
        let cost = if metered {
            let pos = out
                .iter()
                .rposition(|b| *b == b'\n')
                .context("Нет метаданных TTS")?;
            let cost = std::str::from_utf8(&out[pos + 1..])
                .ok()
                .and_then(|v| v.trim().parse::<u32>().ok());
            out.truncate(pos);
            cost
        } else {
            None
        };
        ensure!(out.len() <= MAX + 3, "Ответ превышает 16 МиБ");
        ensure!(
            status.success(),
            "Не удалось завершить HTTPS-запрос. Перед повтором проверь списания у провайдера."
        );
        Ok((unpack(out)?, cost))
    }
}
fn quote(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\r', "\\r")
            .replace('\n', "\\n")
            .replace('\t', "\\t")
    )
}
fn unpack(mut bytes: Vec<u8>) -> Result<Vec<u8>> {
    ensure!(bytes.len() >= 3, "Пустой ответ провайдера");
    let status = bytes.split_off(bytes.len() - 3);
    if matches!(status.as_slice(), b"401" | b"403" | b"400" | b"422")
        && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes)
    {
        let detail = &v["detail"];
        match detail["status"].as_str() {
            Some("missing_permissions") => {
                let message = detail["message"].as_str().unwrap_or("");
                let permission = [
                    "voices_write",
                    "voices_read",
                    "text_to_speech",
                    "user_read",
                    "voice_generation",
                ]
                .into_iter()
                .find(|p| message.contains(p))
                .unwrap_or("нужное право");
                bail!("Включи {permission} для ключа ElevenLabs (missing_permissions)")
            }
            Some("invalid_api_key") => bail!("Недействительный ключ ElevenLabs"),
            Some("quota_exceeded") => return Err(super::QuotaExceeded.into()),
            Some(
                "voice_limit_reached"
                | "too_many_voices"
                | "max_voice_limit_reached"
                | "voice_slots_full"
                | "voice_limit_exceeded",
            ) => bail!("ElevenLabs: исчерпаны места для голосов (voice_limit_reached)"),
            Some(
                "voice_add_edit_limit_reached"
                | "voice_add_edit_limit_exceeded"
                | "too_many_voice_adds",
            ) => bail!("ElevenLabs: исчерпан лимит добавлений и изменений голосов"),
            Some(
                "sample_too_long"
                | "audio_too_long"
                | "upload_file_size_exceeded"
                | "file_too_large",
            ) => bail!("ElevenLabs: превышена длина или размер образца"),
            Some("invalid_voice_name" | "invalid_name") => bail!("ElevenLabs отклонил имя голоса"),
            Some("invalid_audio_format" | "invalid_audio" | "invalid_sample") => {
                bail!("ElevenLabs отклонил формат записи")
            }
            Some("voice_verification_required") => bail!("ElevenLabs требует подтверждения голоса"),
            _ => {
                let message = detail["message"]
                    .as_str()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if message.contains("voice")
                    && (message.contains("limit") || message.contains("maximum"))
                {
                    bail!(
                        "Достигнут лимит провайдера на голоса. Проверь подписку и число доступных мест."
                    )
                }
                if message.contains("file size")
                    || message.contains("too large")
                    || message.contains("duration")
                {
                    bail!("Провайдер отклонил размер или длительность образца.")
                }
            }
        }
    }
    match status.as_slice() {
        b"200" | b"201" => Ok(bytes),
        b"401" | b"403" => bail!("Провайдер отказал в доступе. Проверь ключ, регион и права."),
        b"402" => bail!("У провайдера недостаточно средств"),
        b"429" => bail!("Достигнут лимит провайдера. Автоповтора нет."),
        b"400" | b"404" | b"422" => {
            bail!("Провайдер отклонил запрос. Проверь модель, голос, формат и длину текста.")
        }
        _ => bail!("Ошибка HTTP у провайдера. Перед повтором проверь списания."),
    }
}
#[test]
fn no_error_body_or_redirect() {
    for code in ["302", "401", "429", "502"] {
        assert!(
            !unpack(format!("secret{code}").into_bytes())
                .unwrap_err()
                .to_string()
                .contains("secret")
        );
    }
    assert_eq!(unpack(b"audio200".to_vec()).unwrap(), b"audio");
    assert_eq!(quote("a\"\\\nb"), "\"a\\\"\\\\\\nb\"");
}
#[test]
fn quota_rejection_is_distinct_from_an_ambiguous_request() {
    let quota = br#"{"detail":{"status":"quota_exceeded"}}401"#;
    assert!(
        unpack(quota.to_vec())
            .unwrap_err()
            .is::<super::QuotaExceeded>()
    );
    assert!(
        !unpack(b"quota_exceeded503".to_vec())
            .unwrap_err()
            .is::<super::QuotaExceeded>()
    );
}

#[cfg(test)]
mod metering_tests {
    use super::*;
    #[test]
    fn voice_slot_errors_do_not_echo_the_response() {
        let err = unpack(
            br#"{"detail":{"status":"voice_limit_reached","message":"secret"}}400"#.to_vec(),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("voice_limit_reached") && !err.contains("secret"));
    }
    #[test]
    fn permission_errors_do_not_echo_the_response() {
        let error = unpack(
            br#"{"detail":{"status":"missing_permissions","message":"secret voices_write"}}403"#
                .to_vec(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("voices_write") && !error.contains("secret"));
    }
    #[test]
    #[ignore = "System curl and loopback only"]
    fn cost_header_separate_from_binary() -> Result<()> {
        use tiny_http::{Response, Server};
        let server = Server::http("127.0.0.1:0").map_err(|e| anyhow::anyhow!("{e}"))?;
        let req = Request::get(&format!("http://{}/sample", server.server_addr()));
        let t = std::thread::spawn(move || req.metered());
        let client = server
            .recv_timeout(std::time::Duration::from_secs(8))?
            .context("Нет запроса")?;
        client.respond(
            Response::from_data([0, 10, 9, 255].to_vec())
                .with_header(tiny_http::Header::from_bytes("character-cost", "17").unwrap()),
        )?;
        assert_eq!(t.join().unwrap()?, (vec![0, 10, 9, 255], Some(17)));
        Ok(())
    }
}
