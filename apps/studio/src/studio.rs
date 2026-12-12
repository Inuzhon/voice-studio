use crate::{
    audio::{self, Settings},
    catalog::{self, Catalog, Config, Draft, Entry, Project, Take},
    delivery,
    editor::{self, RecipeExt},
    profiles, vox, zonos,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::{SystemTime, UNIX_EPOCH},
};
use voice_core::archive;

pub fn id() -> String {
    format!("{:032x}", rand::random::<u128>())
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
#[derive(Serialize, Clone)]
pub struct Job {
    pub winner: Option<String>,
    pub stoppable: bool,
    pub stop_requested: bool,
    pub key: String,
    pub line: String,
    pub title: String,
    pub state: String,
    pub message: String,
    pub path: Option<PathBuf>,
    pub created: u64,
}
enum Action {
    ImportPart(editor::Fragment, tempfile::TempPath),
    Fragment(editor::Fragment),
    Montage(editor::Publish),
    Cast(Box<Cast>),
    Score,
    Build {
        format: Option<archive::Format>,
        previous: Option<String>,
        items: Vec<(archive::Clip, PathBuf)>,
    },
    Record {
        remote: Option<Box<crate::cloud::Order>>,
        engine: String,
        draft: Draft,
        settings: Settings,
        reference: String,
        input: Option<PathBuf>,
    },
    Recognize {
        take: String,
    },
}
struct Task {
    key: String,
    line: String,
    action: Action,
}
pub struct Studio {
    pub session: Mutex<crate::live::relay::Session>,
    pub library: Mutex<crate::live::library::Library>,
    pub heard: Mutex<crate::live::Heard>,
    pub config: Config,
    pub catalog: Catalog,
    pub project: Mutex<Project>,
    pub jobs: Mutex<VecDeque<Job>>,
    tx: mpsc::Sender<Task>,
    original_lock: Mutex<()>,
}
impl Studio {
    pub fn new(config: Config) -> Result<Arc<Self>> {
        let catalog = Catalog::load(&config.index)?;
        let project = catalog::load_project(&config.root)?;
        let (tx, rx) = mpsc::channel::<Task>();
        let studio = Arc::new(Self {
            session: Mutex::default(),
            library: Mutex::default(),
            heard: Mutex::default(),
            config,
            catalog,
            project: Mutex::new(project),
            jobs: Mutex::default(),
            tx,
            original_lock: Mutex::new(()),
        });
        let weak = Arc::downgrade(&studio);
        std::thread::Builder::new()
            .name("voice-render".into())
            .spawn(move || {
                for task in rx {
                    let Some(worker) = weak.upgrade() else { break };
                    let key = task.key.clone();
                    {
                        let mut jobs = worker.jobs.lock().unwrap();
                        let Some(job) = jobs
                            .iter_mut()
                            .find(|j| j.key == key && j.state == "waiting")
                        else {
                            continue;
                        };
                        job.state = "running".into();
                    }
                    let result =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| worker.run(task)))
                            .unwrap_or_else(|_| Err(anyhow::anyhow!("Обработка прервалась")));
                    let mut jobs = worker.jobs.lock().unwrap();
                    if let Some(j) = jobs.iter_mut().find(|j| j.key == key) {
                        match result {
                            Ok((message, path)) => {
                                j.state = "done".into();
                                j.message = message;
                                j.path = Some(path);
                            }
                            Err(e) => {
                                j.state = "failed".into();
                                j.message = format!("{e:#}").chars().take(1800).collect();
                                if let Ok(dir) = worker.folder(&j.line) {
                                    let job_dir = dir.join(&key);
                                    if job_dir.join("raw.wav").is_file() {
                                        j.path = Some(job_dir);
                                    }
                                }
                            }
                        }
                    }
                }
            })?;
        if studio
            .project
            .lock()
            .unwrap()
            .values()
            .any(|e| e.takes.iter().any(|t| t.delivery.is_none()))
        {
            studio.score()?;
        }
        Ok(studio)
    }
    pub fn folder(&self, line: &str) -> Result<PathBuf> {
        self.catalog.get(line)?;
        Ok(self.config.root.join("clips").join(line))
    }
    pub fn original(&self, line: &str) -> Result<PathBuf> {
        let row = self.catalog.get(line)?;
        let dir = self.folder(line)?;
        let path = dir.join("original.wav");
        if path.is_file() {
            return Ok(path);
        }
        let _lock = self.original_lock.lock().unwrap();
        if path.is_file() {
            return Ok(path);
        }
        fs::create_dir_all(&dir)?;
        let tmp = tempfile::tempdir_in(&dir)?;
        let wav = archive::extract(&self.config.tools, &row.clip()?, &tmp.path().join("source"))?;
        ensure!(
            audio::read(&wav)?.len() == row.samples as usize,
            "Длительность оригинала не совпадает с индексом"
        );
        fs::rename(wav, &path)?;
        Ok(path)
    }
    pub fn update(&self, line: &str, change: impl FnOnce(&mut Entry) -> Result<()>) -> Result<()> {
        let row = self.catalog.get(line)?;
        let mut p = self.project.lock().unwrap();
        let mut e = p.get(line).cloned().unwrap_or_else(|| Entry {
            draft: Draft::new(row),
            ..Default::default()
        });
        change(&mut e)?;
        let prev = p.insert(line.into(), e);
        if let Err(err) = catalog::save(&self.config.root, &p, line) {
            if let Some(old) = prev {
                p.insert(line.into(), old);
            } else {
                p.remove(line);
            }
            return Err(err);
        }
        Ok(())
    }
    pub fn take_path(&self, line: &str, take: &str, raw: bool) -> Result<PathBuf> {
        ensure!(
            take.len() == 32 && take.bytes().all(|c| c.is_ascii_hexdigit()),
            "Неверный дубль"
        );
        Ok(self
            .folder(line)?
            .join(take)
            .join(if raw { "raw.wav" } else { "ready.wav" }))
    }
    fn enqueue(&self, line: &str, title: String, action: Action) -> Result<String> {
        let key = id();
        let mut jobs = self.jobs.lock().unwrap();
        ensure!(
            jobs.iter()
                .filter(|j| matches!(j.state.as_str(), "waiting" | "running"))
                .count()
                < 100,
            "Очередь заполнена"
        );
        jobs.push_front(Job {
            winner: None,
            stoppable: matches!(action, Action::Cast(_) | Action::Score),
            stop_requested: false,
            key: key.clone(),
            title,
            line: line.into(),
            state: "waiting".into(),
            message: "В очереди".into(),
            path: None,
            created: now(),
        });
        if jobs.len() > 200
            && let Some(i) = jobs
                .iter()
                .rposition(|j| !matches!(j.state.as_str(), "waiting" | "running"))
        {
            jobs.remove(i);
        }
        self.tx.send(Task {
            key: key.clone(),
            line: line.into(),
            action,
        })?;
        Ok(key)
    }
    pub fn import_comparison(&self, line: &str, mode: &str) -> Result<String> {
        let row = self.catalog.get(line)?;
        row.clip()?;
        let (engine, text, input) = crate::comparison::prepared(self, line, mode)?;
        let mut draft = self
            .project
            .lock()
            .unwrap()
            .get(line)
            .map(|p| p.draft.clone())
            .unwrap_or_else(|| Draft::new(row));
        draft.text = text;
        draft.check()?;
        self.enqueue(
            line,
            format!("Из сравнения · {engine} · {}", row.wave),
            Action::Record {
                remote: None,
                engine,
                draft,
                settings: Settings::default(),
                reference: String::new(),
                input: Some(input),
            },
        )
    }
    pub fn queue_take(
        &self,
        line: &str,
        v: &Value,
        upload: Option<Vec<u8>>,
        author: &crate::team::Author,
    ) -> Result<String> {
        let row = self.catalog.get(line)?;
        row.clip()?;
        let draft: Draft = serde_json::from_value(v["draft"].clone())?;
        draft.check()?;
        let engine = v["engine"].as_str().context("Укажи источник")?.to_owned();
        let remote = crate::cloud::prepare(author, &engine, v, &draft.text)?;
        let reference = v["reference"].as_str().unwrap_or("").to_string();
        if !reference.is_empty() && reference != "original" {
            self.reference(&reference)?;
        }
        let settings: Settings = serde_json::from_value(v["settings"].clone())?;
        if !v["casting"].is_null() {
            let request: CastRequest = serde_json::from_value(v["casting"].clone())?;
            request.check()?;
            ensure!(!draft.text.trim().is_empty(), "Укажи текст реплики");
            let cast = Cast {
                request,
                draft,
                settings,
                reference,
            };
            return self.enqueue(
                line,
                format!("Кастинг · {}", row.wave),
                Action::Cast(Box::new(cast)),
            );
        }
        let input = match engine.as_str() {
            _ if remote.is_some() => None,
            "VoxCPM2" | "ZONOS3-Mini" | "Qwen3-TTS" => {
                ensure!(!draft.text.trim().is_empty(), "Введи текст дубля");
                None
            }
            "WAV" => {
                let bytes = upload.context("Добавь WAV")?;
                ensure!(
                    bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE"),
                    "Ожидается WAV"
                );
                let dir = self.config.root.join("imports");
                fs::create_dir_all(&dir)?;
                let dest = dir.join(format!("{}.wav", id()));
                fs::write(&dest, bytes)?;
                Some(dest)
            }
            "Обработка" => {
                let take = v["take"].as_str().context("Выбери дубль")?;
                Some(self.take_path(line, take, true)?)
            }
            _ => bail!("Неизвестный источник"),
        };
        let engine = remote.as_ref().map_or(engine, |order| order.label());
        let title = format!("{engine} · {}", row.wave);
        self.enqueue(
            line,
            title,
            Action::Record {
                remote,
                engine,
                draft,
                settings,
                reference,
                input,
            },
        )
    }
    pub fn selected(&self, archive: &str) -> Result<Vec<(archive::Clip, PathBuf)>> {
        let p = self.project.lock().unwrap();
        let mut items = Vec::new();
        for (line, e) in p.iter() {
            let Some(take) = &e.selected else { continue };
            let row = self.catalog.get(line)?;
            if row.archive != archive {
                continue;
            }
            let path = self.take_path(line, take, false)?;
            ensure!(path.is_file(), "Нет файла дубля {}", row.wave);
            items.push((row.clip()?, path));
        }
        ensure!(!items.is_empty(), "Нет принятых дублей");
        Ok(items)
    }
    pub fn queue_build(
        &self,
        archive: &str,
        format: Option<archive::Format>,
        previous: Option<String>,
    ) -> Result<String> {
        let items = if let Some(job) = &previous {
            ensure!(
                format.is_some(),
                "Проверка AWC доступна для принятых дублей"
            );
            let exports = archive::exports(&self.config.root.join("exports"));
            ensure!(
                exports.get(job).is_some_and(|a| a == archive),
                "Не найдена сборка для этого RPF"
            );
            Vec::new()
        } else {
            self.selected(archive)?
        };
        let operation = format.map_or("Проверка AWC", archive::Format::label);
        let source = previous
            .clone()
            .unwrap_or_else(|| format!("{} шт.", items.len()));
        self.enqueue(
            "",
            format!("{operation} · {archive} · {source}"),
            Action::Build {
                format,
                items,
                previous,
            },
        )
    }
    fn run(&self, t: Task) -> Result<(String, PathBuf)> {
        let progress = |s: &str| {
            if let Some(j) = self
                .jobs
                .lock()
                .unwrap()
                .iter_mut()
                .find(|j| j.key == t.key)
            {
                j.message = s.to_string()
            }
        };
        let root = &self.config.root;
        ensure!(
            fs2::available_space(root)? > 100_000_000,
            "Недостаточно места"
        );
        match t.action {
            Action::Fragment(f) => f.generate(self, &t.line, &t.key, &progress, None),
            Action::ImportPart(f, path) => {
                f.generate(self, &t.line, &t.key, &progress, Some(&path))
            }
            Action::Cast(cast) => self.cast(&t.line, &t.key, *cast, &progress),
            Action::Montage(p) => {
                progress("Собираю фрагменты");
                let (draft, reference) = p.draft(self, &t.line)?;
                let folder = self.folder(&t.line)?;
                let dir = folder.join(&t.key);
                let tmp = tempfile::tempdir_in(&folder)?;
                let ready = tmp.path().join("ready.wav");
                let montage = p.recipe.render(self, &t.line, &ready)?;
                ensure!(
                    p.digest == montage.digest,
                    "Монтаж отличается от прослушанного варианта. Проверь исходники и обнови предпросмотр."
                );
                let pcm = audio::read(&ready)?;
                let metrics = audio::measure(&pcm);
                ensure!(metrics.peak > -50., "В результате осталась только тишина");
                fs::copy(&ready, tmp.path().join("raw.wav"))?;
                fs::rename(tmp.path(), &dir)?;
                let result = audio::ResultAudio {
                    metrics,
                    raw_ms: pcm.len() as u64 / 48,
                    ratio: 1.,
                    gain: 0.,
                };
                let mut take =
                    new_take(t.key.clone(), "Монтаж".into(), draft, reference, result, 0);
                take.montage = Some(montage);
                let message = self.finish(&t.line, &mut take, &progress)?;
                Ok((message, dir))
            }
            Action::Score => {
                let todo: Vec<_> = self
                    .project
                    .lock()
                    .unwrap()
                    .iter()
                    .flat_map(|(id, e)| {
                        e.takes
                            .iter()
                            .filter(|t| {
                                t.delivery.is_none()
                                    || t.similarity.as_ref().is_none_or(|s| s.second.is_none())
                                    || (t.profile.is_none() && t.reference.starts_with("profile:"))
                            })
                            .map(move |t| (id.clone(), t.id.clone(), t.reference.clone()))
                    })
                    .collect();
                let mut failed = 0;
                let mut last = String::new();
                for (i, (line, take, voice)) in todo.iter().enumerate() {
                    if self.stopping(&t.key) {
                        return Ok((
                            format!("Оценено {} из {} · остановлено", i - failed, todo.len()),
                            root.clone(),
                        ));
                    }
                    progress(&format!("Сравниваю голоса · {} из {}", i + 1, todo.len()));
                    let result = (|| -> Result<()> {
                        let wav = self.original(line)?;
                        let ready = self.take_path(line, take, false)?;
                        let delivery = delivery::compare(&wav, &ready);
                        let sim = crate::similarity::compare(root, &wav, &ready);
                        let profile = profiles::assess(self, voice, &ready).ok();
                        self.update(line, |e| {
                            let t = e
                                .takes
                                .iter_mut()
                                .find(|t| t.id == *take)
                                .context("Нет дубля")?;
                            if let Ok(ref d) = delivery {
                                t.delivery = Some(d.clone());
                            }
                            if let Ok(ref s) = sim {
                                t.similarity = Some(s.clone());
                            }
                            if profile.is_some() {
                                t.profile = profile;
                            }
                            Ok(())
                        })?;
                        sim?;
                        delivery?;
                        Ok(())
                    })();
                    if let Err(e) = result {
                        failed += 1;
                        last = format!(" · {e:#}");
                    }
                }
                Ok((
                    format!("Оценено {} из {}{}", todo.len() - failed, todo.len(), last),
                    root.clone(),
                ))
            }
            Action::Build {
                format,
                items,
                previous,
            } => {
                let work = root
                    .join("exports")
                    .join(format!("{}-{}", now(), &t.key[..8]));
                if let Some(job) = previous {
                    let format = format.context("Выбери формат")?;
                    let path = archive::repack(&self.config.tools, &work, &job, format, progress)?;
                    return Ok((format!("Готово · {}", format.label()), path));
                }
                let path = archive::build_for(&self.config.tools, &items, &work, format, progress)?;
                Ok((format!("Проверено реплик: {}", items.len()), path))
            }
            Action::Recognize { take } => {
                progress("Сверяю с текстом");
                let path = self.take_path(&t.line, &take, false)?;
                let text = self
                    .project
                    .lock()
                    .unwrap()
                    .get(&t.line)
                    .and_then(|e| e.takes.iter().find(|x| x.id == take))
                    .context("Нет дубля")?
                    .draft
                    .text
                    .clone();
                let transcript = crate::asr::transcribe(&root.join("gigaam"), &path, &text)?;
                self.update(&t.line, |e| {
                    e.takes
                        .iter_mut()
                        .find(|x| x.id == take)
                        .context("Нет дубля")?
                        .transcript = Some(transcript);
                    Ok(())
                })?;
                Ok(("Текст распознан".into(), self.folder(&t.line)?.join(take)))
            }
            Action::Record {
                remote,
                engine,
                draft,
                settings,
                reference: mut voice,
                input,
            } => {
                progress("Извлекаю оригинал");
                let original = self.original(&t.line)?;
                if engine == "Qwen3-TTS" && voice.is_empty() {
                    voice = "original".into();
                }
                let sample = match voice.as_str() {
                    "" => None,
                    "original" => Some(original.clone()),
                    _ => Some(self.reference(&voice)?),
                };
                let reference = sample.as_deref();
                let dir = self.folder(&t.line)?.join(&t.key);
                fs::create_dir(&dir)?;
                let raw = dir.join("raw.wav");
                if let Some(path) = input {
                    if engine == "WAV" {
                        fs::rename(path, &raw)?;
                    } else {
                        fs::copy(path, &raw)?;
                    }
                } else if let Some(order) = remote {
                    progress("Получаю речь от провайдера");
                    order.render(&draft.text, &raw)?;
                } else {
                    progress("Синтез речи");
                    match engine.as_str() {
                        "Qwen3-TTS" => crate::night::synth(
                            root,
                            &draft.text,
                            reference.context("Укажи образец")?,
                            &raw,
                        )?,
                        "VoxCPM2" => vox::synth(
                            &root.join("vox"),
                            &draft.text,
                            &draft.style,
                            reference,
                            &raw,
                        )?,
                        "ZONOS3-Mini" => zonos::synth(
                            &root.join("zonos"),
                            &draft.text,
                            &draft.zonos_style,
                            reference,
                            &raw,
                        )?,
                        _ => bail!("Неизвестная модель"),
                    }
                }
                progress("Проверяю длительность и громкость");
                let result = audio::align(&dir, &raw, &original, settings)
                    .with_context(|| format!("Исходник сохранён в {}", raw.display()))?;
                let mut take =
                    new_take(t.key.clone(), engine, draft, voice, result, settings.offset);
                let message = self.finish(&t.line, &mut take, &progress)?;
                Ok((message, dir))
            }
        }
    }
    pub fn info(&self) -> Value {
        let p = self.project.lock().unwrap();
        let root = &self.config.root;
        let mut packages = std::collections::BTreeMap::<String, usize>::new();
        let mut takes = 0;
        for (k, v) in p.iter() {
            takes += v.takes.len();
            if v.selected.is_some()
                && let Ok(row) = self.catalog.get(k)
            {
                *packages.entry(row.archive.clone()).or_default() += 1;
            }
        }
        drop(p);
        json!({"total":self.catalog.rows.len(),"unique":self.catalog.unique,"banks":self.catalog.banks,"initial":self.catalog.default,
            "root":root,"free":fs2::available_space(root).unwrap_or(0),"packages":packages,"takes":takes,"recognition":crate::asr::installed(&root.join("gigaam")),
            "models":{"VoxCPM2":vox::status(&root.join("vox")),"ZONOS3-Mini":zonos::status(&root.join("zonos")),"Qwen3-TTS":crate::night::status(root)}})
    }
}
impl Studio {
    pub fn recognize(&self, line: &str, take: &str) -> Result<String> {
        let row = self.catalog.get(line)?;
        self.enqueue(
            line,
            format!("Распознавание · {}", row.wave),
            Action::Recognize { take: take.into() },
        )
    }
    pub fn voices(&self) -> Result<Vec<Value>> {
        let dir = self.config.root.join("voices");
        if !dir.is_dir() {
            return Ok(vec![]);
        }
        let mut voices = Vec::new();
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().and_then(|x| x.to_str()) == Some("json") {
                let data = serde_json::from_slice::<Value>(&fs::read(path)?)?;
                voices.push(data);
            }
        }
        voices.sort_by_key(|v| v["name"].as_str().unwrap_or("").to_lowercase());
        Ok(voices)
    }
    pub fn reference(&self, voice: &str) -> Result<PathBuf> {
        if let Some(id) = voice.strip_prefix("profile:") {
            return profiles::reference(self, id);
        }
        ensure!(
            voice.len() == 32 && voice.bytes().all(|c| c.is_ascii_hexdigit()),
            "Неверный образец"
        );
        let p = self.config.root.join("voices").join(format!("{voice}.wav"));
        ensure!(p.is_file(), "Нет файла образца");
        Ok(p)
    }
    pub fn create_voice(&self, line: &str, take: &str, name: &str) -> Result<Value> {
        let row = self.catalog.get(line)?;
        let name = name.trim();
        ensure!(
            !name.is_empty() && name.chars().count() <= 72,
            "Имя образца от 1 до 72 символов"
        );
        let source = if take.is_empty() {
            self.original(line)?
        } else {
            self.take_path(line, take, false)?
        };
        ensure!(
            (48000..=48000 * 30).contains(&row.samples),
            "Выбери образец от 1 до 30 секунд"
        );
        let dir = self.config.root.join("voices");
        fs::create_dir_all(&dir)?;
        let key = id();
        let data = json!({"name":name,"id":key,"line":line,"wave":row.wave,"take":take});
        fs::copy(source, dir.join(format!("{key}.wav")))?;
        fs::write(
            dir.join(format!("{key}.json")),
            serde_json::to_vec_pretty(&data)?,
        )?;
        Ok(data)
    }
}
impl Studio {
    pub fn score(&self) -> Result<String> {
        self.enqueue("", "Сходство голосов".into(), Action::Score)
    }
    pub fn matches(&self) -> Result<Value> {
        let p = self.project.lock().unwrap();
        let mut rows = Vec::new();
        for (line, e) in p.iter() {
            let Ok(row) = self.catalog.get(line) else {
                continue;
            };
            for (i, t) in e.takes.iter().enumerate() {
                rows.push(
                    json!({"line":line,"wave":row.wave,"actor":e.draft.actor,"num":i+1,"id":t.id,
                    "source":t.source,"text":t.draft.text,"chosen":e.selected.as_ref()==Some(&t.id),"rank":voice_project::ranking::rank(t),"profile":t.profile,"series":t.series,
                    "exact":t.transcript.as_ref().map(|r|r.exact),"similarity":t.similarity}),
                );
            }
        }
        Ok(Value::Array(rows))
    }
}
fn new_take(
    id: String,
    source: String,
    draft: Draft,
    reference: String,
    result: audio::ResultAudio,
    offset: u32,
) -> Take {
    Take {
        id,
        source,
        draft,
        reference,
        metrics: result.metrics,
        created: now(),
        raw_ms: result.raw_ms,
        ratio: result.ratio,
        gain: result.gain,
        offset,
        transcript: None,
        similarity: None,
        delivery: None,
        profile: None,
        montage: None,
        series: None,
    }
}
#[derive(Clone, serde::Deserialize)]
struct CastRequest {
    engines: Vec<String>,
    rounds: u8,
    /// Zero means try all requested variants.
    target: f64,
    voice_min: f64,
}
impl CastRequest {
    fn check(&self) -> Result<()> {
        ensure!(
            (1..=3).contains(&self.engines.len())
                && self
                    .engines
                    .iter()
                    .all(|e| matches!(e.as_str(), "ZONOS3-Mini" | "VoxCPM2" | "Qwen3-TTS"))
                && self
                    .engines
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == self.engines.len(),
            "Выбери от одной до трёх разных моделей"
        );
        ensure!(
            (1..=6).contains(&self.rounds)
                && (0.0..=100.0).contains(&self.target)
                && (0.0..=100.0).contains(&self.voice_min),
            "Проверь число проб и порог"
        );
        Ok(())
    }
}
#[derive(Clone)]
struct Cast {
    request: CastRequest,
    draft: Draft,
    settings: Settings,
    reference: String,
}
fn next_seed(style: &str, round: u8) -> String {
    if round == 0 {
        return style.to_owned();
    }
    let mut parts: Vec<String> = style
        .split([',', ';', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let mut seed = 1;
    parts.retain(|p| {
        if let Some(Ok(s)) = p
            .to_lowercase()
            .strip_prefix("seed=")
            .map(|v| v.parse::<i32>())
        {
            seed = s;
            false
        } else {
            true
        }
    });
    let updated = seed.wrapping_add(round as i32) & i32::MAX;
    parts.push(format!("seed={updated}"));
    parts.join(", ")
}
impl Studio {
    pub fn import_part(&self, line: &str, v: &Value, bytes: Vec<u8>) -> Result<String> {
        let row = self.catalog.get(line)?;
        ensure!(
            bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE"),
            "Ожидается WAV"
        );
        let mut req: editor::Fragment = serde_json::from_value(v["fragment"].clone())?;
        req.reference.clear();
        req.check(self, line)?;
        req.engine = "WAV".into();
        let path = tempfile::NamedTempFile::new_in(&self.config.root)?.into_temp_path();
        fs::write(&path, bytes)?;
        self.enqueue(
            line,
            format!("Вставка WAV · {}", row.wave),
            Action::ImportPart(req, path),
        )
    }
    pub fn queue_fragment(&self, line: &str, v: &Value) -> Result<String> {
        let row = self.catalog.get(line)?;
        let req: editor::Fragment = serde_json::from_value(v["fragment"].clone())?;
        req.check(self, line)?;
        self.enqueue(
            line,
            format!("Фрагмент · {} · {}", req.engine, row.wave),
            Action::Fragment(req),
        )
    }
    pub fn queue_montage(&self, line: &str, v: &Value) -> Result<String> {
        let row = self.catalog.get(line)?;
        let req: editor::Publish = serde_json::from_value(v.clone())?;
        req.draft(self, line)?;
        req.recipe.validate(self, line)?;
        self.enqueue(line, format!("Монтаж · {}", row.wave), Action::Montage(req))
    }
    fn stopping(&self, key: &str) -> bool {
        self.jobs
            .lock()
            .unwrap()
            .iter()
            .any(|j| j.key == key && j.stop_requested)
    }
    fn finish(&self, line: &str, take: &mut Take, progress: &dyn Fn(&str)) -> Result<String> {
        let root = &self.config.root;
        let ready = self.take_path(line, &take.id, false)?;
        let wav = self.original(line)?;
        progress("Проверяю слова через GigaAM v4");
        let mut message = "Дубль готов".to_string();
        match crate::asr::transcribe(&root.join("gigaam"), &ready, &take.draft.text) {
            Ok(t) => take.transcript = Some(t),
            Err(e) => message.push_str(&format!(" · без проверки слов · {e:#}")),
        }
        progress("Сравниваю голоса");
        match crate::similarity::compare(root, &wav, &ready) {
            Ok(s) => {
                message.push_str(&format!(" · сходство {:.1}%", s.percent()));
                take.similarity = Some(s);
            }
            Err(e) => message.push_str(&format!(" · без оценки тембра · {e:#}")),
        }
        if take.reference.starts_with("profile:") {
            match profiles::assess(self, &take.reference, &ready) {
                Ok(p) => take.profile = Some(p),
                Err(e) => message.push_str(&format!(" · профиль не оценён · {e:#}")),
            }
        }
        progress("Сопоставляю темп и интонацию");
        match delivery::compare(&wav, &ready) {
            Ok(d) => take.delivery = Some(d),
            Err(e) => message.push_str(&format!(" · без оценки подачи · {e:#}")),
        }
        self.update(line, |entry| {
            entry.takes.push(take.clone());
            Ok(())
        })?;
        Ok(message)
    }
    fn cast(
        &self,
        line: &str,
        key: &str,
        cast: Cast,
        progress: &dyn Fn(&str),
    ) -> Result<(String, PathBuf)> {
        let original = self.original(line)?;
        let sample = match cast.reference.as_str() {
            "" => None,
            "original" => Some(original.clone()),
            s => Some(self.reference(s)?),
        };
        let request = cast.request;
        let total = request.rounds as usize * request.engines.len();
        let mut best: Option<(bool, bool, f64, String)> = None;
        let mut errors = Vec::new();
        let mut completed = 0;
        let mut passed = false;
        let mut stopped = false;
        'rounds: for round in 0..request.rounds {
            for engine in &request.engines {
                if self.stopping(key) {
                    stopped = true;
                    break 'rounds;
                }
                let num = completed + errors.len() + 1;
                let show = |s: &str| progress(&format!("Проба {num}/{total} · {engine} · {s}"));
                let run = || -> Result<Take> {
                    ensure!(
                        fs2::available_space(&self.config.root)? > 100_000_000,
                        "Недостаточно места"
                    );
                    let mut draft = cast.draft.clone();
                    draft.zonos_style = next_seed(
                        &draft.zonos_style,
                        if engine == "ZONOS3-Mini" { round } else { 0 },
                    );
                    let style = if engine == "ZONOS3-Mini" {
                        &draft.zonos_style
                    } else {
                        &draft.style
                    };
                    let uid = id();
                    let dir = self.folder(line)?.join(&uid);
                    fs::create_dir(&dir)?;
                    let raw = dir.join("raw.wav");
                    show("Синтез речи");
                    let default_voice = engine == "Qwen3-TTS" && sample.is_none();
                    editor::synth(
                        &self.config.root,
                        engine,
                        &draft.text,
                        style,
                        if default_voice {
                            Some(&original)
                        } else {
                            sample.as_deref()
                        },
                        &raw,
                    )?;
                    show("Подгоняю длительность");
                    let result = audio::align(&dir, &raw, &original, cast.settings)?;
                    let mut take = new_take(
                        uid,
                        engine.clone(),
                        draft,
                        if default_voice {
                            "original".to_owned()
                        } else {
                            cast.reference.clone()
                        },
                        result,
                        cast.settings.offset,
                    );
                    take.series = Some(key.to_owned());
                    self.finish(line, &mut take, &show)?;
                    Ok(take)
                };
                match run() {
                    Ok(t) => {
                        completed += 1;
                        let exact = t.transcript.as_ref().is_some_and(|s| s.exact);
                        let rank = voice_project::ranking::rank(&t);
                        let voice = if cast.reference.starts_with("profile:") {
                            t.profile.as_ref().map(|p| p.percent)
                        } else {
                            t.similarity.as_ref().map(|s| s.percent())
                        };
                        let meets = exact
                            && voice.is_some_and(|v| v >= request.voice_min)
                            && t.delivery.is_some();
                        let candidate = (meets, exact, rank, t.id);
                        if best
                            .as_ref()
                            .is_none_or(|b| (meets, exact, rank) > (b.0, b.1, b.2))
                        {
                            best = Some(candidate)
                        }
                        if request.target > 0. && rank >= request.target && meets {
                            passed = true
                        }
                    }
                    Err(e) => errors.push(format!("{engine} · {e:#}")),
                }
            }
            if passed {
                break;
            }
        }
        let Some((ok, _, points, winner)) = best else {
            bail!(
                "{}",
                errors.first().map_or("Кастинг остановлен", String::as_str)
            )
        };
        if let Some(j) = self.jobs.lock().unwrap().iter_mut().find(|j| j.key == key) {
            j.winner = Some(winner.clone());
        }
        let mut summary = format!("Дублей {completed} · лучший {points:.1} из 100");
        if stopped {
            summary.push_str(" · остановлено")
        } else if passed {
            summary.push_str(" · цель достигнута")
        } else if !ok || request.target > 0. {
            summary.push_str(" · нужна проверка")
        }
        if let Some(err) = errors.first() {
            summary.push_str(&format!(" · ошибок {} · {err}", errors.len()));
        }
        Ok((
            summary.chars().take(900).collect(),
            self.folder(line)?.join(winner),
        ))
    }
}
#[test]
fn casting_seeds() {
    assert_eq!(next_seed("seed=7, радость", 2), "радость, seed=9");
    assert_eq!(next_seed("", 1), "seed=2");
    assert_eq!(next_seed("seed=2147483647", 1), "seed=0");
}
