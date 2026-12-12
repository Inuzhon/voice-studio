mod asr;
mod audio;
mod catalog;
mod cloud;
mod comparison;
mod delivery;
mod editor;
#[cfg(test)]
mod editor_tests;
mod emotion;
mod leads;
mod live;
mod models;
mod night;
mod profiles;
mod similarity;
mod splice;
mod story;
mod studio;
mod team;
mod vox;
mod zonos;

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
        "live" | "liveStatus" => live::api(st, author, v),
        "sceneList" => Ok(st.library.lock().unwrap().scenes()),
        "review" | "save" => team::write(st, author, v, access.enabled),
        "feed" => team::feed(st, v),
        "changes" => {
            let p = st.project.lock().unwrap();
            Ok(json!(p.get(id).and_then(|e| e.history.last())))
        }
        "profiles" => profiles::api(st, v),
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
        "voices" => Ok(json!(st.voices()?)),
        "voice" => st.create_voice(id, arg(v, "take")?, arg(v, "name")?),
        "recognize" => Ok(json!(st.recognize(id, arg(v, "take")?)?)),
        "jobs" => {
            let mut jobs = st.jobs.lock().unwrap().clone();
            if !author.owner() {
                for j in &mut jobs {
                    j.path = None;
                }
            }
            Ok(serde_json::to_value(jobs)?)
        }
        "cancel" => {
            let mut jobs = st.jobs.lock().unwrap();
            let key = arg(v, "job")?;
            let j = jobs
                .iter_mut()
                .find(|j| {
                    j.key == key && (j.state == "waiting" || j.state == "running" && j.stoppable)
                })
                .context("Задание нельзя остановить")?;
            if j.state == "running" {
                j.stop_requested = true;
                return Ok(json!(true));
            }
            j.state = "cancelled".into();
            j.message = "Отменено".into();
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
            let chapter_number = match chapter {
                "" | "unknown" | "mapped" => 0,
                "1" | "2" | "3" | "4" | "5" => chapter.parse::<u8>()?,
                _ => bail!("Неизвестная глава"),
            };
            let indices: Box<dyn Iterator<Item = usize> + '_> = match order {
                "story" => Box::new(st.catalog.story.order.iter().copied()),
                "catalog" => Box::new(0..st.catalog.rows.len()),
                "heard" => Box::new(st.heard.lock().unwrap().order.clone().into_iter()),
                _ => bail!("Неизвестный порядок"),
            };
            let library = st.library.lock().unwrap();
            let p = st.project.lock().unwrap();
            let anchor = v["anchor"].as_str().unwrap_or("");
            let mut matches = Vec::new();
            for index in indices {
                let r = &st.catalog.rows[index];
                if (chapter == "unknown" && r.story.is_some())
                    || (chapter == "mapped" && r.story.is_none())
                    || (chapter_number > 0 && r.story.is_none_or(|s| s.chapter != chapter_number))
                    || (!group.is_empty() && r.story.is_none_or(|s| s.group != group))
                    || (v["direct"] == true && r.story.is_none_or(|s| s.inferred))
                {
                    continue;
                }
                let e = if filter != "single" || !words.is_empty() {
                    p.get(&r.id)
                } else {
                    None
                };
                if !bank.is_empty() && bank != r.bank {
                    continue;
                }
                let ok = match filter {
                    "all" => true,
                    "star" => e.is_some_and(|x| x.draft.star),
                    "takes" => e.is_some_and(|x| !x.takes.is_empty()),
                    "published" => library.lines.contains_key(&r.id),
                    "trash" => author.owner() && e.is_some_and(|x| !x.trash.is_empty()),
                    "ready" => e.is_some_and(|x| x.selected.is_some()),
                    "todo" => r.status == "single" && e.is_none_or(|x| x.selected.is_none()),
                    _ => r.status == filter,
                };
                if !ok {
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
                    if !words
                        .iter()
                        .all(|w| r.search.contains(w) || extra.contains(w))
                    {
                        continue;
                    }
                }
                matches.push(index);
            }
            let count = matches.len();
            let position = st
                .catalog
                .lookup
                .get(anchor)
                .and_then(|i| matches.iter().position(|v| v == i));
            let page_offset = position.map_or(offset, |i| i / 70 * 70);
            let results=matches.into_iter().skip(page_offset).take(70).map(|i|{
                    let r=&st.catalog.rows[i];
                    let e = p.get(&r.id);
                    let best = e.and_then(|x| {
                        x.takes
                            .iter()
                            .filter_map(|t| t.similarity.as_ref())
                            .map(|s| s.percent())
                            .max_by(f64::total_cmp)
                    });
                    json!({"row":r,"draft":e.map(|x|&x.draft),"published":library.lines.contains_key(&r.id),"ready":e.is_some_and(|x|x.selected.is_some()),"takes":e.map_or(0,|x|x.takes.len()),"best":best})
            }).collect::<Vec<_>>();
            Ok(json!({"count":count,"rows":results,"offset":page_offset,"position":position}))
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
            let ranks: Vec<_> = entry.takes.iter().map(delivery::rank).collect();
            let published = st.library.lock().unwrap().lines.get(id).cloned();
            Ok(
                json!({"row":r,"entry":entry,"published":published,"trash":trash,"ranks":ranks,"revision":team::revision(&entry.draft)}),
            )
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
        "record" => Ok(json!(st.queue_take(id, v, upload, author)?)),
        "exports" => Ok(json!(voice_studio::archive::exports(
            &st.config.root.join("exports")
        ))),
        "build" => {
            let format = if v["full"] == true {
                Some(if let Some(f) = v.get("format") {
                    serde_json::from_value(f.clone()).context("Неверный формат пакета")?
                } else {
                    voice_studio::archive::Format::Victory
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
        return match r.url() {
            "/leads" if !token.is_empty() => Ok((
                "text/html; charset=utf-8",
                include_str!("../web/leads.html")
                    .replace("__SESSION__", token)
                    .into_bytes(),
            )),
            "/leads.js" => Ok((
                "text/javascript; charset=utf-8",
                include_bytes!("../web/leads.js").to_vec(),
            )),
            "/" => Ok((
                "text/html; charset=utf-8",
                include_str!("../web/index.html")
                    .replace("__SESSION__", token)
                    .into_bytes(),
            )),
            "/team.js" => Ok((
                "text/javascript; charset=utf-8",
                include_bytes!("../web/team.js").to_vec(),
            )),
            "/team.css" => Ok(("text/css", include_bytes!("../web/team.css").to_vec())),
            "/cloud.js" => Ok((
                "text/javascript; charset=utf-8",
                include_bytes!("../web/cloud.js").to_vec(),
            )),
            "/cloud.css" => Ok(("text/css", include_bytes!("../web/cloud.css").to_vec())),
            "/actors.js" => Ok((
                "text/javascript; charset=utf-8",
                include_bytes!("../web/actors.js").to_vec(),
            )),
            "/live.css" => Ok(("text/css", include_bytes!("../web/live.css").to_vec())),
            "/live.js" => Ok((
                "text/javascript; charset=utf-8",
                include_bytes!("../web/live.js").to_vec(),
            )),
            "/app.css" => Ok(("text/css", include_bytes!("../web/app.css").to_vec())),
            "/editor.css" => Ok(("text/css", include_bytes!("../web/editor.css").to_vec())),
            "/editor.js" => Ok((
                "text/javascript; charset=utf-8",
                concat!(
                    include_str!("../web/words.js"),
                    "\n",
                    include_str!("../web/editor.js")
                )
                .as_bytes()
                .to_vec(),
            )),
            "/delivery.css" => Ok(("text/css", include_bytes!("../web/delivery.css").to_vec())),
            "/delivery.js" => Ok((
                "text/javascript; charset=utf-8",
                include_bytes!("../web/delivery.js").to_vec(),
            )),
            "/profiles.css" => Ok(("text/css", include_bytes!("../web/profiles.css").to_vec())),
            "/profiles.js" => Ok((
                "text/javascript; charset=utf-8",
                include_bytes!("../web/profiles.js").to_vec(),
            )),
            "/app.js" => Ok((
                "text/javascript; charset=utf-8",
                include_bytes!("../web/app.js").to_vec(),
            )),
            _ => bail!("Нет страницы"),
        };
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
    author.allow(&v)?;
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
    if std::env::args().nth(1).as_deref() == Some("--models") {
        return models::cli(&config.root);
    }
    if std::env::args().nth(1).as_deref() == Some("--prologue") {
        return emotion::run(Studio::new(config)?.as_ref());
    }
    if std::env::args().nth(1).as_deref() == Some("--leads") {
        return leads::run(
            Studio::new(config)?.as_ref(),
            std::env::args().nth(2).as_deref().unwrap_or("scan"),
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
