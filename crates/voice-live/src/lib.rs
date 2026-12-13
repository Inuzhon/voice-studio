//! Owner-published, immutable WAVs and a single atomic routing table.
mod journal;
pub use journal::{Originals, discovery_batch, discovery_state, set_hidden, unresolved_misses};
pub mod library;
pub mod relay;
pub mod stream;
#[cfg(test)]
mod tests;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};
use voice_project::{
    catalog::{Catalog, Draft, Entry, Project},
    team::Author,
};

/// The application owns the project and its locks. The live bridge never
/// opens a second project copy or keeps its host alive between events.
pub trait Host: Send + Sync + 'static {
    fn root(&self) -> &Path;
    fn catalog(&self) -> &Catalog;
    fn project(&self) -> &Mutex<Project>;
    fn session(&self) -> &Mutex<relay::Session>;
    fn library(&self) -> &Mutex<library::Library>;
    fn heard(&self) -> &Mutex<Heard>;
    fn take_path(&self, line: &str, take: &str, raw: bool) -> Result<PathBuf>;
    fn update(&self, line: &str, change: impl FnOnce(&mut Entry) -> Result<()>) -> Result<()>;
}

fn arg<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key].as_str().with_context(|| format!("Нет поля {key}"))
}

pub const TABLE_BYTES: u64 = 64 * 1024 * 1024;
static PCM_MIB: std::sync::OnceLock<u64> = std::sync::OnceLock::new();

/// Bind the PCM limit once, before starting any services or reading a table.
/// Standalone consumers retain the original VIctory ceiling.
pub fn configure_engine(inspector: &Path) -> Result<()> {
    let limit = if inspector.ends_with("vodka.exe") {
        1024
    } else {
        512
    };
    ensure!(
        *PCM_MIB.get_or_init(|| limit) == limit,
        "Перезапусти студию для смены движка"
    );
    Ok(())
}
pub const MAX_SAMPLES: u32 = 48_000 * 180;
const MAX_ENTRIES: usize = 10_000;
static WRITER: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize)]
pub struct Packet {
    pub hash: String,
    pub frames: u32,
}

#[derive(Serialize, Deserialize)]
pub struct Route {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scene: bool,
    // VODKA calls seekable streams "scene". A spoken line still belongs
    // to the normal editor even when the decoder can resume mid-stream.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub standalone: bool,
    pub id: String,
    pub samples: u32,
    pub skip: u32,
    pub packets: Vec<Packet>,
    #[serde(default)]
    pub take: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Table {
    pub version: u8,
    pub entries: Vec<Route>,
}

#[derive(Serialize, Deserialize)]
struct Event {
    id: String,
    seq: u64,
    at_ms: u64,
    replaced: bool,
}

pub fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub fn bounded(path: &Path, max: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    fs::File::open(path)?.take(max + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= max, "Файл превышает лимит движка");
    Ok(data)
}

pub fn atomic(path: &Path, data: &[u8], replace: bool) -> Result<()> {
    let dir = path.parent().context("Нет каталога для записи")?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    if replace {
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(())
}

impl Route {
    pub fn story_resume(&mut self, enable: bool) {
        self.standalone = enable;
        self.scene = enable;
    }

    pub fn scene_track(&self) -> bool {
        self.scene && !self.standalone
    }
    pub fn check(&self) -> Result<()> {
        ensure!(
            hex(&self.id, 24) && self.take.as_ref().is_none_or(|t| hex(t, 64)),
            "Неверный идентификатор реплики или WAV"
        );
        ensure!(
            (1..=MAX_SAMPLES).contains(&self.samples) && self.skip <= 5760,
            "Недопустимая длина реплики"
        );
        ensure!(
            (1..=12000).contains(&self.packets.len()),
            "Неверное количество пакетов Opus"
        );
        ensure!(
            !self.standalone || (self.scene && self.take.is_some()),
            "Нет сюжетной подмены"
        );
        let mut frames = 0u32;
        for packet in &self.packets {
            ensure!(
                hex(&packet.hash, 64)
                    && (120..=5760).contains(&packet.frames)
                    && packet.frames.is_multiple_of(120),
                "Ошибка пакета Opus"
            );
            frames += packet.frames;
        }
        ensure!(
            self.samples + self.skip <= frames,
            "Пакеты Opus короче оригинала"
        );
        Ok(())
    }
}

impl Table {
    pub fn check(&self) -> Result<()> {
        ensure!(self.version == 1, "Неподдерживаемая версия таблицы подмены");
        ensure!(
            self.entries.len() <= MAX_ENTRIES,
            "Лимит движка — 10 000 реплик"
        );
        let mut ids = HashSet::new();
        let mut bytes = 0u64;
        for entry in &self.entries {
            entry.check()?;
            ensure!(ids.insert(&entry.id), "Повторяющийся идентификатор реплики");
            if entry.take.is_some() {
                bytes += u64::from(entry.samples) * 2;
            }
        }
        let limit = PCM_MIB.get().copied().unwrap_or(512);
        ensure!(
            bytes <= limit << 20,
            "Суммарный размер дублей превышает {limit} МиБ"
        );
        Ok(())
    }
    pub fn load(dir: &Path) -> Result<(Self, String)> {
        let path = dir.join("current.json");
        if !path.try_exists()? {
            return Ok((
                Self {
                    version: 1,
                    entries: Vec::new(),
                },
                String::new(),
            ));
        }
        let bytes = bounded(&path, TABLE_BYTES)?;
        let table: Self = serde_json::from_slice(&bytes).context("Повреждена таблица подмены")?;
        table.check()?;
        Ok((table, blake3::hash(&bytes).to_string()))
    }
}

pub fn index_path(st: &impl Host, id: &str) -> Result<PathBuf> {
    st.catalog().get(id)?.clip()?;
    ensure!(hex(id, 24), "Неверный идентификатор");
    Ok(st.root().join("opuscatalog").join(format!("{id}.json")))
}

pub fn index(st: &impl Host, id: &str) -> Result<Route> {
    let path = index_path(st, id)?;
    let route: Route = serde_json::from_slice(&bounded(&path, 2 * 1024 * 1024)?)?;
    route.check()?;
    ensure!(
        route.id == id && route.take.is_none() && route.samples == st.catalog().get(id)?.samples,
        "Индекс Opus не совпадает с репликой {id}"
    );
    Ok(route)
}

pub fn build_index(id: &str) -> Result<()> {
    ensure!(hex(id, 24));
    let cli = std::env::current_exe()?.with_file_name("opus-index.exe");
    ensure!(
        cli.is_file(),
        "Нет opus-index.exe рядом со студией. Обнови сборку через start.sh"
    );
    let mut cmd = Command::new(cli);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .args(["--id", id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success(),
                "Не удалось построить индекс Opus для {id}. Проверь доступность исходного архива"
            );
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(120) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Индексация заняла больше двух минут");
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}

pub fn wav(path: &Path, samples: u32) -> Result<Vec<u8>> {
    ensure!(
        (1..=MAX_SAMPLES).contains(&samples),
        "Недопустимая длина реплики"
    );
    let bytes = bounded(path, 2 * u64::from(MAX_SAMPLES) + 1024 * 1024)?;
    let mut reader = hound::WavReader::new(Cursor::new(&bytes))?;
    let spec = reader.spec();
    ensure!(
        spec.sample_format == hound::SampleFormat::Int
            && spec.channels == 1
            && spec.sample_rate == 48000
            && spec.bits_per_sample == 16
            && reader.duration() == samples,
        "Нужен готовый WAV PCM16, моно 48 кГц, точно по длине оригинала"
    );
    let mut output = Vec::with_capacity(44 + 2 * samples as usize);
    let mut writer = hound::WavWriter::new(Cursor::new(&mut output), spec)?;
    for sample in reader.samples::<i16>() {
        writer.write_sample(sample?)?;
    }
    writer.finalize()?;
    ensure!(
        output.len() == 44 + 2 * samples as usize,
        "Некорректная длина WAV"
    );
    Ok(output)
}

fn approved(entry: Option<&Entry>, take: &str) -> Result<()> {
    ensure!(
        entry.is_some_and(
            |e| e.selected.as_deref() == Some(take) && e.takes.iter().any(|t| t.id == take)
        ),
        "Сначала прими этот дубль в пакет или обнови реплику"
    );
    Ok(())
}

// The manifest is the only commit point. Older WAVs may still be playing.
fn change(st: &impl Host, v: &Value, dir: &Path) -> Result<()> {
    let _guard = WRITER
        .try_lock()
        .map_err(|_| anyhow::anyhow!("Идёт другое обновление подмены"))?;
    if dir.try_exists()? {
        ensure!(
            dir.canonicalize()? == st.root().canonicalize()?.join("live"),
            "Недопустимая ссылка на каталог подмены"
        );
    }
    let (table, revision) = Table::load(dir)?;
    ensure!(
        arg(v, "revision")? == revision,
        "Подмена уже изменилась. Обнови список"
    );
    let mut entries = table
        .entries
        .into_iter()
        .map(|r| (r.id.clone(), r))
        .collect::<BTreeMap<_, _>>();
    let action = arg(v, "action")?;
    let mut new_audio = None;
    if action == "collect" {
        let folder = st.root().join("opuscatalog");
        ensure!(
            folder.is_dir(),
            "Готовых индексов пока нет. Добавь текущую реплику"
        );
        let mut found = false;
        // Even a minimal serialized packet needs more than 80 bytes.
        let mut packet_count = entries.values().map(|r| r.packets.len()).sum::<usize>();
        for item in fs::read_dir(folder)? {
            let path = item?.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let id = path
                .file_stem()
                .and_then(|x| x.to_str())
                .context("Неверное имя индекса")?;
            if !hex(id, 24) {
                continue;
            }
            found = true;
            if !entries.contains_key(id) {
                ensure!(entries.len() < MAX_ENTRIES, "Лимит движка — 10 000 реплик");
                let route = index(st, id)?;
                packet_count += route.packets.len();
                ensure!(
                    packet_count <= TABLE_BYTES as usize / 80,
                    "Таблица подмены превышает 64 МиБ"
                );
                entries.insert(id.to_owned(), route);
            }
        }
        ensure!(found, "Нет готовых индексов");
    } else {
        let id = arg(v, "id")?;
        let path = index_path(st, id)?;
        let take = if action == "publish" {
            let take = arg(v, "take")?;
            approved(st.project().lock().unwrap().get(id), take)?;
            Some(take)
        } else {
            None
        };
        ensure!(
            matches!(action, "watch" | "publish" | "remove"),
            "Неизвестное действие"
        );
        if !entries.contains_key(id) {
            ensure!(action != "remove", "Реплика ещё не отслеживается");
            if !path.try_exists()? {
                build_index(id)?;
            }
            entries.insert(id.to_owned(), index(st, id)?);
        }
        let route = entries.get_mut(id).context("Нет маршрута")?;
        ensure!(
            route.samples == st.catalog().get(id)?.samples,
            "Длина оригинала изменилась"
        );
        if let Some(take) = take {
            let bytes = wav(&st.take_path(id, take, false)?, route.samples)?;
            let hash = blake3::hash(&bytes).to_string();
            route.take = Some(hash.clone());
            if st.catalog().get(id)?.story.is_some() {
                route.story_resume(true);
            }
            new_audio = Some((id, take, hash, bytes));
        } else if action == "remove" {
            route.take = None;
            if route.standalone {
                route.story_resume(false);
            }
        }
    }
    let next = Table {
        version: 1,
        entries: entries.into_values().collect(),
    };
    next.check()?;
    let bytes = serde_json::to_vec(&next)?;
    ensure!(
        bytes.len() as u64 <= TABLE_BYTES,
        "Таблица подмены превышает 64 МиБ"
    );
    if let Some((id, take, hash, content)) = new_audio {
        let takes = dir.join("takes");
        if takes.try_exists()? {
            ensure!(
                takes.canonicalize()? == dir.canonicalize()?.join("takes"),
                "Недопустимая ссылка на каталог дублей"
            );
        }
        let path = takes.join(format!("{hash}.wav"));
        if path.try_exists()? {
            ensure!(
                bounded(&path, content.len() as u64)? == content,
                "Повреждена ранее опубликованная копия WAV"
            );
        } else {
            atomic(&path, &content, false)?;
        }
        let project = st.project().lock().unwrap();
        approved(project.get(id), take)?;
        atomic(&dir.join("current.json"), &bytes, true)
    } else {
        atomic(&dir.join("current.json"), &bytes, true)
    }
}

// last.json is an atomic snapshot, not an event stream. Only first
// observations are kept; gaps in the sequence do not mark skipped lines.
#[derive(Default)]
pub struct Heard {
    waiting: usize,
    // Share small snapshots with readers without locking the project or the
    // history writer while searching and sorting the journal.
    hidden: std::sync::Arc<HashSet<String>>,
    pub order: Vec<usize>,
    seen: HashSet<usize>,
    journal: std::sync::Arc<Mutex<journal::Cache>>,
    coverage: std::sync::Arc<Mutex<journal::Coverage>>,
}
impl Heard {
    pub fn from_project(project: &Project) -> Self {
        Self {
            hidden: std::sync::Arc::new(
                project
                    .iter()
                    .filter(|(_, entry)| entry.hidden)
                    .map(|(id, _)| id.clone())
                    .collect(),
            ),
            ..Self::default()
        }
    }

    fn add(&mut self, index: usize) {
        if self.seen.insert(index) {
            self.order.push(index);
        }
    }
}
pub fn observe(st: &std::sync::Arc<impl Host>) -> Result<()> {
    let path = st.root().join("story-heard.txt");
    if path.try_exists()? {
        let contents = bounded(&path, 16 * 1024 * 1024)?;
        let mut heard = st.heard().lock().unwrap();
        for id in std::str::from_utf8(&contents)?.lines() {
            if let Some(i) = st.catalog().position(id) {
                heard.add(i)
            }
        }
    }
    let last = st.root().join("live/last.json");
    let weak = std::sync::Arc::downgrade(st);
    std::thread::Builder::new()
        .name("voice-history".into())
        .spawn(move || {
            let mut stamp = None;
            while let Some(st) = weak.upgrade() {
                if let Ok(modified) = last.metadata().and_then(|m| m.modified())
                    && stamp != Some(modified)
                {
                    match observe_snapshot(st.as_ref(), &last, &path) {
                        Ok(()) => stamp = Some(modified),
                        Err(err) => {
                            eprintln!("Не удалось сохранить порядок реплик: {err}");
                            stamp = Some(modified);
                        }
                    }
                }
                drop(st);
                std::thread::sleep(Duration::from_millis(150));
            }
        })?;
    Ok(())
}
pub fn observe_snapshot(st: &impl Host, last: &Path, path: &Path) -> Result<()> {
    let event: Event = serde_json::from_slice(&bounded(last, 4096)?)?;
    let Some(i) = st.catalog().position(&event.id) else {
        return Ok(());
    };
    let mut heard = st.heard().lock().unwrap();
    if heard.seen.contains(&i) {
        return Ok(());
    }
    // The global index can produce over 100k first encounters. Keep the
    // observer's write bounded and serialize it with the in-memory order.
    append_heard(path, &event.id)?;
    heard.add(i);
    Ok(())
}

fn append_heard(path: &Path, id: &str) -> Result<()> {
    use std::io::{Seek, SeekFrom};
    let mut file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)?;
    file.lock()?;
    let mut last = *b"\n";
    if file.metadata()?.len() > 0 {
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
    }
    // Keep an incomplete tail isolated without discarding earlier records.
    let separator = if last[0] == b'\n' { "" } else { "\n" };
    file.write_all(format!("{separator}{id}\n").as_bytes())?;
    Ok(())
}
fn event(st: &impl Host, path: &Path) -> Result<Value> {
    if !path.try_exists()? {
        return Ok(Value::Null);
    }
    let data: Event = serde_json::from_slice(&bounded(path, 4096)?)?;
    ensure!(hex(&data.id, 24), "Некорректный идентификатор события");
    let label = st.catalog().get(&data.id).ok().map(|row| &row.label);
    let mut value = json!(data);
    value["label"] = json!(label);
    if label.is_none() {
        journal::add_scene(st, &data.id, &mut value);
    }
    Ok(value)
}

#[derive(Clone, Deserialize)]
pub struct Miss {
    pub id: String,
    pub pid: u32,
    pub session_ms: Option<u64>,
    pub seq: u64,
    pub at_ms: u64,
}

#[derive(Deserialize)]
struct SceneLine {
    id: String,
    label: String,
    text: String,
}

pub fn api(st: &impl Host, author: &Author, v: &Value) -> Result<Value> {
    let dir = st.root().join("live");
    match arg(v, "op")? {
        "live" => {
            ensure!(author.owner(), "Изменять подмену может только владелец");
            change(st, v, &dir)?;
        }
        "liveStatus" => {}
        "missPick" => return journal::pick(st, author, &dir, v),
        _ => bail!("Неизвестная операция"),
    }
    let last = event(st, &dir.join("last.json"));
    let marked = event(st, &dir.join("marked.json"));
    let mut value =
        json!({"eventError":last.is_err()||marked.is_err(),"last":last.ok(),"marked":marked.ok()});
    if v["op"] == "liveStatus" && v["missing"] == true {
        value["missing"] = journal::page(st, &dir, v)?;
    }
    let (waiting, hidden) = {
        let heard = st.heard().lock().unwrap();
        (heard.waiting, heard.hidden.clone())
    };
    value["waiting"] = json!(waiting);
    for field in ["last", "marked"] {
        if value[field]["id"]
            .as_str()
            .is_some_and(|id| hidden.contains(id))
        {
            value[field] = Value::Null;
        }
    }
    if v["monitor"] == true || v["id"].is_string() || v["missing"] == true {
        journal::summary(st, &dir, &mut value);
        value["globalIndex"] = journal::coverage(st, &dir);
    }
    value["catalogLines"] = json!(st.catalog().unique);
    value["session"] = json!(*st.session().lock().unwrap());
    for field in ["last_miss", "last_route"] {
        if value["session"][field]
            .as_str()
            .is_some_and(|id| hidden.contains(id))
        {
            value["session"][field] = Value::Null;
        }
    }
    if let Some(id) = value["session"]["last_miss"].as_str()
        && let Ok(row) = st.catalog().get(id)
    {
        value["session"]["label"] = json!(row.label);
        value["session"]["text"] = json!(Draft::new(row).text);
    }
    if let Some(id) = v["id"].as_str() {
        let (table, revision) = Table::load(&dir)?;
        let current = table.entries.iter().find(|r| r.id == id);
        value["revision"] = json!(revision);
        value["tracked"] = json!(table.entries.len());
        value["published"] = json!(table.entries.iter().filter(|r| r.take.is_some()).count());
        value["watching"] = json!(current.is_some());
        value["active"] = json!(current.and_then(|r| r.take.as_ref()));
        value["selected"] = json!(
            st.project()
                .lock()
                .unwrap()
                .get(id)
                .and_then(|e| e.selected.as_ref())
        );
        value["indexed"] = json!(index_path(st, id).is_ok_and(|p| p.is_file()));
    }
    Ok(value)
}
