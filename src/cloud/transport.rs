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
        self.transfer(None)
    }
    pub fn upload_sample(self, dir: &std::path::Path, name: &str) -> Result<Vec<u8>> {
        self.transfer(Some((dir, name)))
    }
    fn transfer(self, sample: Option<(&std::path::Path, &str)>) -> Result<Vec<u8>> {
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
                "%{http_code}",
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
            .take((MAX + 4) as u64)
            .read_to_end(&mut out);
        let status = child.wait()?;
        sent?;
        received?;
        ensure!(out.len() <= MAX + 3, "Ответ превышает 16 МиБ");
        ensure!(
            status.success(),
            "Не удалось завершить HTTPS-запрос. Перед повтором проверь списания у провайдера."
        );
        unpack(out)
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
