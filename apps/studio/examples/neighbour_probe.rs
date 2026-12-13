//! Resolve the missing neighbours in a pause snapshot and fingerprint originals
//! with the same local speaker encoder as the studio. Does not publish takes.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use voice_analysis::similarity;
use voice_core::{archive, audio};
use voice_project::catalog::{Catalog, Config, Draft, Line};

fn original(config: &Config, row: &Line, clip: &archive::Clip) -> Result<PathBuf> {
    let dir = config.root.join("clips").join(&row.id);
    fs::create_dir_all(&dir)?;
    ensure!(dir.canonicalize()? == config.root.canonicalize()?.join("clips").join(&row.id));
    let target = dir.join("original.wav");
    if target.try_exists()? {
        ensure!(target.canonicalize()? == dir.canonicalize()?.join("original.wav"));
        ensure!(audio::read(&target)?.len() == row.samples as usize);
        return Ok(target);
    }
    let temp = tempfile::tempdir_in(&dir)?;
    let wav = archive::extract(&config.tools, clip, &temp.path().join("source"))?;
    let data = voice_live::wav(&wav, row.samples)?;
    voice_live::atomic(&target, &data, false)?;
    Ok(target)
}

fn index_valid(root: &Path, row: &Line) -> Result<()> {
    let path = root.join("opuscatalog").join(format!("{}.json", row.id));
    check_route(&path, row)
}

fn check_route(path: &Path, row: &Line) -> Result<()> {
    let route: voice_live::Route = serde_json::from_slice(&voice_live::bounded(path, 2 << 20)?)?;
    route.check()?;
    ensure!(route.id == row.id && route.samples == row.samples && route.take.is_none());
    Ok(())
}

fn resolved_route(c: &Config, row: &Line, clip: &archive::Clip, key: &str) -> Result<()> {
    use std::process::Command;
    clip.validate()?;
    let out = c.root.join("acting").join(key).join("routes");
    fs::create_dir_all(&out)?;
    ensure!(
        out.canonicalize()?
            == c.root
                .canonicalize()?
                .join("acting")
                .join(key)
                .join("routes")
    );
    let path = out.join(format!("{}.json", row.id));
    let temp = tempfile::tempdir_in(&out)?;
    let mut bank = temp.path().join("bank");
    let (a, b) = clip.selector.split_once('/').unwrap();
    let mut cmd = Command::new(&c.tools.cli);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd
        .args(["rpf9", "extract"])
        .arg(c.tools.game.join(&clip.archive))
        .arg(&bank)
        .args([a, "--entry", b, "--exe"])
        .arg(c.tools.game.join("game_scarlett_master.exe"))
        .output()?;
    ensure!(output.status.success(), "bank extraction failed");
    for _ in 0..16 {
        let mut files = fs::read_dir(&bank)?;
        let f = files.next().context("missing bank")??;
        ensure!(files.next().is_none(), "selector is not unique");
        bank = f.path();
        if f.file_type()?.is_file() {
            break;
        }
        ensure!(f.file_type()?.is_dir());
    }
    let bytes = voice_live::bounded(&bank, 256 << 20)?;
    let packets =
        opus_index::awc::parse(&bytes, u32::from_str_radix(&clip.stream, 16)?, row.samples)?;
    let record = opus_index::awc::Record::from_packets(&row.id, row.samples, &packets);
    let json = serde_json::to_vec(&record)?;
    if path.try_exists()? {
        ensure!(voice_live::bounded(&path, 2 << 20)? == json);
    } else {
        voice_live::atomic(&path, &json, false)?;
    }
    check_route(&path, row)
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    ensure!(
        args.len() == 2 && matches!(args[1].as_str(), "--dry-run" | "--prepare")
            || args.len() == 3
                && args[1] == "--resolve-story"
                && (1..=48).contains(&args[2].len())
                && args[2]
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-'),
        "neighbour_probe <pause report> --dry-run|--prepare|--resolve-story <session>"
    );
    let report: Value =
        serde_json::from_slice(&voice_live::bounded(Path::new(&args[0]), 64 << 20)?)?;
    ensure!(report["version"] == 1);
    let config = Config::load()?;
    voice_live::configure_engine(&config.tools.inspector)?;
    let cat = Catalog::load(&config.index)?;
    let mut ids = BTreeMap::new();
    let mut anchors = BTreeMap::new();
    for row in report["rows"].as_array().context("missing rows")? {
        for item in row["neighbours"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|n| n["dubbed"] == false)
        {
            let id = item["id"].as_str().context("missing id")?;
            ensure!(voice_live::hex(id, 24));
            let line = cat.get(id)?;
            ensure!(item["label"] == line.label);
            ids.insert(id, line);
            let anchor = cat.get(row["id"].as_str().context("no anchor")?)?;
            if line.status == "ambiguous"
                && line.archive == "pack/story000/story000.rpf"
                && line.archive == anchor.archive
                && line.selector == anchor.selector
                && anchor.status == "single"
                && anchor.label.rsplit_once('_').map(|x| x.0)
                    == line.label.rsplit_once('_').map(|x| x.0)
            {
                anchors.insert(id, anchor);
            }
        }
    }
    ensure!(ids.len() <= 500, "too many neighbours");
    let (book, _) = voice_live::Table::load(&config.root.join("live"))?;
    let project = voice_project::catalog::load_project(&config.root)?;
    for (id, row) in ids {
        let published = book.entries.iter().any(|r| r.id == id && r.take.is_some());
        let entry = project.get(id);
        let mut v = json!({"id":id,"label":row.label,"text":Draft::new(row).text,"en":row.en,"wave":row.wave,"stream":row.stream,"hint":row.hint,"selector":row.selector,"status":row.status,"samples":row.samples,"published":published,"indexed":index_valid(&config.root,row).is_ok(),"hidden":entry.is_some_and(|e|e.hidden),"takes":entry.map(|e|e.takes.len()).unwrap_or_default(),"draft":entry.map(|e|&e.draft.text)});
        let mut clip = row.clip().ok();
        if let Some(anchor) = anchors.get(id) {
            v["anchor"] = json!(anchor.id);
            if args[1] == "--resolve-story" {
                let c = archive::Clip {
                    archive: row.archive.clone(),
                    selector: row.selector.clone(),
                    stream: row.stream.clone(),
                    samples: row.samples,
                };
                resolved_route(&config, row, &c, &args[2])?;
                v["resolved"] = json!(true);
                v["indexed"] = json!(true);
                clip = Some(c);
            }
        }
        if let Some(c) = clip
            && args[1] != "--dry-run"
        {
            let path = original(&config, row, &c)?;
            v["original"] = json!(true);
            match similarity::embedding(&config.root, &path) {
                Ok((vector, ms, hash)) => {
                    v["vector"] = json!(vector);
                    v["ms"] = json!(ms);
                    v["hash"] = json!(hash);
                }
                Err(e) => eprintln!("{id} {e}"),
            }
        }
        println!("{v}");
    }
    Ok(())
}
