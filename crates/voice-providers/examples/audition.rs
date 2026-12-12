//! Compare ElevenLabs deliveries outside the project. See docs/actors.md.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::json;
use std::{collections::HashSet, env, fs, io::Write, path::Path};
use voice_providers::{ELEVEN, Settings, prepare};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Trial {
    name: String,
    model: String,
    text: String,
    #[serde(default)]
    tag: String,
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() == 2 && args[1] == "--status" {
        let voice: serde_json::Value = serde_json::from_slice(&fs::read(&args[0])?)?;
        voice_providers::eleven::check_receipt(&voice)?;
        println!("Проверка квитанции пройдена");
        return Ok(());
    }
    ensure!(
        args.len() == 4 && (args[3] == "--dry-run" || args[3] == "--render"),
        "audition <voice.json> --status | <voice.json> <plan.json> <folder> --dry-run|--render"
    );
    let voice: serde_json::Value = serde_json::from_slice(&fs::read(&args[0])?)?;
    voice_providers::eleven::check_receipt(&voice)?;
    let id = voice["id"].as_str().context("Нет ID голоса")?;
    let plan: Vec<Trial> = serde_json::from_slice(&fs::read(&args[1])?)?;
    ensure!((1..=32).contains(&plan.len()));
    let folder = Path::new(&args[2]);
    ensure!(folder.is_dir());
    let mut names = HashSet::new();
    let mut jobs = vec![];
    let mut chars = 0;
    for t in plan {
        ensure!(
            (1..=48).contains(&t.name.len())
                && t.name
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && names.insert(t.name.clone())
        );
        let base = folder.join(&t.name);
        let order = prepare(
            ELEVEN,
            Settings {
                voice: id.into(),
                model: t.model.clone(),
                format: "mp3".into(),
                tuning: None,
            },
            &t.text,
            &t.tag,
        )?;
        let key = json!({"voice":id,"model":t.model,"text":t.text,"tag":t.tag});
        if base.with_extension("json").try_exists()? {
            let old: serde_json::Value =
                serde_json::from_slice(&fs::read(base.with_extension("json"))?)?;
            ensure!(
                old["plan"] == key && base.with_extension("mp3").is_file(),
                "План изменён"
            );
            continue;
        }
        ensure!(
            !base.with_extension("pending").try_exists()?
                && !base.with_extension("mp3").try_exists()?,
            "Проверь предыдущую попытку {}",
            t.name
        );
        chars += voice_providers::prompt(&t.text, &t.tag).chars().count();
        jobs.push((t, base, order, key));
    }
    println!("{} запросов, {chars} символов", jobs.len());
    if args[3] == "--dry-run" {
        return Ok(());
    }
    for (t, base, order, key) in jobs {
        let pending = base.with_extension("pending");
        fs::File::create_new(&pending)?.write_all(&serde_json::to_vec(&key)?)?;
        let result = order.render(&t.text, true)?;
        fs::File::create_new(base.with_extension("mp3"))?.write_all(&result.bytes)?;
        serde_json::to_writer(
            fs::File::create_new(base.with_extension("json"))?,
            &json!({"plan":key,"cost":result.cost}),
        )?;
        fs::remove_file(pending)?;
        println!("{} {:?}", t.name, result.cost);
    }
    Ok(())
}
