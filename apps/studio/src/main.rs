mod acting;
mod chase;
mod cloud;
mod comparison;
mod editor;
#[cfg(test)]
mod editor_tests;
mod emotion;
mod foreign;
mod leads;
mod live;
mod models;
mod night;
mod profiles;
mod similarity;
mod story_cast;
mod studio;
mod team;
mod web;
use voice_analysis::{delivery, splice};
use voice_core::audio;
use voice_project::catalog;
use voice_speech::asr;

use anyhow::{Context, Result, bail, ensure};
use catalog::{Config, Draft, Entry};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use studio::Studio;
use tiny_http::{Header, Method, Request, Response, Server};

static STOP: AtomicBool = AtomicBool::new(false);
fn arg<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().with_context(|| format!("Нет поля {k}"))
}
fn api(
    st: &Studio,
    v: &Value,
    upload: Option<Vec<u8>>,
    access: &team::Access,
    author: &team::Author,
) -> Result<Value> {
    let id = v["id"].as_str().unwrap_or("");
    match arg(v, "op")? {
        "info" => {
            let mut info = st.info();
            info["published"] = st.library.lock().unwrap().summary();
            let story = &st.catalog.story;
            info["story"] = json!({"groups":story.groups,"mapped":story.mapped,"direct":story.direct,"heard":st.heard.lock().unwrap().order.len()});
            if author.owner() {
                info["leads"] = json!(st.config.root.join("lead-cast/results.json").is_file());
                info["pilot"] = json!(st.config.root.join("prologue/pilot.json").is_file());
                info["providers"] = cloud::status();
                info["missingModels"] = json!(models::missing(&st.config.root));
            }
            if !author.owner() {
                info["root"] = Value::Null;
            }
            info["team"] = json!({"enabled":access.enabled,"me":author,"port":access.port});
            info["comparison"] = json!(st.config.root.join("cast100/scores.json").is_file());
            Ok(info)
        }
        "members" => access.manage(author, v),
        "provider" => cloud::manage(author, v),
        "actors" => cloud::actors::api(st, author, v, upload),
        "emotion" => emotion::inspect(st, id),
        "models" if author.owner() => models::api(&st.config.root, v),
        "pilot" if author.owner() => live::pilot::report(st),
        "leadReport" => leads::results(st),
        "live" | "liveStatus" | "missPick" => {
            if v["op"] == "live"
                && author.owner()
                && matches!(v["action"].as_str(), Some("watch" | "publish"))
                && st.catalog.get(id)?.ambient.is_some()
            {
                st.original(id)?;
            }
            live::api(st, author, v)
        }
        "sceneList" => Ok(st.library.lock().unwrap().scenes()),
        "pauses" => st.pause_report(v),
        "pauseRun" if author.owner() => Ok(json!(st.queue_pauses()?)),
        "retakes" => st.retake_report(v, author.owner()),
        "retakeRun" if author.owner() => Ok(json!(st.queue_retake(v)?)),
        "review" | "save" => team::write(st, author, v, access.enabled),
        "feed" => team::feed(st, v),
        "changes" => {
            let p = st.project.lock().unwrap();
            Ok(json!(p.get(id).and_then(|e| e.history.last())))
        }
        "profiles" => {
            let result = profiles::api(st, v)?;
            if v["action"] == "save" {
                st.speakers.lock().unwrap().reload_profiles(&st.config.root);
            }
            Ok(result)
        }
        "identify" if author.editor() => st.scan_voices(v),
        "voiceReference" if author.editor() => st.set_voice_reference(id, v, author),
        "gallery" => st.gallery(v),
        "parts" => editor::parts(st, id),
        "montageDraft" if author.owner() => editor::draft(st, id, v),
        "montageDraft" => editor::draft_for(st, id, v, &author.id),
        "fragment" => Ok(json!(st.queue_fragment(id, v)?)),
        "importPart" => Ok(json!(st.import_part(
            id,
            v,
            upload.context("Добавь WAV")?
        )?)),
        "montage" => Ok(json!(st.queue_montage(id, v)?)),
        "matches" => st.matches(),
        "compareImport" => Ok(json!(st.import_comparison(id, arg(v, "mode")?)?)),
        "score" => Ok(json!(st.score()?)),
        "chapterPlan" if author.owner() => st.chapter(v, None),
        "chapterRun" if author.owner() => st.chapter(v, Some(arg(v, "digest")?)),
        "voices" => Ok(json!(st.voices()?)),
        "voice" => st.create_voice(id, arg(v, "take")?, arg(v, "name")?),
        "recognize" => Ok(json!(st.recognize(id, arg(v, "take")?)?)),
        "originalSpeech" => st.original_speech(author, v),
        "jobs" => {
            let mut jobs = st.jobs.lock().unwrap().clone();
            if !author.owner() {
                for j in &mut jobs {
                    j.path = None;
                    if j.state == "failed" {
                        j.message = "Не удалось выполнить задание".into();
                    }
                }
            }
            Ok(serde_json::to_value(jobs)?)
        }
        "cancel" if author.owner() => {
            st.cancel_job(arg(v, "job")?)?;
            Ok(json!(true))
        }
        "priority" if author.owner() => {
            let priority = v["priority"]
                .as_i64()
                .filter(|n| (-1..=1).contains(n))
                .context("Неизвестный приоритет")?;
            st.prioritize_job(arg(v, "job")?, priority as i8)?;
            Ok(json!(true))
        }
        "list" => {
            let query = v["query"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .replace('ё', "е");
            ensure!(query.len() <= 1024, "Слишком длинный запрос");
            let words: Vec<_> = query.split_whitespace().collect();
            let filter = v["filter"].as_str().unwrap_or("single");
            let bank = v["bank"].as_str().unwrap_or("");
            let offset = v["offset"].as_u64().unwrap_or(0) as usize;
            let chapter = v["chapter"].as_str().unwrap_or("");
            let group = v["group"].as_str().unwrap_or("");
            let order = v["order"].as_str().unwrap_or("catalog");
            let voice = v["voice"].as_str().unwrap_or("");
            let kind = v["voiceKind"].as_str().unwrap_or("");
            let undubbed = v["undubbed"] == true;
            let police = v["police"].as_str().unwrap_or("");
            ensure!(
                matches!(
                    police,
                    "" | "all" | "radio" | "patrol" | "command" | "review" | "chase"
                ),
                "Неизвестный раздел полиции"
            );
            let chapter_number = match chapter {
                "" | "unknown" | "mapped" => 0,
                "1" | "2" | "3" | "4" | "5" => chapter.parse::<u8>()?,
                _ => bail!("Неизвестная глава"),
            };
            let indices: Box<dyn Iterator<Item = usize> + '_> = match order {
                "story" => Box::new(
                    st.catalog
                        .story
                        .order
                        .iter()
                        .copied()
                        .chain(st.catalog.rows.len()..st.catalog.total_rows()),
                ),
                "catalog" => Box::new(0..st.catalog.total_rows()),
                "heard" => Box::new(st.heard.lock().unwrap().order.clone().into_iter()),
                _ => bail!("Неизвестный порядок"),
            };
            let library = st.library.lock().unwrap();
            let p = st.project.lock().unwrap();
            let anchor = v["anchor"].as_str().unwrap_or("");
            let voices = st.speakers.lock().unwrap().view(&p);
            let mut matches = Vec::new();
            for index in indices {
                let r = st.catalog.at(index);
                if (chapter == "unknown" && r.story.is_some())
                    || (chapter == "mapped" && r.story.is_none())
                    || (chapter_number > 0 && r.story.is_none_or(|s| s.chapter != chapter_number))
                    || (!group.is_empty() && r.story.is_none_or(|s| s.group != group))
                    || (v["direct"] == true && r.story.is_none_or(|s| s.inferred))
                {
                    continue;
                }
                let e = p.get(&r.id);
                let hidden = e.is_some_and(|x| x.hidden);
                // Hidden lines leave every list but the one that shows them.
                if hidden && filter != "hidden" && v["hidden"] != true {
                    continue;
                }
                if !bank.is_empty() && bank != r.bank {
                    continue;
                }
                if !police.is_empty()
                    && if police == "all" {
                        !acting::police::confirmed(r)
                    } else if police == "chase" {
                        !acting::police::chase(r)
                    } else {
                        acting::police::category(r) != police
                    }
                {
                    continue;
                }
                let ok = match filter {
                    "all" => true,
                    "star" => e.is_some_and(|x| x.draft.star),
                    "takes" => e.is_some_and(|x| !x.takes.is_empty()),
                    "imported" => e.is_some_and(|x| x.takes.iter().any(|t| t.imported.is_some())),
                    "published" => library.lines.contains_key(&r.id),
                    "unpublished" => r.status == "single" && !library.lines.contains_key(&r.id),
                    "trash" => author.owner() && e.is_some_and(|x| !x.trash.is_empty()),
                    "hidden" => hidden,
                    "ready" => e.is_some_and(|x| x.selected.is_some()),
                    "todo" => r.status == "single" && e.is_none_or(|x| x.selected.is_none()),
                    _ => r.status == filter,
                };
                if !ok {
                    continue;
                }
                if undubbed
                    && (r.status != "single"
                        || e.is_some_and(|x| !x.takes.is_empty())
                        || library.lines.contains_key(&r.id))
                {
                    continue;
                }
                if (!voice.is_empty() || !kind.is_empty()) && !voices.matches(&r.id, voice, kind) {
                    continue;
                }
                if !words.is_empty() {
                    let extra = e
                        .map(|x| {
                            format!("{} {} {}", x.draft.actor, x.draft.text, x.draft.notes)
                                .to_lowercase()
                                .replace('ё', "е")
                        })
                        .unwrap_or_default();
                    if !words.iter().all(|w| {
                        r.search.contains(w)
                            || extra.contains(w)
                            || r.original_text
                                .get()
                                .is_some_and(|s| s.to_lowercase().replace('ё', "е").contains(w))
                    }) {
                        continue;
                    }
                }
                matches.push(index);
            }
            let count = matches.len();
            let position = st
                .catalog
                .position(anchor)
                .and_then(|i| matches.iter().position(|v| *v == i));
            let page_offset = position.map_or(offset, |i| i / 70 * 70);
            let results=matches.into_iter().skip(page_offset).take(70).map(|i|{
                    let r=st.catalog.at(i);
                    let e = p.get(&r.id);
                    let best = e.and_then(|x| {
                        x.takes
                            .iter()
                            .filter_map(|t| t.similarity.as_ref())
                            .map(|s| s.percent())
                            .max_by(f64::total_cmp)
                    });
                    json!({"row":r,"draft":e.map(|x|&x.draft),"published":library.lines.contains_key(&r.id),"ready":e.is_some_and(|x|x.selected.is_some()),"takes":e.map_or(0,|x|x.takes.len()),"best":best,"hidden":e.is_some_and(|x|x.hidden),"speaker":voices.labels.get(&r.id)})
            }).collect::<Vec<_>>();
            Ok(
                json!({"count":count,"rows":results,"offset":page_offset,"position":position,"voices":voices.names}),
            )
        }
        "line" => {
            let r = st.catalog.get(id)?;
            let mut entry = st
                .project
                .lock()
                .unwrap()
                .get(id)
                .cloned()
                .unwrap_or_else(|| Entry {
                    draft: Draft::new(r),
                    ..Default::default()
                });
            let trash=std::mem::take(&mut entry.trash).into_iter().filter(|_|author.owner())
                .map(|t|json!({"id":t.id,"source":t.source,"created":t.created,"text":t.draft.text})).collect::<Vec<_>>();
            let ranks: Vec<_> = entry
                .takes
                .iter()
                .map(voice_project::ranking::rank)
                .collect();
            let published = st.library.lock().unwrap().lines.get(id).cloned();
            let mut value = json!({"row":r,"entry":entry,"published":published,"trash":trash,"ranks":ranks,"revision":team::revision(&entry.draft)});
            if let Some(text) = r.original_text.get() {
                value["row"]["en"] = json!(text)
            }
            Ok(value)
        }
        "trashTake" | "restoreTake" => {
            ensure!(author.owner(), "Только владелец управляет корзиной");
            let target = arg(v, "take")?;
            let restore = v["op"] == "restoreTake";
            ensure!(
                !st.jobs
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|j| j.line == id && matches!(j.state.as_str(), "waiting" | "running")),
                "Дождись завершения заданий по этой реплике"
            );
            st.update(id, |e| {
                ensure!(
                    e.selected.as_deref() != Some(target),
                    "Сначала убери дубль из пакета"
                );
                let (from, to) = if restore {
                    (&mut e.trash, &mut e.takes)
                } else {
                    (&mut e.takes, &mut e.trash)
                };
                let index = from
                    .iter()
                    .position(|t| t.id == target)
                    .context("Дубль уже перемещён или не найден")?;
                ensure!(
                    !to.iter().any(|t| t.id == target),
                    "Дубль уже есть в списке"
                );
                if restore {
                    ensure!(
                        st.take_path(id, target, false)?.is_file(),
                        "Не найден WAV дубля"
                    )
                }
                let moved = from.remove(index);
                let note = moved.source.clone();
                to.push(moved);
                if restore {
                    to.sort_by_key(|t| t.created)
                }
                team::annotate(
                    e,
                    author,
                    if restore { "restoreTake" } else { "trashTake" },
                    &note,
                    target,
                );
                Ok(())
            })?;
            Ok(json!(true))
        }
        "choose" => {
            let take = arg(v, "take")?;
            st.update(id, |e| {
                if take.is_empty() {
                    e.selected = None;
                } else {
                    ensure!(e.takes.iter().any(|t| t.id == take), "Нет дубля");
                    let path = st.take_path(id, take, false)?;
                    ensure!(path.is_file(), "Файл недоступен");
                    e.selected = Some(take.into());
                }
                team::annotate(e, author, "choose", "", take);
                Ok(())
            })?;
            Ok(json!(true))
        }
        "hide" => {
            ensure!(
                author.editor(),
                "Скрывать реплики может редактор или владелец"
            );
            let hidden = v["hidden"] == true;
            st.update(id, |e| {
                e.hidden = hidden;
                team::annotate(
                    e,
                    author,
                    "hide",
                    "",
                    if hidden { "hidden" } else { "shown" },
                );
                Ok(())
            })?;
            Ok(json!(hidden))
        }
        "record" => Ok(json!(st.queue_take(id, v, upload, author)?)),
        "exports" => Ok(json!(voice_core::archive::exports(
            &st.config.root.join("exports")
        ))),
        "build" => {
            let format = if v["full"] == true {
                Some(if let Some(f) = v.get("format") {
                    serde_json::from_value(f.clone()).context("Неверный формат пакета")?
                } else {
                    st.config.tools.engine_format()
                })
            } else {
                None
            };
            let previous = v
                .get("previous")
                .map(|_| arg(v, "previous").map(str::to_owned))
                .transpose()?;
            Ok(json!(st.queue_build(
                arg(v, "archive")?,
                format,
                previous
            )?))
        }
        "folder" => {
            let key = arg(v, "job")?;
            let path = if key.is_empty() {
                st.config.root.clone()
            } else {
                st.jobs
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|j| j.key == key)
                    .and_then(|j| j.path.clone())
                    .context("Каталог недоступен")?
            };
            ensure!(
                path.is_dir()
                    && path
                        .canonicalize()?
                        .starts_with(st.config.root.canonicalize()?),
                "Неверный каталог"
            );
            Command::new("explorer.exe").arg(path).spawn()?;
            Ok(json!(true))
        }
        "stop" => {
            ensure!(!models::busy(), "Дождись завершения загрузки модели");
            ensure!(
                !st.jobs
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|j| matches!(j.state.as_str(), "waiting" | "running")),
                "Дождись завершения очереди"
            );
            STOP.store(true, Ordering::Relaxed);
            Ok(json!(true))
        }
        _ => bail!("Неизвестная операция"),
    }
}
fn header<'a>(r: &'a Request, name: &'static str) -> Option<&'a str> {
    r.headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str())
}
fn handle(r: &mut Request, st: &Studio, access: &team::Access) -> Result<(&'static str, Vec<u8>)> {
    let host = header(r, "Host").context("Нет адреса")?;
    let token = access.page_token(*r.remote_addr().context("Нет клиента")?, host)?;
    if *r.method() == Method::Get {
        return web::get(r.url(), token);
    }
    ensure!(*r.method() == Method::Post, "Нужен POST");
    let author = access.authenticate(token, header(r, "X-Session").unwrap_or(""))?;
    if let Some(origin) = header(r, "Origin") {
        ensure!(origin == format!("http://{host}"), "Local access only")
    }
    let upload = r.url() == "/upload";
    ensure!(upload || r.url() == "/api", "Неизвестный маршрут");
    let max = if upload { 64 * 1024 * 1024 } else { 128 * 1024 };
    let mut body = Vec::new();
    r.as_reader().take(max + 1).read_to_end(&mut body)?;
    ensure!(
        body.len() as u64 <= max,
        "Слишком большой файл, максимум 64 МиБ"
    );
    let (v, bytes): (Value, _) = if upload {
        let cut = body
            .iter()
            .position(|&x| x == b'\n')
            .context("Нет параметров WAV")?;
        ensure!(cut < 128 * 1024, "Слишком длинные параметры");
        let v: Value = serde_json::from_slice(&body[..cut])?;
        ensure!(
            v["op"] == "importPart"
                || v["op"] == "record" && v["engine"] == "WAV"
                || (author.owner()
                    && v["op"] == "actors"
                    && matches!(v["action"].as_str(), Some("clone" | "score"))),
            "Только импорт WAV"
        );
        (v, Some(body.split_off(cut + 1)))
    } else {
        (serde_json::from_slice(&body)?, None)
    };
    team::allow(&author, &v)?;
    if v["op"] == "retakeRun" {
        ensure!(
            !token.is_empty() && author.owner() && author.id == "owner",
            "Только локальный владелец"
        );
    }
    if v["op"] == "retakeAudio" {
        return Ok(("audio/wav", st.retake_audio(&v)?));
    }
    if v["op"] == "pauseAudio" {
        return Ok(("audio/wav", st.pause_audio(&v)?));
    }
    if v["op"] == "sceneAudio" {
        return Ok(("audio/wav", live::library::clip(st, arg(&v, "id")?)?));
    }
    if v["op"] == "pilotAudio" {
        ensure!(author.owner(), "Только для владельца");
        return Ok(("audio/wav", live::pilot::listen(st, arg(&v, "id")?)?));
    }
    if v["op"] == "leadAudio" {
        ensure!(author.owner(), "Только для владельца");
        return Ok(("audio/wav", leads::listen(st, &v)?));
    }
    if v["op"] == "elevenPreview" {
        return Ok((
            "audio/mpeg",
            cloud::actors::preview(&author, arg(&v, "voice")?)?,
        ));
    }
    if v["op"] == "compareList" {
        let all = st.config.root.join("cast100/qwen.json");
        return Ok((
            "application/json",
            fs::read(if all.is_file() {
                all
            } else {
                st.config.root.join("cast100/scores.json")
            })?,
        ));
    }
    if v["op"] == "compareAudio" {
        let id = arg(&v, "id")?;
        let mode = arg(&v, "mode")?;
        let path = comparison::audio_path(st, id, mode, v["fit"] == true)?;
        return Ok(("audio/wav", fs::read(path)?));
    }
    if v["op"] == "preview" {
        return Ok((
            "application/octet-stream",
            editor::preview(st, arg(&v, "id")?, &v)?,
        ));
    }
    if v["op"] == "audio" {
        let line = arg(&v, "id")?;
        let take = arg(&v, "take")?;
        let path = if let Some(part) = v["part"].as_str() {
            editor::part_path(st, line, part)?
        } else if let Some(voice) = v["voice"].as_str() {
            st.reference(voice)?
        } else if take.is_empty() {
            st.original(line)?
        } else {
            st.take_path(line, take, v["raw"] == true)?
        };
        ensure!(
            path.metadata()?.len() < 100 * 1024 * 1024,
            "Слишком длинная запись"
        );
        if v["part"].is_null()
            && v["voice"].is_null()
            && v["raw"] != true
            && let Ok(row) = st.catalog.get(line)
            && acting::police::chase(row)
            && chase::dispatch(&row.selector)
        {
            let tmp = tempfile::tempdir_in(&st.config.root)?;
            let audition = tmp.path().join("audition.wav");
            voice_core::audio::convert(&path, &audition, "asetrate=32000,aresample=48000")?;
            return Ok(("audio/wav", fs::read(audition)?));
        }
        return Ok(("audio/wav", fs::read(path)?));
    }
    let value = api(st, &v, bytes, access, &author)?;
    if let Some(
        kind @ ("record" | "montage" | "importPart" | "fragment" | "recognize" | "voice"
        | "compareImport"),
    ) = v["op"].as_str()
    {
        let target = value.as_str().unwrap_or("");
        let note = v["engine"]
            .as_str()
            .or_else(|| v["fragment"]["text"].as_str())
            .or_else(|| v["name"].as_str())
            .or_else(|| v["mode"].as_str())
            .unwrap_or("");
        st.update(arg(&v, "id")?, |e| {
            team::annotate(e, &author, kind, note, target);
            Ok(())
        })?;
    }
    Ok(("application/json", serde_json::to_vec(&value)?))
}
fn serve(mut r: Request, st: &Studio, access: &team::Access) {
    let (status, mime, data) = match handle(&mut r, st, access) {
        Ok((mime, data)) => (200, mime, data),
        Err(e) => (
            400,
            "application/json",
            json!({"error":format!("{e:#}")}).to_string().into_bytes(),
        ),
    };
    let mut response = Response::from_data(data).with_status_code(status);
    for (name, value) in [
        ("Content-Type", mime),
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        (
            "Content-Security-Policy",
            "default-src 'self'; style-src 'self' 'unsafe-inline'; media-src blob:; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        ),
    ] {
        response.add_header(Header::from_bytes(name, value).unwrap());
    }
    let _ = r.respond(response);
}
fn open(port: u16) -> Result<()> {
    let url = format!("http://127.0.0.1:{port}/");
    println!("{url}");
    if !std::env::args().any(|a| a == "--no-open") {
        Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", &url])
            .spawn()?;
    }
    Ok(())
}
fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("--version") => {
            println!("voice-studio {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--check-package") => return models::check_package(),
        _ => (),
    }
    if std::env::args().len() == 1
        && let Some(dir) = std::env::current_exe()?.parent()
        && dir.join(".env.example").is_file()
        && !dir.join(".env").try_exists()?
    {
        let mut file = fs::File::create_new(dir.join(".env"))?;
        std::io::copy(&mut fs::File::open(dir.join(".env.example"))?, &mut file)?;
        drop(file);
        println!("Заполни .env и запусти Voice Studio ещё раз.");
        Command::new("notepad.exe").arg(dir.join(".env")).spawn()?;
        return Ok(());
    }
    let config = Config::load()?;
    voice_live::configure_engine(&config.tools.inspector)?;
    if std::env::args().nth(1).as_deref() == Some("--pause-sync") {
        let st = Studio::for_cli(config)?;
        return match std::env::args().skip(2).collect::<Vec<_>>().as_slice() {
            [] => acting::sync::run(&st, &|msg| println!("{msg}"), &|| false),
            [flag] if flag == "--cache" => acting::sync::cache(&st),
            _ => bail!("--pause-sync [--cache]"),
        };
    }
    if std::env::args().nth(1).as_deref() == Some("--chase") {
        return chase::run(config, &std::env::args().skip(2).collect::<Vec<_>>());
    }
    if std::env::args().nth(1).as_deref() == Some("--acting") {
        return acting::run(
            Studio::for_cli(config)?.as_ref(),
            &std::env::args().skip(2).collect::<Vec<_>>(),
        );
    }
    if std::env::args().nth(1).as_deref() == Some("--import-foreign") {
        return foreign::run(config, &std::env::args().skip(2).collect::<Vec<_>>());
    }
    if std::env::args().nth(1).as_deref() == Some("--story-cast") {
        return story_cast::run(
            Studio::for_cli(config)?.as_ref(),
            &std::env::args().skip(2).collect::<Vec<_>>(),
        );
    }
    if std::env::args().nth(1).as_deref() == Some("--index-voices") {
        return Studio::for_cli(config)?.index_cached();
    }
    if std::env::args().nth(1).as_deref() == Some("--models") {
        return models::cli(&config.root);
    }
    if std::env::args().nth(1).as_deref() == Some("--prologue") {
        return emotion::run(Studio::for_cli(config)?.as_ref());
    }
    if std::env::args().nth(1).as_deref() == Some("--leads") {
        return leads::run(
            Studio::for_cli(config)?.as_ref(),
            std::env::args().nth(2).as_deref().unwrap_or("scan"),
        );
    }
    if std::env::args().nth(1).as_deref() == Some("--compare-native") {
        return comparison::compare_native(
            &config.root,
            &std::env::args().skip(2).collect::<Vec<_>>(),
        );
    }
    if std::env::args().nth(1).as_deref() == Some("--qwen-night") {
        return night::run(&config.root, std::env::args().any(|a| a == "--dry-run"));
    }
    if std::env::args().nth(1).as_deref() == Some("--check-words") {
        for path in std::env::args_os().skip(2) {
            let file = std::path::Path::new(&path);
            match asr::transcribe(&config.root.join("gigaam"), file, "") {
                Ok(t) => println!("{}\t{}", file.display(), t.text),
                Err(e) if e.to_string().contains("не обнаружил речь") => {
                    println!("{}\t[Речь не обнаружена]", file.display())
                }
                Err(e) => return Err(e),
            }
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--compare-continuation") {
        return comparison::continuation(&config.root);
    }
    if std::env::args().nth(1).as_deref() == Some("--compare-qwen") {
        return comparison::experiment(
            &config.root,
            std::env::args().any(|a| a == "--watch"),
            true,
        );
    }
    if std::env::args().nth(1).as_deref() == Some("--compare-set") {
        return comparison::run(&config.root, std::env::args().any(|a| a == "--watch"));
    }
    let socket = config.root.join("studio.port");
    let enabled = std::env::args().any(|a| a == "--team");
    let team_port = std::env::var("VOICE_STUDIO_PORT")
        .unwrap_or_else(|_| "7642".into())
        .parse::<u16>()?;
    let mode = config.root.join("studio.mode");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(config.root.join("studio.lock"))?;
    if lock.try_lock().is_err() {
        let port = fs::read_to_string(&socket)?.trim().parse::<u16>()?;
        if enabled && fs::read_to_string(&mode).as_deref().ok() != Some("team") {
            bail!(
                "Уже открыта локальная студия. Заверши её через настройки и запусти командный режим."
            );
        }
        if std::env::args().any(|a| a == "--local")
            && fs::read_to_string(&mode).as_deref().ok() == Some("team")
        {
            bail!(
                "Открыта студия для команды. Заверши её через настройки перед локальным запуском."
            );
        }
        return open(port);
    }
    let st = Studio::new(config)?;
    live::library::observe(&st)?;
    live::observe(&st)?;
    chase::discovery::start(&st)?;
    let bind = if enabled {
        format!("0.0.0.0:{team_port}")
    } else {
        "127.0.0.1:0".to_string()
    };
    let server = Arc::new(Server::http(bind).map_err(|e| anyhow::anyhow!("{e}"))?);
    let addr = server
        .server_addr()
        .to_ip()
        .context("Нет локального порта")?;
    let access = Arc::new(team::Access::new(&st.config.root, enabled, addr.port())?);
    let _relay = live::relay::start(&st)
        .map_err(|e| eprintln!("Прямая связь с игрой недоступна: {e}"))
        .ok();
    fs::write(mode, if enabled { "team" } else { "local" })?;
    if enabled {
        println!("Команда · {addr} · Приглашения доступны локально в разделе «Команда».");
    }
    fs::write(socket, addr.port().to_string())?;
    for _ in 0..5 {
        let (server, st, access) = (server.clone(), st.clone(), access.clone());
        std::thread::spawn(move || {
            for r in server.incoming_requests() {
                serve(r, &st, &access);
            }
        });
    }
    open(addr.port())?;
    while !STOP.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(250));
    }
    std::thread::sleep(Duration::from_millis(300));
    Ok(())
}
