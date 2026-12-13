use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::sync::{OnceLock, RwLock};
use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};
use voice_analysis::{delivery::Delivery, similarity::Score};
use voice_core::{
    archive::{Clip, Tools},
    audio::Metrics,
};
use voice_speech::asr::Transcript;

pub struct Config {
    pub root: PathBuf,
    pub tools: Tools,
    pub index: PathBuf,
}
impl Config {
    pub fn load() -> Result<Self> {
        let voice_core::paths::Paths {
            inspector,
            bench,
            game,
            index,
            cli,
        } = voice_core::paths::Paths::load()?;
        ensure!(
            bench.is_dir() && game.join("game_scarlett_master.exe").is_file(),
            "Проверь пути к игре и каталогу замеров"
        );
        let root = bench.join("voice-studio");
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
            tools: Tools {
                cli,
                game,
                inspector,
            },
            index,
        })
    }
}
#[derive(Serialize, Debug)]
pub struct Line {
    #[serde(skip)]
    pub original_text: OnceLock<String>,
    #[serde(skip)]
    pub ambient: Option<String>,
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
    // Stable addresses let the editor keep borrowing a line while the journal
    // adds other rows. Allocate a page only when the game actually encounters it.
    discovered: Vec<OnceLock<Box<[OnceLock<Line>]>>>,
    discovered_ids: RwLock<HashMap<String, usize>>,
    pub story: crate::story::Index,
    pub rows: Vec<Line>,
    pub lookup: HashMap<String, usize>,
    pub banks: BTreeSet<String>,
    pub unique: usize,
    pub default: String,
}
impl Catalog {
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_with_ambient(path, None)
    }
    pub fn load_with_ambient(path: &Path, extra: Option<&Path>) -> Result<Self> {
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
        let mut supplement = None;
        if let Some(extra) = extra
            && extra.try_exists()?
        {
            let mut rows = BufReader::new(File::open(extra)?).lines();
            ensure!(
                rows.next().context("Нет заголовка фоновых реплик")??
                    == head.trim_start_matches('\u{feff}'),
                "Формат фоновых реплик"
            );
            supplement = Some(rows);
        }
        for (i, s) in reader.chain(supplement.into_iter().flatten()).enumerate() {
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
                original_text: OnceLock::new(),
                ambient: None,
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
            discovered: (0..8192).map(|_| OnceLock::new()).collect(),
            discovered_ids: RwLock::default(),
            rows,
            lookup,
            banks,
            unique,
            default,
        })
    }
    pub fn remember(&self, row: Line) -> Result<()> {
        let mut ids = self.discovered_ids.write().unwrap();
        if self.lookup.contains_key(&row.id) || ids.contains_key(&row.id) {
            return Ok(());
        }
        let n = ids.len();
        let page = self
            .discovered
            .get(n / 256)
            .context("Достигнут предел фонового каталога")?
            .get_or_init(|| (0..256).map(|_| OnceLock::new()).collect());
        let id = row.id.clone();
        ensure!(page[n % 256].set(row).is_ok());
        ids.insert(id, self.rows.len() + n);
        Ok(())
    }
    pub fn total_rows(&self) -> usize {
        self.rows.len() + self.discovered_ids.read().unwrap().len()
    }
    pub fn position(&self, id: &str) -> Option<usize> {
        self.lookup
            .get(id)
            .copied()
            .or_else(|| self.discovered_ids.read().unwrap().get(id).copied())
    }
    pub fn at(&self, index: usize) -> &Line {
        if index < self.rows.len() {
            return &self.rows[index];
        }
        let n = index - self.rows.len();
        self.discovered[n / 256].get().unwrap()[n % 256]
            .get()
            .unwrap()
    }
    pub fn get(&self, id: &str) -> Result<&Line> {
        Ok(self.at(self.position(id).context("Реплика не найдена")?))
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
        static TAGS: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new(r"~[^~]*~").unwrap());
        let text = TAGS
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
/// Provenance of a take copied from a third-party archive. The marker lets a
/// later pass find and regenerate imported lines without touching our own takes.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Imported {
    pub pack: String,
    pub archive: String,
    pub selector: String,
    pub stream: String,
    pub at: u64,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Take {
    /// A take copied from another voice pack rather than recorded here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported: Option<Imported>,
    #[serde(default)]
    pub montage: Option<crate::editor::Montage>,
    #[serde(default)]
    pub profile: Option<crate::profiles::Match>,
    #[serde(default)]
    pub delivery: Option<Delivery>,
    #[serde(default)]
    pub series: Option<String>,
    pub id: String,
    pub source: String,
    pub draft: Draft,
    pub metrics: Metrics,
    pub created: u64,
    pub raw_ms: u64,
    pub ratio: f64,
    pub gain: f64,
    pub offset: u32,
    #[serde(default)]
    pub transcript: Option<Transcript>,
    #[serde(default)]
    pub similarity: Option<Score>,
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
    /// Kept out of the catalog until it is shown again; takes, scores and the package stay untouched.
    #[serde(default)]
    pub hidden: bool,
    /// Only explicitly chosen originals may augment a character's voice.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub voice_reference: bool,
}
impl Entry {
    /// Only an actively selected import can be replaced automatically.
    /// Unselected takes, a user's own recording and trash are not an invitation.
    pub fn replaceable_import(&self) -> Option<&str> {
        let selected = self.selected.as_deref()?;
        (!self.hidden
            && self.takes.iter().all(|t| t.imported.is_some())
            && self.takes.iter().any(|t| t.id == selected))
        .then_some(selected)
    }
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
    save_shard(root, project, key)
}
/// Save every entry whose ID starts with a two-character shard key once.
/// Bulk jobs use this to avoid rewriting the same file for every imported take.
pub fn save_shard(root: &Path, project: &Project, key: &str) -> Result<()> {
    ensure!(
        key.len() == 2 && key.bytes().all(|c| c.is_ascii_hexdigit()),
        "Неверный ключ раздела"
    );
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
fn imported_takes_keep_their_pack_marker() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut data = Project::new();
    data.entry("00a".into()).or_default().takes.push(Take {
        imported: Some(Imported {
            pack: "RUS VOICE".into(),
            archive: "pack/story000/story000.rpf".into(),
            selector: "0x5d5338bdcbe55ff0/0x2d0467eaf940dffc".into(),
            stream: "1BBD5B90".into(),
            at: 1,
        }),
        montage: None,
        profile: None,
        delivery: None,
        series: None,
        id: "a".repeat(32),
        source: "Импорт · RUS VOICE".into(),
        draft: Draft::default(),
        metrics: Metrics {
            samples: 1,
            peak: 0.,
            rms: 0.,
            lead_ms: 0,
            tail_ms: 0,
        },
        created: 1,
        raw_ms: 1,
        ratio: 1.,
        gain: 0.,
        offset: 0,
        transcript: None,
        similarity: None,
        reference: String::new(),
    });
    save(root, &data, "00a")?;
    let loaded = load_project(root)?;
    let marker = loaded["00a"].takes[0]
        .imported
        .as_ref()
        .context("Нет отметки импорта")?;
    assert_eq!(marker.pack, "RUS VOICE");
    assert_eq!(marker.stream, "1BBD5B90");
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
#[test]
fn hidden_lines_survive_a_save_and_old_entries_stay_visible() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    // An entry written before the flag existed reads as visible.
    fs::write(
        root.join("project.json"),
        br#"{"00a":{"draft":{"text":"old","style":"","zonos_style":"","actor":"","notes":"","star":false},"takes":[],"selected":null}}"#,
    )?;
    let mut data = load_project(root)?;
    assert!(!data["00a"].hidden);
    data.entry("00a".into()).or_default().hidden = true;
    save(root, &data, "00a")?;
    assert!(load_project(root)?["00a"].hidden);
    Ok(())
}
