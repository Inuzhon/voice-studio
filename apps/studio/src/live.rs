//! Owner-published, immutable WAVs and a single atomic routing table.
pub(crate) mod library;
pub(crate) mod opening;
pub(crate) mod pilot;
pub(crate) mod relay;
use crate::{arg, catalog::Entry, studio::Studio, team::Author};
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

const TABLE_BYTES: u64 = 64 * 1024 * 1024;
const WAV_BYTES: u64 = 512 * 1024 * 1024;
const MAX_SAMPLES: u32 = 48_000 * 180;
const MAX_ENTRIES: usize = 10_000;
static WRITER: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize)]
struct Packet {
    hash: String,
    frames: u32,
}

#[derive(Serialize, Deserialize)]
struct Route {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    scene: bool,
    id: String,
    samples: u32,
    skip: u32,
    packets: Vec<Packet>,
    #[serde(default)]
    take: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Table {
    version: u8,
    entries: Vec<Route>,
}

#[derive(Serialize, Deserialize)]
struct Event {
    id: String,
    seq: u64,
    at_ms: u64,
    replaced: bool,
}

fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn bounded(path: &Path, max: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    fs::File::open(path)?.take(max + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= max, "Файл превышает лимит движка");
    Ok(data)
}

fn atomic(path: &Path, data: &[u8], replace: bool) -> Result<()> {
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
    fn check(&self) -> Result<()> {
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
    fn check(&self) -> Result<()> {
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
    fn load(dir: &Path) -> Result<(Self, String)> {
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

fn index_path(st: &Studio, id: &str) -> Result<PathBuf> {
    st.catalog.get(id)?.clip()?;
    ensure!(hex(id, 24), "Неверный идентификатор");
    Ok(st
        .config
        .root
        .join("opuscatalog")
        .join(format!("{id}.json")))
}

fn index(st: &Studio, id: &str) -> Result<Route> {
    let path = index_path(st, id)?;
    let route: Route = serde_json::from_slice(&bounded(&path, 2 * 1024 * 1024)?)?;
    route.check()?;
    ensure!(
        route.id == id && route.take.is_none() && route.samples == st.catalog.get(id)?.samples,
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

fn wav(path: &Path, samples: u32) -> Result<Vec<u8>> {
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
fn change(st: &Studio, v: &Value, dir: &Path) -> Result<()> {
    let _guard = WRITER
        .try_lock()
        .map_err(|_| anyhow::anyhow!("Идёт другое обновление подмены"))?;
    if dir.try_exists()? {
        ensure!(
            dir.canonicalize()? == st.config.root.canonicalize()?.join("live"),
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
        let folder = st.config.root.join("opuscatalog");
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
            approved(st.project.lock().unwrap().get(id), take)?;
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
            route.samples == st.catalog.get(id)?.samples,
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
        let project = st.project.lock().unwrap();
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
pub fn observe(st: &std::sync::Arc<Studio>) -> Result<()> {
    let path = st.config.root.join("story-heard.txt");
    if path.try_exists()? {
        let contents = bounded(&path, 16 * 1024 * 1024)?;
        let mut heard = st.heard.lock().unwrap();
        for id in std::str::from_utf8(&contents)?.lines() {
            if let Some(&i) = st.catalog.lookup.get(id) {
                heard.add(i)
            }
        }
    }
    let last = st.config.root.join("live/last.json");
    let weak = std::sync::Arc::downgrade(st);
    std::thread::Builder::new()
        .name("voice-history".into())
        .spawn(move || {
            let mut stamp = None;
            while let Some(st) = weak.upgrade() {
                if let Ok(modified) = last.metadata().and_then(|m| m.modified())
                    && stamp != Some(modified)
                {
                    match observe_snapshot(&st, &last, &path) {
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
fn observe_snapshot(st: &Studio, last: &Path, path: &Path) -> Result<()> {
    let event: Event = serde_json::from_slice(&bounded(last, 4096)?)?;
    let Some(&i) = st.catalog.lookup.get(&event.id) else {
        return Ok(());
    };
    let mut heard = st.heard.lock().unwrap();
    if heard.seen.contains(&i) {
        return Ok(());
    }
    let mut data = String::new();
    for &index in &heard.order {
        data.push_str(&st.catalog.rows[index].id);
        data.push('\n');
    }
    data.push_str(&event.id);
    data.push('\n');
    atomic(path, data.as_bytes(), path.exists())?;
    heard.add(i);
    Ok(())
}
fn event(st: &Studio, path: &Path) -> Result<Value> {
    if !path.try_exists()? {
        return Ok(Value::Null);
    }
    let data: Event = serde_json::from_slice(&bounded(path, 4096)?)?;
    ensure!(hex(&data.id, 24), "Некорректный идентификатор события");
    let label = st.catalog.get(&data.id).ok().map(|row| &row.label);
    let mut value = json!(data);
    value["label"] = json!(label);
    if label.is_none()
        && let Ok(raw) = bounded(&st.config.root.join("opening/active.json"), 16 << 20)
        && let Ok(scenes) = serde_json::from_slice::<Vec<SceneLine>>(&raw)
        && let Some(scene) = scenes.iter().find(|line| line.id == data.id)
    {
        value["scene"] = json!(scene.label);
        value["text"] = json!(scene.text);
    }
    Ok(value)
}

#[derive(Deserialize)]
struct Miss {
    id: String,
    pid: u32,
    seq: u64,
    at_ms: u64,
}

#[derive(Deserialize)]
struct SceneLine {
    id: String,
    label: String,
    text: String,
}

// The bounded journal is read only when the panel requests it. A rollover may
// expose the same event twice. Its sequence is local to one game process.
fn missing(st: &Studio, dir: &Path) -> Result<Value> {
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
    let path = st.config.root.join("opening/active.json");
    if recent
        .iter()
        .any(|(id, _)| !st.catalog.lookup.contains_key(id))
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
        let (source, label, text) = if let Ok(row) = st.catalog.get(&id) {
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

pub fn api(st: &Studio, author: &Author, v: &Value) -> Result<Value> {
    let dir = st.config.root.join("live");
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
    value["session"] = json!(*st.session.lock().unwrap());
    if let Some(id) = value["session"]["last_miss"].as_str()
        && let Ok(row) = st.catalog.get(id)
    {
        value["session"]["label"] = json!(row.label);
        value["session"]["text"] = json!(crate::catalog::Draft::new(row).text);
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
            st.project
                .lock()
                .unwrap()
                .get(id)
                .and_then(|e| e.selected.as_ref())
        );
        value["indexed"] = json!(index_path(st, id).is_ok_and(|p| p.is_file()));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{audio, catalog::Config};
    use voice_core::archive::Tools;

    fn write_wav(path: &Path, rate: u32, n: usize) -> Result<()> {
        fs::create_dir_all(path.parent().unwrap())?;
        let mut f = hound::WavWriter::create(
            path,
            hound::WavSpec {
                channels: 1,
                sample_rate: rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for i in 0..n {
            f.write_sample((i as i16) - 400)?;
        }
        f.finalize()?;
        Ok(())
    }

    fn route(id: &str) -> Value {
        json!({"id":id,"samples":960,"skip":312,"packets":[
            {"hash":"a".repeat(64),"frames":960},{"hash":"b".repeat(64),"frames":960}]})
    }

    #[test]
    fn packet_and_wav_bounds() -> Result<()> {
        let valid = route(&"0".repeat(24));
        serde_json::from_value::<Route>(valid.clone())?.check()?;
        for (pointer, value) in [
            ("/samples", json!(0)),
            ("/skip", json!(5761)),
            ("/samples", json!(1609)),
            ("/id", json!("../out")),
            ("/packets/0/hash", json!("Z".repeat(64))),
            ("/packets/0/frames", json!(121)),
            ("/packets/0/frames", json!(5880)),
            ("/packets", json!([])),
        ] {
            let mut bad = valid.clone();
            *bad.pointer_mut(pointer).unwrap() = value;
            assert!(
                serde_json::from_value::<Route>(bad)?.check().is_err(),
                "{pointer}"
            );
        }
        let duplicates: Table =
            serde_json::from_value(json!({"version":1,"entries":[valid,valid]}))?;
        assert!(duplicates.check().is_err());
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("input.wav");
        write_wav(&file, 44100, 960)?;
        assert!(wav(&file, 960).is_err());
        write_wav(&file, 48000, 959)?;
        assert!(wav(&file, 960).is_err());
        write_wav(&file, 48000, 960)?;
        assert_eq!(wav(&file, 960)?, fs::read(&file)?);
        fs::OpenOptions::new()
            .write(true)
            .open(&file)?
            .set_len(60)?;
        assert!(wav(&file, 960).is_err());
        Ok(())
    }

    fn test_studio(root: &Path) -> Result<std::sync::Arc<Studio>> {
        let tsv = root.join("voices.tsv");
        fs::write(
            &tsv,
            concat!(
                "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k\n",
                "single\tTEST_01\t00000001\tTEST_A\tA\tТест\tTest\taudio.rpf\tbank\ta.awc\t0x0000000000000001/0x0000000000000002\t1\tOpus-mono\t960\n",
                "single\tTEST_02\t00000002\tTEST_B\tB\tТест два\tTest two\taudio.rpf\tbank\tb.awc\t0x0000000000000001/0x0000000000000003\t1\tOpus-mono\t960\n"
            ),
        )?;
        Studio::new(Config {
            root: root.to_owned(),
            index: tsv,
            tools: Tools {
                cli: root.join("unused.exe"),
                game: root.join("no-game"),
                victory: root.join("absent.exe"),
            },
        })
    }

    #[test]
    fn published_take_is_editable_without_overwriting_draft_approval_or_trash() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let st = test_studio(root)?;
        let id = &st.catalog.rows[0].id;
        st.update(id, |e| {
            e.draft.text = "Правка".into();
            Ok(())
        })?;
        let src = root.join("sample.wav");
        write_wav(&src, 48000, 960)?;
        let data = fs::read(src)?;
        let hash = blake3::hash(&data).to_string();
        let dir = root.join("live");
        atomic(&dir.join(format!("takes/{hash}.wav")), &data, false)?;
        let mut r = route(id);
        r["take"] = json!(hash);
        atomic(
            &dir.join("current.json"),
            &serde_json::to_vec(&json!({"version":1,"entries":[r]}))?,
            false,
        )?;
        library::refresh(&st);
        library::refresh(&st);
        let take = st.library.lock().unwrap().lines[id].clone();
        assert_eq!(fs::read(st.take_path(id, &take, false)?)?, data);
        st.update(id, |e| {
            assert_eq!(e.draft.text, "Правка");
            assert_eq!(e.takes.len(), 1);
            assert!(e.selected.is_none());
            e.trash.push(e.takes.remove(0));
            Ok(())
        })?;
        library::refresh(&st);
        assert!(st.project.lock().unwrap()[id].takes.is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "VICTORY_TEST_STUDIO_DIR must name a fresh directory, paired with the HLE test"]
    fn receive_isolated_engine_miss() -> Result<()> {
        let dir = PathBuf::from(std::env::var_os("VICTORY_TEST_STUDIO_DIR").context("test dir")?);
        fs::create_dir(&dir)?;
        let st = test_studio(&dir)?;
        let _endpoint = relay::start(&st)?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(60) {
            let session = json!(*st.session.lock().unwrap());
            if session["misses"] == 1 {
                assert_eq!(session["last_miss"], "a".repeat(24));
                assert!(session["at_ms"].as_u64().unwrap() > 0);
                assert!(!dir.join("live/missing.jsonl").exists());
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        bail!("No live miss from HLE")
    }

    #[test]
    fn receiver_accepts_real_framing_and_preserves_a_miss_after_disconnect() -> Result<()> {
        use std::net::TcpStream;
        let tmp = tempfile::tempdir()?;
        let st = test_studio(tmp.path())?;
        let endpoint = relay::start(&st)?;
        let file = tmp.path().join("live/studio.sync");
        let spec: Value = serde_json::from_slice(&fs::read(&file)?)?;
        let mut client = TcpStream::connect(("127.0.0.1", spec["port"].as_u64().unwrap() as u16))?;
        client.set_read_timeout(Some(Duration::from_secs(2)))?;
        writeln!(client, "VOICE1 {} 42", spec["token"].as_str().unwrap())?;
        let mut ok = [0; 3];
        client.read_exact(&mut ok)?;
        assert_eq!(&ok, b"OK\n");
        let id = &st.catalog.rows[0].id;
        writeln!(client, "{}", json!({"id":id,"seq":1,"pid":42,"at_ms":123}))?;
        drop(client);
        for _ in 0..100 {
            if json!(*st.session.lock().unwrap())["connected"] == false {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let state = json!(*st.session.lock().unwrap());
        assert_eq!(state["misses"], 1);
        assert_eq!(state["last_miss"], *id);
        assert_eq!(state["connected"], false);
        drop(endpoint);
        assert!(!file.exists());
        Ok(())
    }

    #[test]
    fn journal_groups_rotated_segments_and_resolves_cutscenes_without_cards() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let st = test_studio(root)?;
        let reviewer = Author {
            id: "member".into(),
            name: "Гость".into(),
            role: "reviewer".into(),
        };
        let query = json!({"op":"liveStatus","missing":true});
        crate::team::allow(&reviewer, &query)?;
        assert_eq!(api(&st, &reviewer, &query)?["missing"]["items"], json!([]));
        let dir = root.join("live");
        let id = &st.catalog.rows[0].id;
        let scene = "1".repeat(24);
        let absent = "2".repeat(24);
        let hit = |id: &str, pid: u32, seq: u64, at_ms: u64| {
            json!({"id":id,"pid":pid,"seq":seq,"at_ms":at_ms}).to_string()
        };
        let one = hit(id, 1, 1, 100);
        let two = hit(&scene, 1, 2, 200);
        atomic(
            &dir.join("missing.1.jsonl"),
            format!("{one}\n{two}\n").as_bytes(),
            false,
        )?;
        atomic(
            &dir.join("missing.jsonl"),
            format!(
                "{two}\n{}\n{}\n{}\n{{",
                hit(id, 2, 1, 100),
                hit(id, 2, 2, 300),
                hit(&absent, 3, 1, 50)
            )
            .as_bytes(),
            false,
        )?;
        let active = root.join("opening/active.json");
        atomic(
            &active,
            &serde_json::to_vec(&json!([
                {"id":scene,"text":"~b~Привет!~s~","label":"Начало"},
                {"id":id,"text":"Подмена","label":"Другая строка"}
            ]))?,
            false,
        )?;
        let plain = api(&st, &reviewer, &json!({"op":"liveStatus"}))?;
        assert!(plain.get("missing").is_none());
        let result = api(&st, &reviewer, &query)?;
        let log = &result["missing"];
        assert_eq!(log["total"], 5);
        assert_eq!(log["skipped"], 1);
        assert_eq!(log["unique"], 3);
        assert_eq!(
            log["items"][0],
            json!({"id":id,"at_ms":300,"count":3,"text":"Тест","source":"catalog","label":"TEST_A"})
        );
        assert_eq!(
            log["items"][1],
            json!({"id":scene,"at_ms":200,"count":1,"text":"Привет!","source":"opening","label":"Начало"})
        );
        assert_eq!(log["items"][2]["source"], "unknown");
        assert_eq!(log["remaining"], 3);
        let mut published = route(id);
        published["take"] = json!("d".repeat(64));
        atomic(
            &dir.join("current.json"),
            &serde_json::to_vec(&json!({"version":1,"entries":[published]}))?,
            false,
        )?;
        let updated = api(&st, &reviewer, &query)?;
        assert_eq!(updated["missing"]["remaining"], 2);
        assert_eq!(updated["missing"]["resolved"], json!([id]));
        assert_eq!(updated["missing"]["items"][2]["id"], *id);
        atomic(
            &dir.join("current.json"),
            br#"{"version":1,"entries":[]}"#,
            true,
        )?;
        atomic(&active, b"[", true)?;
        let degraded = api(&st, &reviewer, &query)?;
        assert_eq!(degraded["missing"]["sceneError"], true);
        assert_eq!(degraded["missing"]["items"][0]["source"], "catalog");
        assert_eq!(degraded["missing"]["items"][1]["source"], "unknown");
        Ok(())
    }

    #[test]
    fn owner_tracks_publishes_and_restores_without_overwriting_sources() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let st = test_studio(root)?;
        let id = &st.catalog.rows[0].id;
        let other = &st.catalog.rows[1].id;
        let owner = Author {
            id: "owner".into(),
            name: "Тест".into(),
            role: "owner".into(),
        };
        let live = root.join("live");
        let current = live.join("current.json");
        let status = json!({"op":"liveStatus","id":id});
        let watch = json!({"op":"live","action":"watch","id":id,"revision":""});
        for role in ["reviewer", "editor"] {
            let member = Author {
                id: "friend".into(),
                name: "Участник".into(),
                role: role.into(),
            };
            crate::team::allow(&member, &status)?;
            assert!(crate::team::allow(&member, &watch).is_err());
            assert!(api(&st, &member, &watch).is_err());
            assert_eq!(api(&st, &member, &status)?["tracked"], 0);
        }
        assert!(!live.exists());
        let take = "c".repeat(32);
        let input = st.take_path(id, &take, false)?;
        let valid = route(id);
        atomic(&index_path(&st, id)?, &serde_json::to_vec(&valid)?, false)?;
        let state = api(&st, &owner, &watch)?;
        assert_eq!(state["watching"], true);
        let rev = &state["revision"];
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&current)?)?["entries"][0]["take"],
            Value::Null
        );
        assert!(api(&st, &owner, &watch).is_err(), "Устаревшая версия");
        let publish = json!({"op":"live","action":"publish","id":id,"take":take,"revision":rev});
        assert!(api(&st, &owner, &publish).is_err());
        st.update(id,|entry|{
            entry.selected=Some(take.clone());
            entry.takes.push(serde_json::from_value(json!({
                "id":take,"source":"WAV","draft":{"text":"Тест"},"metrics":audio::measure(&[123;960]),
                "created":1,"raw_ms":20,"ratio":1.0,"gain":0.0,"offset":0
            }))?);
            Ok(())
        })?;
        write_wav(&input, 48000, 959)?;
        assert!(api(&st, &owner, &publish).is_err());
        assert_eq!(&api(&st, &owner, &status)?["revision"], rev);
        write_wav(&input, 48000, 960)?;
        let original = fs::read(&input)?;
        let hash = blake3::hash(&original).to_string();
        let published = api(&st, &owner, &publish)?;
        assert_eq!(published["active"], hash);
        let copy = live.join("takes").join(format!("{hash}.wav"));
        assert_eq!(fs::read(&copy)?, original);
        let collect =
            json!({"op":"live","action":"collect","id":id,"revision":published["revision"]});
        let path = index_path(&st, other)?;
        atomic(&path, &serde_json::to_vec(&valid)?, false)?;
        let snapshot = fs::read(&current)?;
        assert!(
            api(&st, &owner, &collect).is_err(),
            "Подложный ID в индексе"
        );
        assert_eq!(fs::read(&current)?, snapshot);
        atomic(&path, &serde_json::to_vec(&route(other))?, true)?;
        let all = api(&st, &owner, &collect)?;
        assert_eq!(all["tracked"], 2);
        assert_eq!(all["published"], 1);
        assert_eq!(all["active"], hash);
        atomic(
            &live.join("last.json"),
            &serde_json::to_vec(&json!({"id":id,"seq":1,"at_ms":500,"replaced":true}))?,
            false,
        )?;
        atomic(
            &live.join("marked.json"),
            &serde_json::to_vec(&json!({"id":other,"seq":2,"at_ms":800,"replaced":false}))?,
            false,
        )?;
        let events = api(&st, &owner, &json!({"op":"liveStatus"}))?;
        assert_eq!(events["last"]["label"], "TEST_A");
        assert_eq!(events["marked"]["id"], *other);
        let history = root.join("story-heard.txt");
        for name in ["last.json", "marked.json", "last.json"] {
            observe_snapshot(&st, &live.join(name), &history)?;
        }
        assert_eq!(st.heard.lock().unwrap().order, [0, 1]);
        assert_eq!(fs::read_to_string(history)?, format!("{id}\n{other}\n"));
        assert!(events.get("revision").is_none());
        let undo = json!({"op":"live","action":"remove","id":id,"revision":all["revision"]});
        let restored = api(&st, &owner, &undo)?;
        assert_eq!(restored["published"], 0);
        assert_eq!(restored["tracked"], 2);
        assert_eq!(restored["selected"], take);
        assert_eq!(fs::read(&copy)?, original);
        assert_eq!(fs::read(&input)?, original);
        Ok(())
    }
}
