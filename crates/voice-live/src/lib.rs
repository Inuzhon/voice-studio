//! Owner-published, immutable WAVs and a single atomic routing table.
pub mod library;
pub mod relay;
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
const WAV_BYTES: u64 = 512 * 1024 * 1024;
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
        ensure!(
            bytes <= WAV_BYTES,
            "Суммарный размер дублей превышает 512 МиБ"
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

fn build_index(id: &str) -> Result<()> {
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
            new_audio = Some((id, take, hash, bytes));
        } else if action == "remove" {
            route.take = None;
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
    pub order: Vec<usize>,
    seen: HashSet<usize>,
}
impl Heard {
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
            if let Some(&i) = st.catalog().lookup.get(id) {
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
    let Some(&i) = st.catalog().lookup.get(&event.id) else {
        return Ok(());
    };
    let mut heard = st.heard().lock().unwrap();
    if heard.seen.contains(&i) {
        return Ok(());
    }
    let mut data = String::new();
    for &index in &heard.order {
        data.push_str(&st.catalog().rows[index].id);
        data.push('\n');
    }
    data.push_str(&event.id);
    data.push('\n');
    atomic(path, data.as_bytes(), path.exists())?;
    heard.add(i);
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
    if label.is_none()
        && let Ok(raw) = bounded(&st.root().join("opening/active.json"), 16 << 20)
        && let Ok(scenes) = serde_json::from_slice::<Vec<SceneLine>>(&raw)
        && let Some(scene) = scenes.iter().find(|line| line.id == data.id)
    {
        value["scene"] = json!(scene.label);
        value["text"] = json!(scene.text);
    }
    Ok(value)
}

#[derive(Deserialize)]
pub struct Miss {
    pub id: String,
    pub pid: u32,
    pub seq: u64,
    pub at_ms: u64,
}

#[derive(Deserialize)]
struct SceneLine {
    id: String,
    label: String,
    text: String,
}

// The bounded journal is read only when the panel requests it. A rollover may
// expose the same event twice. Its sequence is local to one game process.
fn missing(st: &impl Host, dir: &Path) -> Result<Value> {
    let mut seen = HashSet::new();
    let mut rows = BTreeMap::<String, (u64, usize)>::new();
    let mut skipped = 0usize;
    for name in ["missing.1.jsonl", "missing.jsonl"] {
        let path = dir.join(name);
        if !path.try_exists()? {
            continue;
        }
        let bytes = bounded(&path, 2 << 20)?;
        for line in bytes.split(|&b| b == b'\n').filter(|s| !s.is_empty()) {
            let Ok(hit) = serde_json::from_slice::<Miss>(line) else {
                skipped += 1;
                continue;
            };
            if !hex(&hit.id, 24) || hit.at_ms > 8_640_000_000_000_000 {
                skipped += 1;
                continue;
            }
            if seen.insert((hit.pid, hit.seq, hit.at_ms)) {
                let (last, count) = rows.entry(hit.id).or_default();
                *last = (*last).max(hit.at_ms);
                *count += 1;
            }
        }
    }
    let unique = rows.len();
    // The journal stays intact, including misses from earlier releases.
    let active = Table::load(dir)?
        .0
        .entries
        .into_iter()
        .filter(|r| r.take.is_some() && rows.contains_key(&r.id))
        .map(|r| r.id)
        .collect::<HashSet<_>>();
    let mut recent = rows.into_iter().collect::<Vec<_>>();
    recent.sort_by_key(|(id, (last, _))| (active.contains(id), std::cmp::Reverse(*last)));
    recent.truncate(100);
    let mut scenes = BTreeMap::new();
    let mut scene_error = false;
    let path = st.root().join("opening/active.json");
    if recent
        .iter()
        .any(|(id, _)| !st.catalog().lookup.contains_key(id))
        && path.is_file()
    {
        match bounded(&path, 16 << 20)
            .and_then(|data| Ok(serde_json::from_slice::<Vec<SceneLine>>(&data)?))
        {
            Ok(lines) => {
                for line in lines {
                    scenes.insert(line.id, (line.label, line.text));
                }
            }
            Err(_) => scene_error = true,
        }
    }
    let markup = regex::Regex::new(r"~[^~]*~")?;
    let mut items = Vec::new();
    for (id, (last, count)) in recent {
        let (source, label, text) = if let Ok(row) = st.catalog().get(&id) {
            ("catalog", &row.label, &row.ru)
        } else if let Some((label, text)) = scenes.get(&id) {
            ("opening", label, text)
        } else {
            items.push(json!({"id":id,"source":"unknown","at_ms":last,"count":count}));
            continue;
        };
        let text = markup
            .replace_all(text, " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        items.push(json!({"id":id,"label":label,"text":text,"source":source,
            "at_ms":last,"count":count}));
    }
    let resolved = items
        .iter()
        .filter_map(|row| row["id"].as_str())
        .filter(|id| active.contains(*id))
        .collect::<Vec<_>>();
    Ok(json!({"items":items,"total":seen.len(),"unique":unique,
        "resolved":resolved,"remaining":unique-active.len(),
        "skipped":skipped,"sceneError":scene_error}))
}

pub fn api(st: &impl Host, author: &Author, v: &Value) -> Result<Value> {
    let dir = st.root().join("live");
    match arg(v, "op")? {
        "live" => {
            ensure!(author.owner(), "Изменять подмену может только владелец");
            change(st, v, &dir)?;
        }
        "liveStatus" => {}
        _ => bail!("Неизвестная операция"),
    }
    let last = event(st, &dir.join("last.json"));
    let marked = event(st, &dir.join("marked.json"));
    let mut value =
        json!({"eventError":last.is_err()||marked.is_err(),"last":last.ok(),"marked":marked.ok()});
    if v["op"] == "liveStatus" && v["missing"] == true {
        value["missing"] = missing(st, &dir)?;
    }
    value["session"] = json!(*st.session().lock().unwrap());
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
