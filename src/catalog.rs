use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};
use voice_studio::archive::{Clip, Tools};

pub struct Config {
    pub root: PathBuf,
    pub tools: Tools,
    pub index: PathBuf,
}
impl Config {
    pub fn load() -> Result<Self> {
        let here = std::env::current_dir()?;
        let base = here
            .ancestors()
            .chain(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors())
            .find(|p| p.join("victory-src/.env").is_file())
            .context("Запусти из каталога рядом с victory-src/.env")?;
        let engine = base.join("victory-src");
        let env = fs::read_to_string(engine.join(".env"))?;
        let setting = |key: &str| -> Result<PathBuf> {
            let v = std::env::var(key)
                .ok()
                .or_else(|| {
                    env.lines()
                        .filter_map(|s| s.split_once('='))
                        .find(|(k, _)| k.trim() == key)
                        .map(|(_, v)| v.trim().trim_matches('"').to_owned())
                })
                .with_context(|| format!("Укажи {key} в victory-src/.env"))?;
            let p = PathBuf::from(v);
            Ok(if p.is_absolute() { p } else { engine.join(p) })
        };
        let bench = setting("VICTORY_BENCH_CACHE_ROOT")?;
        let game = setting("VICTORY_GAME_DIR")?;
        ensure!(
            bench.is_dir() && game.join("game_scarlett_master.exe").is_file(),
            "Проверь пути к игре и каталогу замеров"
        );
        let root = bench.join("voice-studio");
        let index = std::env::var_os("VOICE_INDEX")
            .map(PathBuf::from)
            .unwrap_or_else(|| bench.join("voice-studio/voices.tsv"));
        let cli=std::env::var_os("OPENRAGE_CLI").map(PathBuf::from).unwrap_or_else(||base.join("tools/openrage-cli.exe"));
        let victory = engine.join("target/release/victory.exe");
        ensure!(cli.is_file(), "Укажи OPENRAGE_CLI");
        ensure!(
            fs2::available_space(&bench)? > 100_000_000,
            "Недостаточно места"
        );
        fs::create_dir_all(&root)?;
        ensure!(
            root.canonicalize()?.starts_with(bench.canonicalize()?),
            "Каталог студии вне корня замеров"
        );
        Ok(Self {
            root,
            tools: Tools { cli, game, victory },
            index,
        })
    }
}
#[derive(Serialize, Debug)]
pub struct Line {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub story: Option<crate::story::Place>,
    pub id: String,
    pub wave: String,
    pub stream: String,
    pub label: String,
    pub hint: String,
    pub ru: String,
    pub en: String,
    pub archive: String,
    pub bank: String,
    pub container: String,
    pub selector: String,
    pub samples: u32,
    pub status: String,
    #[serde(skip)]
    pub search: String,
}
impl Line {
    pub fn clip(&self) -> Result<Clip> {
        ensure!(
            self.status == "single" && self.samples > 0,
            "Требуется однозначное совпадение моно Opus"
        );
        Ok(Clip {
            archive: self.archive.clone(),
            selector: self.selector.clone(),
            stream: self.stream.clone(),
            samples: self.samples,
        })
    }
}
pub struct Catalog {
    pub story: crate::story::Index,
    pub rows: Vec<Line>,
    pub lookup: HashMap<String, usize>,
    pub banks: BTreeSet<String>,
    pub unique: usize,
    pub default: String,
}
impl Catalog {
    pub fn load(path: &Path) -> Result<Self> {
        let mut reader = BufReader::new(
            File::open(path).with_context(|| format!("Нет индекса {}", path.display()))?,
        )
        .lines();
        let head = reader.next().context("Пустой индекс")??;
        ensure!(
            head.trim_start_matches('\u{feff}')
                == "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k",
            "Нужен voices.tsv из VoiceIndex"
        );
        let mut rows = Vec::new();
        let mut lookup = HashMap::new();
        let mut banks = BTreeSet::new();
        let mut unique = 0;
        let mut default = None;
        for (i, s) in reader.enumerate() {
            let s = s?;
            let f: Vec<_> = s.split('\t').collect();
            ensure!(f.len() == 14, "Ошибка TSV, строка {}", i + 2);
            let mut status = f[0];
            let samples = f[13].parse().unwrap_or(0u32);
            if status == "single" {
                if f[12] == "Opus-mono" && samples > 0 {
                    unique += 1;
                } else {
                    status = "unsupported";
                }
            }
            if !f[8].is_empty() {
                banks.insert(f[8].to_owned());
            }
            let id = blake3::hash(
                format!(
                    "{}\n{}\n{}\n{}\n{}\n{}\n{}",
                    f[1], f[2], f[3], f[7], f[10], f[13], status
                )
                .as_bytes(),
            )
            .to_hex()[..24]
                .to_string();
            if lookup.insert(id.clone(), rows.len()).is_some() {
                bail!("Дублируется идентификатор строки {}", i + 2)
            }
            if f[1] == "AIR_TAILAU_AAIZ_01" && status == "single" {
                default = Some(id.clone())
            }
            rows.push(Line {
                story: None,
                id,
                status: status.into(),
                wave: f[1].into(),
                stream: f[2].into(),
                label: f[3].into(),
                hint: f[4].into(),
                ru: f[5].into(),
                en: f[6].into(),
                archive: f[7].into(),
                bank: f[8].into(),
                container: f[9].into(),
                selector: f[10].into(),
                samples,
                search: s.to_lowercase().replace('ё', "е"),
            });
        }
        let default = default.unwrap_or(rows.first().context("Пустой каталог")?.id.clone());
        Ok(Self {
            story: crate::story::Index::build(&mut rows)?,
            rows,
            lookup,
            banks,
            unique,
            default,
        })
    }
    pub fn get(&self, id: &str) -> Result<&Line> {
        Ok(&self.rows[*self.lookup.get(id).context("Реплика не найдена")?])
    }
}
#[derive(Clone, Serialize, Deserialize, Default, Debug)]
#[serde(default)]
pub struct Draft {
    pub text: String,
    pub style: String,
    pub zonos_style: String,
    pub actor: String,
    pub notes: String,
    pub star: bool,
}
impl Draft {
    pub fn new(line: &Line) -> Self {
        let text = regex::Regex::new(r"~[^~]*~")
            .unwrap()
            .replace_all(&line.ru, " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        Self {
            text,
            ..Default::default()
        }
    }
    pub fn check(&self) -> Result<()> {
        ensure!(
            self.text.len() <= 8000
                && self.style.len() <= 1500
                && self.zonos_style.len() <= 1500
                && self.actor.len() <= 200
                && self.notes.len() <= 8000,
            "Слишком длинное поле"
        );
        Ok(())
    }
}
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Take {
    #[serde(default)]
    pub montage: Option<crate::editor::Montage>,
    #[serde(default)]
    pub profile: Option<crate::profiles::Match>,
    #[serde(default)]
    pub delivery: Option<crate::delivery::Delivery>,
    #[serde(default)]
    pub series: Option<String>,
    pub id: String,
    pub source: String,
    pub draft: Draft,
    pub metrics: crate::audio::Metrics,
    pub created: u64,
    pub raw_ms: u64,
    pub ratio: f64,
    pub gain: f64,
    pub offset: u32,
    #[serde(default)]
    pub transcript: Option<crate::asr::Transcript>,
    #[serde(default)]
    pub similarity: Option<crate::similarity::Score>,
    #[serde(default)]
    pub reference: String,
}
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Entry {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trash: Vec<Take>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<crate::team::Event>,
    pub draft: Draft,
    pub takes: Vec<Take>,
    pub selected: Option<String>,
}
pub type Project = std::collections::BTreeMap<String, Entry>;
pub fn load_project(root: &Path) -> Result<Project> {
    let legacy = root.join("project.json");
    let mut p = if legacy.try_exists()? {
        read_entries(&legacy)?
    } else {
        Project::new()
    };
    let dir = root.join("project");
    if dir.try_exists()? {
        for i in 0..=255 {
            let key = format!("{i:02x}");
            let path = dir.join(format!("{key}.json"));
            if !path.try_exists()? {
                continue;
            }
            let entries = read_entries(&path)?;
            ensure!(
                entries.keys().all(|id| id.starts_with(&key)),
                "Нарушена структура {}",
                path.display()
            );
            p.extend(entries);
        }
    }
    Ok(p)
}
fn read_entries(path: &Path) -> Result<Project> {
    serde_json::from_slice(&fs::read(path)?)
        .with_context(|| format!("Не удалось прочитать {}", path.display()))
}
/// A bounded range of IDs per save, so editing one line doesn't serialize an entire feature film.
pub fn save(root: &Path, project: &Project, line: &str) -> Result<()> {
    let key = line
        .get(..2)
        .filter(|s| s.bytes().all(|c| c.is_ascii_hexdigit()))
        .context("Неверный ID")?;
    let dir = root.join("project");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{key}.json"));
    let rows = project
        .range(key.to_owned()..)
        .take_while(|(k, _)| k.starts_with(key))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    let mut buf = Vec::new();
    serde_json::to_writer(&mut buf, &rows)?;
    tmp.write_all(&buf)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}
#[test]
fn project_roundtrip() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut data = Project::new();
    data.entry("00a".into()).or_default().draft.text = "было".into();
    fs::write(root.join("project.json"), serde_json::to_vec(&data)?)?;
    data.entry("00a".into()).or_default().draft.text = "стало".into();
    data.entry("00b".into()).or_default().draft.text = "рядом".into();
    data.entry("ff0".into()).or_default().draft.text = "отдельно".into();
    save(root, &data, "00a")?;
    assert_eq!(load_project(root)?.len(), 2);
    save(root, &data, "ff0")?;
    assert_eq!(
        serde_json::to_value(load_project(root)?)?,
        serde_json::to_value(data)?
    );
    Ok(())
}
