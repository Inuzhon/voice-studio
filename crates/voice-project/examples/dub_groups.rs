//! Offline inventory. Never mutates the catalogue, selected takes or publication.
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use voice_core::paths::Paths;
use voice_project::catalog::{Catalog, load_project};
#[path = "dub_groups/budget.rs"]
mod budget;
#[path = "dub_groups/compare.rs"]
mod compare;
#[path = "dub_groups/input.rs"]
mod input;
#[path = "dub_groups/pipeline.rs"]
mod pipeline;
#[path = "dub_groups/report.rs"]
mod report;
#[path = "dub_groups/wave.rs"]
mod wave;

type Id = u128;
type Digest = [u8; 32];
const CENTER: &str = "0xd22595cd38f2e2ed";
const HELI: &str = "0x8d69c701181f6777";
const PEOPLE: &str = "0xdba16ef85233fb29";
const PLAYER: &str = "0xa32246656272bb0e";
const OTHER: usize = 6;
const NAMES: [&str; 7] = [
    "catalog", "center", "heli", "patrol", "ped", "player", "other",
];
const CLOCK: [u32; 7] = [48000, 32000, 32000, 48000, 48000, 48000, 48000];

struct Recording {
    full: Digest,
    trim: Option<Digest>,
    samples: u32,
    signal: bool,
    group: usize,
    id: Id,
}

#[derive(Default)]
struct Cue {
    ru: String,
    en: String,
    role: String,
    label: String,
    chapter: u8,
}
#[derive(Default)]
struct Print {
    actor: String,
    confidence: f32,
    active: u32,
    vector: Vec<f32>,
}
#[derive(Default)]
struct Inventory {
    audio: Vec<Recording>,
    text: HashMap<Id, Cue>,
    prints: HashMap<Id, Print>,
    hidden: HashSet<Id>,
    installed: HashSet<Id>,
    heard: HashMap<Id, u64>,
    overlaps: HashMap<(String, String, u32), Id>,
    aliases: HashMap<Id, Id>,
    hashes: BTreeMap<String, String>,
}
fn id(s: &str) -> Result<Id> {
    ensure!(
        s.len() == 24 && s.bytes().all(|c| c.is_ascii_hexdigit()),
        "Некорректный ID"
    );
    Ok(u128::from_str_radix(s, 16)?)
}
fn key(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
fn json_file(path: &Path) -> Result<Value> {
    let f = File::open(path).with_context(|| path.display().to_string())?;
    ensure!(
        f.metadata()?.len() <= 128 * 1024 * 1024,
        "Слишком большой JSON"
    );
    Ok(serde_json::from_reader(BufReader::new(f))?)
}
fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn root_file(dir: &Path, f: &str) -> Result<PathBuf> {
    let p = dir.join(f).canonicalize()?;
    ensure!(p.starts_with(dir));
    Ok(p)
}

fn run(name: &str, edition: &str, trial: Option<&str>, dry: bool) -> Result<()> {
    ensure!(
        key(name) && key(edition),
        "Используйте буквы, цифры, дефис или подчёркивание"
    );
    let paths = Paths::load()?;
    let bench = paths.bench.canonicalize()?;
    let dir = root_file(&bench, name)?;
    let study = root_file(&bench, "voice-studio")?;
    ensure!(dir != study && dir != bench && dir.is_dir());
    let dest = dir.join(edition);
    ensure!(
        dry || !dest.try_exists()?,
        "Отчёт уже есть. Укажите новое имя"
    );
    let published = match trial {
        None => root_file(&study, "live/current.json")?,
        Some(run) => {
            ensure!(run.len() == 16 && run.bytes().all(|b| b.is_ascii_hexdigit()));
            root_file(&bench, &format!("voice-retake-trials/{run}/routes.json"))?
        }
    };
    let mut inv = Inventory::default();
    input::load(&mut inv, &dir, &study, &paths.index, &published)?;
    let meter = budget::calibrate(&study, &inv)?;
    let mut result = compare::match_lines(&inv)?;
    wave::assess(&dir, &inv, &mut result)?;
    let mut data = report::summarize(&inv, &meter, &result, trial)?;
    report::evidence(&mut data, &dir, &meter)?;
    println!("{}", serde_json::to_string_pretty(&data["groups"])?);
    if dry {
        return Ok(());
    }
    ensure!(
        fs2::available_space(&dir)? > 500_000_000,
        "Не хватает места для отчёта"
    );
    let tmp = tempfile::Builder::new()
        .prefix(".dedup-")
        .tempdir_in(&dir)?;
    report::publish(tmp.path(), &inv, &result, &data)?;
    fs::rename(tmp.path(), &dest).context("Не удалось опубликовать новый отчёт")?;
    println!("{}", dest.join("index.html").display());
    Ok(())
}
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1).collect::<Vec<_>>();
    let dry = args.last().is_some_and(|s| s == "--dry-run");
    if dry {
        args.pop();
    }
    match args.as_slice() {
        [cmd, rest @ ..] if cmd == "--scan" => pipeline::scan(rest, dry),
        [name, flag] if flag == "--prepare" => compare::prepare(name, dry),
        [name, edition] => run(name, edition, None, dry),
        [name, edition, flag, trial] if flag == "--trial" => run(name, edition, Some(trial), dry),
        _ => bail!("dub_groups <каталог в корне замеров> <имя отчёта> [--trial номер] [--dry-run]"),
    }
}
