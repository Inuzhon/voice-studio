//! Native ZONOS3-Mini CLI. Each render stays local, staged alongside the
//! destination and published only after the model reports a complete utterance.
use anyhow::{Context, Result, bail, ensure};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const CLI: &str = "build/Release/zonos3-cli.exe";
const WEIGHTS: &str = "model/gguf";
const ASSETS: [(&str, u64); 4] = [
    ("backbone-ptq.gguf", 663_150_624),
    ("zac-keep2.gguf", 452_325_440),
    ("spk-encoder.gguf", 45_385_728),
    ("steer.gguf", 204_960),
];

fn check(root: &Path) -> Result<()> {
    ensure!(root.join(CLI).is_file(), "Нет сборки {CLI}");
    for (name, expected) in ASSETS {
        let file = root.join(WEIGHTS).join(name);
        ensure!(
            file.is_file() && file.metadata()?.len() == expected,
            "Нет полной версии {name}"
        );
    }
    Ok(())
}

pub fn status(root: &Path) -> String {
    match check(root) {
        Ok(_) => "OK · CPU · GGUF · 44,1 кГц".into(),
        Err(e) => e.to_string(),
    }
}

#[derive(Default)]
struct Delivery {
    seed: Option<i32>,
    controls: Vec<String>,
}

fn delivery(style: &str) -> Result<Delivery> {
    let mut result = Delivery::default();
    for part in style.split([',', ';', '\n']) {
        let part = part.trim().to_lowercase();
        let control = match part.as_str() {
            "" | "нейтрально" | "обычно" | "нейтральный" | "neutral" | "default" =>
            {
                continue;
            }
            "шепот" | "шёпот" | "шёпотом" | "шепотом" | "whisper" => {
                "delivery.whisper=2"
            }
            "радость" | "радостно" | "happy" | "joy" => "emotions.happy=2",
            "гнев" | "злость" | "зло" | "angry" | "anger" => "emotions.angry=2",
            "грусть" | "грустно" | "sad" => "emotions.sad=2",
            "страх" | "fear" | "fearful" => "emotions.fearful=2",
            "удивление" | "surprised" => "emotions.surprised=2",
            "спокойно" | "спокойный" | "calm" | "serene" => "emotions.serene=2",
            "облегчение" | "relieved" => "emotions.relieved=2",
            "крик" | "громко" | "loud" | "shout" => "delivery.loud=2",
            "разговорный" | "разговорно" | "conversational" => {
                "delivery.conversational=2"
            }
            _ => {
                let Some((id, dose)) = part.split_once('=') else {
                    bail!(
                        "ZONOS3-Mini ждёт название эмоции или параметр вида emotions.happy=2."
                    );
                };
                if id == "seed" {
                    let seed = dose
                        .parse::<i32>()
                        .context("Параметр seed должен быть целым числом")?;
                    ensure!(
                        seed >= 0 && result.seed.replace(seed).is_none(),
                        "Укажи один seed от 0 до 2147483647"
                    );
                    continue;
                }
                ensure!(
                    id.contains('.')
                        && id
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.')),
                    "Неверное имя параметра ZONOS3-Mini"
                );
                let value = dose.parse::<f32>().context("Неверная интенсивность")?;
                ensure!(
                    (-6.0..=6.0).contains(&value),
                    "Интенсивность должна быть от -6 до 6"
                );
                &part
            }
        };
        result.controls.push(control.to_owned());
    }
    ensure!(
        result.controls.len() <= 16,
        "Слишком много параметров исполнения"
    );
    Ok(result)
}

pub fn synth(
    root: &Path,
    text: &str,
    style: &str,
    reference: Option<&Path>,
    output: &Path,
) -> Result<()> {
    let text = text.trim();
    ensure!(
        !text.is_empty() && text != "--request",
        "Введите текст реплики"
    );
    ensure!(!output.try_exists()?, "Файл дубля уже существует");
    let options = delivery(style)?;
    check(root)?;
    let target = std::path::absolute(output)?;
    let parent = target.parent().context("Укажите файл для записи")?;
    std::fs::create_dir_all(parent)?;
    let staging = tempfile::tempdir_in(parent)?;
    let wav = staging.path().join("render.wav");
    let mut cmd = Command::new(root.join(CLI));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.arg(root.join(WEIGHTS).join(ASSETS[0].0))
        .args(["--cpu", "--tts", text])
        .arg(&wav)
        .arg("--seed")
        .arg(options.seed.unwrap_or(1).to_string());
    if let Some(path) = reference {
        ensure!(path.is_file(), "Нет файла образца голоса");
        cmd.arg("--clone").arg(std::path::absolute(path)?);
    }
    for parameter in options.controls {
        cmd.arg("--control").arg(parameter);
    }
    let stdout = staging.path().join("render.log");
    let stderr = staging.path().join("render.err");
    let mut process = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::fs::File::create(&stdout)?)
        .stderr(std::fs::File::create(&stderr)?)
        .spawn()
        .context("Не удалось запустить zonos3-cli")?;
    let started = Instant::now();
    let status = loop {
        if let Some(done) = process.try_wait()? {
            break done;
        }
        if started.elapsed() > Duration::from_secs(600) {
            let _ = process.kill();
            let _ = process.wait();
            bail!("ZONOS3-Mini превысил лимит в 10 минут");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if !status.success() {
        let errors = std::fs::read(stderr)?;
        let msg = String::from_utf8_lossy(&errors);
        let tail = msg
            .lines()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" ");
        bail!("ZONOS3-Mini ({status}) {tail}");
    }
    let bytes = std::fs::read(stdout)?;
    let log = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
    ensure!(
        log.contains(&format!("tts: \"{text}\" -> prompt").replace("\r\n", "\n")),
        "CLI исказил текст. Проверь манифест UTF-8"
    );
    if reference.is_some() {
        ensure!(
            log.rsplit_once(" -> prompt")
                .is_some_and(|(_, details)| details.contains("speaker_rows=1,")),
            "ZONOS3-Mini не подтвердил использование образца голоса"
        );
    }
    let eos = log.lines().rev().find_map(|s| {
        s.strip_prefix("tts: ")?
            .split_once(" frames, eos_frame=")?
            .1
            .parse::<i32>()
            .ok()
    });
    ensure!(
        eos.is_some_and(|n| n >= 0),
        "Реплика достигла лимита генерации. Раздели текст на части"
    );
    let reader =
        hound::WavReader::open(&wav).context("Не удалось прочитать результат ZONOS3-Mini")?;
    let fmt = reader.spec();
    ensure!(
        fmt.channels == 1
            && fmt.sample_rate == 44_100
            && fmt.bits_per_sample == 16
            && reader.duration() > 0,
        "Неожиданный формат звука ZONOS3-Mini"
    );
    drop(reader);
    std::fs::hard_link(&wav, &target).context("Не удалось сохранить новый дубль ZONOS3-Mini")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_are_explicit() {
        let d = delivery("Шёпот, грусть, delivery.tempo=1.5, seed=3").unwrap();
        assert_eq!(d.seed, Some(3));
        assert_eq!(
            d.controls,
            ["delivery.whisper=2", "emotions.sad=2", "delivery.tempo=1.5"]
        );
        assert!(delivery("нейтрально").unwrap().controls.is_empty());
        for bad in [
            "anger=abc",
            "--request",
            "emotions.angry=NaN",
            "seed=1,seed=2",
        ] {
            assert!(delivery(bad).is_err());
        }
    }

    #[test]
    #[ignore = "set ZONOS_SMOKE_ROOT to a prepared model directory"]
    fn native_russian() -> Result<()> {
        let root = std::env::var_os("ZONOS_SMOKE_ROOT").context("ZONOS_SMOKE_ROOT")?;
        let root = Path::new(&root);
        assert!(status(root).starts_with("OK"));
        let temp = tempfile::tempdir_in(root)?;
        let out = temp.path().join("дубль.wav");
        synth(root, "Хорошо. Да, я поняла.", "спокойно", None, &out)?;
        ensure!(out.metadata()?.len() > 44);
        let next = temp.path().join("второй дубль.wav");
        synth(
            root,
            "Сегодня хорошая погода, пойдём гулять.",
            "seed=7",
            Some(&out),
            &next,
        )?;
        ensure!(next.metadata()?.len() > 44);
        Ok(())
    }
}
