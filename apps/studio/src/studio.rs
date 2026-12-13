use crate::{
    audio::{self, Settings},
    catalog::{self, Catalog, Config, Draft, Entry, Project, Take},
    delivery,
    editor::{self, RecipeExt},
    profiles,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use voice_core::archive;
mod chapter;
mod originals;
mod pauses;
mod retakes;
mod speakers;
#[cfg(test)]
pub use voice_jobs::Job;
use voice_jobs::{History, Policy, Queue};
use voice_pipeline::{Cast, CastRequest, new_take};
pub use voice_pipeline::{id, now};

enum Action {
    PauseSync,
    Retake(Arc<retakes::Order>),
    OriginalSpeech(voice_live::Originals),
    ImportPart(editor::Fragment, tempfile::TempPath),
    Fragment(editor::Fragment),
    Montage(editor::Publish),
    Cast(Box<Cast>),
    Chapter(Box<voice_pipeline::ChapterPlan>),
    Score {
        include_imports: bool,
    },
    Identify(Vec<String>),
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
type Task = voice_jobs::Task<Action>;
pub struct Studio {
    pub speakers: Mutex<voice_project::profiles::gallery::Gallery>,
    pub session: Mutex<crate::live::relay::Session>,
    pub library: Mutex<crate::live::library::Library>,
    pub heard: Mutex<crate::live::Heard>,
    pub config: Config,
    pub catalog: Catalog,
    pub project: Mutex<Project>,
    pub jobs: History,
    queue: Queue<Action>,
    original_lock: Mutex<()>,
    pauses: pauses::Pauses,
    retake_job: retakes::Pending,
}
impl Studio {
    pub fn new(config: Config) -> Result<Arc<Self>> {
        Self::open(config, true)
    }
    pub fn for_cli(config: Config) -> Result<Arc<Self>> {
        Self::open(config, false)
    }
    fn open(config: Config, background: bool) -> Result<Arc<Self>> {
        let catalog = Catalog::load_with_ambient(
            &config.index,
            Some(&config.root.join("chase/localized.tsv")),
        )?;
        crate::chase::discovery::restore(&config, &catalog)?;
        let project = catalog::load_project(&config.root)?;
        let (queue, worker) = if background {
            let (queue, worker) = Queue::open(&config.root, || Action::Score {
                include_imports: false,
            })?;
            (queue, Some(worker))
        } else {
            (Queue::detached(), None)
        };
        // A crash during analysis leaves a warning, not permission to start
        // the same operation again through the missing-metrics check below.
        let restored = !queue.history().lock().unwrap().is_empty();
        let studio = Arc::new(Self {
            speakers: Mutex::new(voice_project::profiles::gallery::Gallery::open(
                &config.root,
            )),
            session: Mutex::default(),
            library: Mutex::default(),
            heard: Mutex::new(crate::live::Heard::from_project(&project)),
            config,
            catalog,
            project: Mutex::new(project),
            jobs: queue.history(),
            queue,
            original_lock: Mutex::new(()),
            pauses: pauses::Pauses::default(),
            retake_job: Mutex::default(),
        });
        let Some(worker) = worker else {
            return Ok(studio);
        };
        worker.start(
            Arc::downgrade(&studio),
            |st| {
                ensure!(
                    fs2::available_space(&st.config.root)? > 100_000_000,
                    "Недостаточно места"
                );
                Ok(())
            },
            |st, task| {
                let path = st.folder(&task.line).ok().map(|dir| dir.join(&task.key));
                let key = task.key.clone();
                st.run(task).inspect_err(|_| {
                    if let Some(path) = path
                        && path.join("raw.wav").is_file()
                        && let Some(j) = st.jobs.lock().unwrap().iter_mut().find(|j| j.key == key)
                    {
                        j.path = Some(path);
                    }
                })
            },
        )?;
        if !restored
            && studio.project.lock().unwrap().values().any(|e| {
                e.takes
                    .iter()
                    .any(|t| t.imported.is_none() && t.delivery.is_none())
            })
        {
            studio.enqueue(
                "",
                "Сходство голосов".into(),
                Action::Score {
                    include_imports: false,
                },
            )?;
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
        if crate::chase::discovery::extract(self, row, tmp.path(), &path)? {
            return Ok(path);
        }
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
        let old = p.get(line);
        let visibility_changed = old.is_some_and(|x| x.hidden) != e.hidden;
        let hidden = e.hidden;
        let changed = old.map_or("", |x| x.draft.actor.as_str()) != e.draft.actor;
        if changed {
            e.voice_reference = false;
        }
        let refresh = changed || old.is_some_and(|x| x.voice_reference) != e.voice_reference;
        let prev = p.insert(line.into(), e);
        if let Err(err) = catalog::save(&self.config.root, &p, line) {
            if let Some(old) = prev {
                p.insert(line.into(), old);
            } else {
                p.remove(line);
            }
            return Err(err);
        }
        if visibility_changed {
            voice_live::set_hidden(self, line, hidden);
        }
        if refresh {
            self.speakers.lock().unwrap().invalidate();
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
    pub fn cancel_job(&self, key: &str) -> Result<()> {
        self.queue.cancel(key)
    }

    pub fn prioritize_job(&self, key: &str, priority: i8) -> Result<()> {
        self.queue.prioritize(key, priority)
    }

    fn enqueue(&self, line: &str, title: String, action: Action) -> Result<String> {
        let policy = Policy {
            priority: match &action {
                Action::Chapter(_)
                | Action::Score { .. }
                | Action::Identify(_)
                | Action::Retake(_)
                | Action::PauseSync => -1,
                Action::ImportPart(..) | Action::Fragment(_) | Action::Montage(_) => 1,
                _ => 0,
            },
            stoppable: matches!(
                action,
                Action::Cast(_)
                    | Action::Chapter(_)
                    | Action::Score { .. }
                    | Action::Identify(_)
                    | Action::PauseSync
                    | Action::Retake(_)
                    | Action::OriginalSpeech(_)
            ),
            recover_waiting: matches!(
                action,
                Action::Score {
                    include_imports: false
                }
            ),
        };
        self.queue.enqueue(
            Task {
                key: id(),
                line: line.into(),
                action,
            },
            title,
            policy,
        )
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
            name if voice_engine::is_local(name) => {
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
        let progress = |s: &str| self.queue.progress(&t.key, s);
        let root = &self.config.root;
        match t.action {
            Action::PauseSync => self.run_pauses(&t.key, &progress),
            Action::Retake(order) => self.run_retake(&t.key, &order, &progress),
            Action::OriginalSpeech(batch) => self.run_originals(&t.key, &batch),
            Action::Fragment(f) => f.generate(self, &t.line, &t.key, &progress, None),
            Action::ImportPart(f, path) => {
                f.generate(self, &t.line, &t.key, &progress, Some(&path))
            }
            Action::Cast(cast) => {
                let outcome = self.cast(&t.line, &t.key, *cast, &progress)?;
                if let Some(j) = self
                    .jobs
                    .lock()
                    .unwrap()
                    .iter_mut()
                    .find(|j| j.key == t.key)
                {
                    j.winner = Some(outcome.winner.clone());
                }
                Ok((outcome.summary, self.folder(&t.line)?.join(outcome.winner)))
            }
            Action::Chapter(plan) => self.run_chapter(&t.key, *plan, &progress),
            Action::Identify(lines) => self.identify(&t.key, lines, &progress),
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
            Action::Score { include_imports } => {
                let todo: Vec<_> = self
                    .project
                    .lock()
                    .unwrap()
                    .iter()
                    .flat_map(|(id, e)| {
                        e.takes
                            .iter()
                            .filter(|t| include_imports || t.imported.is_none())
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
                if voice_engine::qwen::is_qwen(&engine) && voice.is_empty() {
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
                } else {
                    let renderer = voice_engine::Engine::new(&engine, remote.as_deref())?;
                    progress(renderer.progress());
                    renderer.render(
                        root,
                        &draft.text,
                        renderer.style(&draft.style, &draft.zonos_style),
                        reference,
                        &raw,
                    )?;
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
        let count = self.catalog.total_rows();
        json!({"total":count,"unique":self.catalog.unique+(count-self.catalog.rows.len()),"banks":self.catalog.banks,"initial":self.catalog.default,
            "runtime": self.config.tools.engine_format().label(),
            "root":root,"free":fs2::available_space(root).unwrap_or(0),"packages":packages,"takes":takes,"recognition":crate::asr::installed(&root.join("gigaam")),
            "models":voice_engine::status(root)})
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
        self.enqueue(
            "",
            "Сходство голосов".into(),
            Action::Score {
                include_imports: true,
            },
        )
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
        self.queue.stopping(key)
    }
    fn finish(&self, line: &str, take: &mut Take, progress: &dyn Fn(&str)) -> Result<String> {
        let message = voice_pipeline::assess(
            &self.config.root,
            &self.original(line)?,
            &self.take_path(line, &take.id, false)?,
            take,
            progress,
        );
        self.store_take(line, take)?;
        Ok(message)
    }
    fn store_take(&self, line: &str, take: &Take) -> Result<()> {
        self.update(line, |entry| {
            entry.takes.push(take.clone());
            Ok(())
        })
    }
    fn cast(
        &self,
        line: &str,
        key: &str,
        cast: Cast,
        progress: &dyn Fn(&str),
    ) -> Result<voice_pipeline::Outcome> {
        let original = self.original(line)?;
        let sample = match cast.reference.as_str() {
            "" => None,
            "original" => Some(original.clone()),
            other => Some(self.reference(other)?),
        };
        voice_pipeline::Session {
            root: &self.config.root,
            original: &original,
            folder: &self.folder(line)?,
            sample: sample.as_deref(),
        }
        .cast(
            key,
            cast,
            || self.stopping(key),
            |take| self.store_take(line, take),
            progress,
        )
    }
}
