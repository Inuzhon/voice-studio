//! Bring a third-party RPF voice pack into the project as marked takes.
//!
//! A pack is a drop-in `Game` folder with patched copies of `audio.rpf` and
//! `pack/story000/story000.rpf`. Every catalogued stream has to be compared
//! with the original container before it is imported: a patched container may
//! keep some English streams untouched. Imported takes are selected only when
//! the line has no take of our own, so a later package build keeps our dubs
//! ahead of the foreign pack. The `imported` marker on each take is what a
//! regeneration pass filters on.
mod bank;
mod compare;
mod project;
#[cfg(test)]
mod tests;

use bank::{extract, files, lookup, single};
use compare::process_container;
use project::{apply_pending, can_add};
#[cfg(test)]
use {compare::same_audio, project::take_path};

use crate::catalog::{self, Draft, Entry, Imported, Take};
use crate::studio::Studio;
use anyhow::{Context, Result, bail, ensure};
use opus_index::awc;
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use voice_core::audio;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CORRELATION: f64 = 0.90;
const BATCH_CONTAINERS: usize = 32;

#[derive(Default)]
struct Options {
    input: PathBuf,
    apply: bool,
    chapter: Option<u8>,
    bank: Option<String>,
    container: Option<String>,
    limit: usize,
    workers: usize,
    include_existing: bool,
    keep_temp: bool,
    label: Option<String>,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let input = args
            .first()
            .filter(|s| !s.starts_with("--"))
            .context("Укажи папку Game из чужого пака")?;
        let mut options = Self {
            input: PathBuf::from(input),
            workers: 4,
            ..Default::default()
        };
        let mut rest = args[1..].iter();
        while let Some(arg) = rest.next() {
            let mut value = |name: &str| -> Result<String> {
                rest.next()
                    .cloned()
                    .with_context(|| format!("После {name} нужно значение"))
            };
            match arg.as_str() {
                "--apply" => options.apply = true,
                "--chapter" => {
                    let n = value("--chapter")?.parse()?;
                    ensure!((1..=5).contains(&n), "Глава должна быть от 1 до 5");
                    options.chapter = Some(n)
                }
                "--bank" => options.bank = Some(value("--bank")?),
                "--container" => options.container = Some(value("--container")?),
                "--limit" => {
                    options.limit = value("--limit")?.parse()?;
                    ensure!(options.limit > 0, "Лимит должен быть положительным")
                }
                "--workers" => {
                    options.workers = value("--workers")?.parse()?;
                    ensure!((1..=16).contains(&options.workers), "Работников от 1 до 16")
                }
                "--include-existing" => options.include_existing = true,
                "--keep-temp" => options.keep_temp = true,
                "--name" => options.label = Some(value("--name")?),
                "--help" | "-h" => bail!(
                    "voice-studio --import-foreign <папка Game> [--apply] [--chapter N]\n\
                     [--bank <часть пути>] [--container <часть имени>] [--limit N]\n\
                     [--workers N] [--include-existing] [--keep-temp] [--name <метка>]"
                ),
                other => bail!("Неизвестный аргумент {other}"),
            }
        }
        for filter in [&options.bank, &options.container].into_iter().flatten() {
            ensure!(
                !filter.trim().is_empty() && !filter.starts_with("--"),
                "Пустой фильтр"
            );
        }
        ensure!(
            options.label.as_deref().is_none_or(|s| !s.trim().is_empty()
                && !s.starts_with("--")
                && s.len() <= 240
                && !s.chars().any(char::is_control)),
            "Проверь метку пака"
        );
        Ok(options)
    }
}

#[derive(Clone)]
struct RowInfo {
    id: String,
    label: String,
    samples: u32,
    archive: String,
    container_key: String,
    stream: String,
    selector: String,
    selector_a: String,
    selector_b: String,
    bank: String,
    draft: Draft,
    published: bool,
}

struct Pending {
    row: RowInfo,
    take_id: String,
    ready: PathBuf,
    index: PathBuf,
    metrics: audio::Metrics,
}

#[derive(Default, Serialize)]
struct Stats {
    lines: usize,
    containers: usize,
    changed_containers: usize,
    imported: usize,
    unchanged: usize,
    silent: usize,
    failed: usize,
    missing: usize,
    selected: usize,
    skipped: usize,
}

#[derive(Default)]
struct Outcome {
    changed: usize,
    unchanged: usize,
    silent: usize,
    failed: usize,
    pending: Vec<Pending>,
    errors: Vec<String>,
}

#[derive(Serialize)]
struct Report {
    pack: String,
    root: String,
    mode: &'static str,
    started: u64,
    finished: u64,
    imported: usize,
    selected: usize,
    skipped: usize,
    archives: BTreeMap<String, Stats>,
    error_count: usize,
    errors: Vec<String>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn label(root: &Path, explicit: Option<&str>) -> String {
    explicit.map(str::to_owned).unwrap_or_else(|| {
        let name = root
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or("импорт");
        if name.eq_ignore_ascii_case("game") {
            root.parent()
                .and_then(Path::file_name)
                .and_then(|v| v.to_str())
                .unwrap_or(name)
                .to_owned()
        } else {
            name.to_owned()
        }
    })
}

fn root(input: &Path) -> Result<PathBuf> {
    let input = if input.is_file() {
        input.parent().context("Нет папки пака")?
    } else {
        input
    };
    let candidates = [input.to_owned(), input.join("Game")];
    for dir in candidates {
        if dir.join("audio.rpf").is_file() || dir.join("pack/story000/story000.rpf").is_file() {
            return Ok(dir.canonicalize()?);
        }
    }
    bail!(
        "В {} нет audio.rpf или pack/story000/story000.rpf",
        input.display()
    )
}

fn check_archive(path: &Path, original: &Path) -> Result<()> {
    let mut input = File::open(path).with_context(|| format!("Нет архива {}", path.display()))?;
    let mut reference =
        File::open(original).with_context(|| format!("Нет оригинала {}", original.display()))?;
    let mut header = [0; 64];
    input
        .read_exact(&mut header[..4])
        .context("Обрезан заголовок RPF9")?;
    ensure!(
        header[..4] != [0; 4],
        "Вместо заголовка RPF нули. Дождись окончания загрузки {}",
        path.display()
    );
    ensure!(
        &header[..4] == b"9FPR",
        "Неизвестный формат архива {}",
        path.display()
    );
    input.read_exact(&mut header[4..])?;
    let mut expected = [0; 64];
    reference.read_exact(&mut expected)?;
    ensure!(
        input.metadata()?.len() == reference.metadata()?.len() && header == expected,
        "Размер или заголовок {} отличается от оригинала. Нужен патч той же сборки.",
        path.display()
    );
    Ok(())
}

fn protected(entry: Option<&Entry>, published: bool) -> bool {
    published || entry.is_some_and(|e| e.selected.is_some() || !e.takes.is_empty())
}
fn eligible(
    row: &crate::catalog::Line,
    project: &catalog::Project,
    published: &HashSet<String>,
    options: &Options,
) -> bool {
    if row.status != "single" || row.samples == 0 {
        return false;
    }
    if let Some(chapter) = options.chapter
        && row.story.is_none_or(|s| s.chapter != chapter)
    {
        return false;
    }
    if options
        .bank
        .as_deref()
        .is_some_and(|text| !row.bank.contains(text))
        || options.container.as_deref().is_some_and(|text| {
            let key = text.trim_start_matches("hash_").trim_end_matches(".awc");
            !row.container.contains(text)
                && !(matches!(key.len(), 16 | 18)
                    && row
                        .selector
                        .split_once('/')
                        .is_some_and(|(_, id)| id == key || id.strip_prefix("0x") == Some(key)))
        })
    {
        return false;
    }
    let entry = project.get(&row.id);
    !entry.is_some_and(|e| e.hidden)
        && (options.include_existing || !protected(entry, published.contains(&row.id)))
}
fn rows(
    st: &Studio,
    project: &catalog::Project,
    published: &HashSet<String>,
    options: &Options,
) -> Result<Vec<RowInfo>> {
    let mut result = Vec::new();
    let has_audio = options.input.join("audio.rpf").is_file();
    let has_story = options.input.join("pack/story000/story000.rpf").is_file();
    for row in &st.catalog.rows {
        if (row.archive == "audio.rpf" && !has_audio)
            || (row.archive == "pack/story000/story000.rpf" && !has_story)
        {
            continue;
        }
        if !eligible(row, project, published, options) {
            continue;
        }
        row.clip()?
            .validate()
            .with_context(|| format!("Проверь реплику {}", row.label))?;
        ensure!(
            row.samples <= voice_live::MAX_SAMPLES,
            "Слишком длинная реплика {}",
            row.label
        );
        let (a, b) = row.selector.split_once('/').context("Неверный селектор")?;
        let container_key = if row.container.is_empty() {
            format!("hash_{}", b[2..].to_ascii_lowercase())
        } else {
            container_key(&row.container).to_ascii_lowercase()
        };
        result.push(RowInfo {
            id: row.id.clone(),
            label: row.label.clone(),
            samples: row.samples,
            archive: row.archive.clone(),
            container_key,
            stream: row.stream.clone(),
            selector: row.selector.clone(),
            selector_a: a.to_owned(),
            selector_b: b.to_owned(),
            bank: row.bank.clone(),
            draft: Draft::new(row),
            published: published.contains(&row.id),
        });
        if options.limit > 0 && result.len() >= options.limit {
            break;
        }
    }
    Ok(result)
}

struct Job {
    rows: Vec<RowInfo>,
    stage: bool,
    original: PathBuf,
    foreign: PathBuf,
    ready: PathBuf,
}

/// The catalog stores `name.awc`; OpenRage writes the file without the suffix.
fn container_key(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .and_then(|v| v.to_str())
        .unwrap_or(name)
        .to_owned()
}

fn progress(done: usize, total: usize, imported: usize, unchanged: usize, failed: usize) {
    println!(
        "  {done}/{total} контейнеров · кандидатов {imported} · без изменений {unchanged} · ошибки {failed}"
    );
}

struct Group<'a> {
    archive: &'a str,
    selector: &'a str,
    rows: &'a [RowInfo],
    revision: &'a str,
}

fn run_group(
    st: &Studio,
    options: &Options,
    pack: &str,
    group: Group<'_>,
    stats: &mut Stats,
    errors: &mut Vec<String>,
) -> Result<()> {
    let archive = group.archive;
    let selector = group.selector;
    let rows = group.rows;
    let original_archive = st.config.tools.game.join(archive);
    let foreign_archive = options.input.join(archive);
    check_archive(&foreign_archive, &original_archive)?;
    let modified = foreign_archive.metadata()?.modified()?;
    let cli = &st.config.tools.cli;
    let game = &st.config.tools.game;
    let imports = st.config.root.join("imports");
    fs::create_dir_all(&imports)?;
    ensure!(
        fs2::available_space(&imports)? > 8_000_000_000,
        "Осталось меньше 8 ГБ. Освободи место и повтори."
    );
    let scratch = tempfile::tempdir_in(imports)?;
    let original_dir = scratch.path().join("original");
    let foreign_dir = scratch.path().join("foreign");
    let ready = scratch.path().join("ready");
    fs::create_dir_all(&ready)?;
    let group_label = rows
        .first()
        .map(|r| r.bank.as_str())
        .filter(|v| !v.is_empty())
        .unwrap_or(selector);
    println!("{} · {} · реплик {}", archive, group_label, rows.len());
    let started = Instant::now();

    let mut jobs = Vec::new();
    let mut by_container: BTreeMap<String, Vec<RowInfo>> = BTreeMap::new();
    for row in rows {
        by_container
            .entry(row.selector_b.clone())
            .or_default()
            .push(row.clone());
    }
    stats.containers += by_container.len();

    if by_container.len() > BATCH_CONTAINERS {
        extract(cli, &foreign_archive, &foreign_dir, selector, None, game)
            .with_context(|| format!("Чужой пак: {group_label}"))?;
        extract(cli, &original_archive, &original_dir, selector, None, game)?;
        let foreign = files(&foreign_dir)?;
        let original = files(&original_dir)?;
        for (container, rows) in by_container {
            let row = &rows[0];
            match (lookup(&foreign, row), lookup(&original, row)) {
                (Some(f), Some(o)) => jobs.push(Job {
                    rows,
                    stage: options.apply || options.keep_temp,
                    original: o.clone(),
                    foreign: f.clone(),
                    ready: ready.clone(),
                }),
                _ => {
                    stats.missing += rows.len();
                    errors.push(format!(
                        "{container}: контейнер не найден в паке или оригинале"
                    ));
                }
            }
        }
    } else {
        for (container, rows) in by_container {
            // Jobs start only after extraction. Keep each selector's pair alive.
            let original = original_dir.join(&container);
            let foreign = foreign_dir.join(&container);
            extract(
                cli,
                &foreign_archive,
                &foreign,
                selector,
                Some(&container),
                game,
            )
            .with_context(|| format!("Чужой пак: {container}"))?;
            extract(
                cli,
                &original_archive,
                &original,
                selector,
                Some(&container),
                game,
            )?;
            jobs.push(Job {
                rows,
                stage: options.apply || options.keep_temp,
                original: single(&original)?,
                foreign: single(&foreign)?,
                ready: ready.clone(),
            });
        }
    }
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let imported = AtomicUsize::new(0);
    let unchanged = AtomicUsize::new(0);
    let failed = AtomicUsize::new(0);
    let outcomes = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..options.workers.min(jobs.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(index) else {
                        break;
                    };
                    let outcome = process_container(job);
                    let count = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if let Ok(value) = &outcome {
                        imported.fetch_add(value.pending.len(), Ordering::Relaxed);
                        unchanged.fetch_add(value.unchanged, Ordering::Relaxed);
                        failed.fetch_add(value.failed + value.silent, Ordering::Relaxed);
                    } else {
                        failed.fetch_add(job.rows.len(), Ordering::Relaxed);
                    }
                    if count.is_multiple_of(100) || count == jobs.len() {
                        progress(
                            count,
                            jobs.len(),
                            imported.load(Ordering::Relaxed),
                            unchanged.load(Ordering::Relaxed),
                            failed.load(Ordering::Relaxed),
                        );
                    }
                    outcomes.lock().unwrap().push((index, outcome));
                }
            });
        }
    });
    let mut pending = Vec::new();
    let mut outcomes = outcomes.into_inner().unwrap();
    outcomes.sort_unstable_by_key(|(index, _)| *index);
    for (i, outcome) in outcomes {
        match outcome {
            Ok(value) => {
                stats.changed_containers += usize::from(value.changed > 0);
                stats.unchanged += value.unchanged;
                stats.silent += value.silent;
                stats.failed += value.failed;
                pending.extend(value.pending);
                errors.extend(value.errors);
            }
            Err(error) => {
                stats.failed += jobs[i].rows.len();
                errors.push(format!(
                    "{group_label} {}: {error:#}",
                    jobs[i].rows[0].selector_b
                ));
            }
        }
    }
    ensure!(
        foreign_archive.metadata()?.modified()? == modified,
        "Архив изменился во время проверки"
    );
    let mut project = st.project.lock().unwrap();
    let candidates = pending.len();
    pending.retain(|p| can_add(project.get(&p.row.id), p, options));
    stats.skipped += candidates - pending.len();
    if options.apply {
        ensure!(
            errors.is_empty(),
            "В банке есть ошибки. Новые дубли этого банка не записаны"
        );
        ensure!(
            voice_live::Table::load(&st.config.root.join("live"))?.1 == group.revision,
            "Пакет в игре изменился во время импорта"
        );
        let needed: u64 = pending
            .iter()
            .map(|p| u64::from(p.row.samples) * 4 + 4096)
            .sum();
        ensure!(
            fs2::available_space(scratch.path())? > needed + 512 * 1024 * 1024,
            "Мало места для новых дублей"
        );
        apply_pending(&st.config.root, &mut project, &pending, pack, stats)?;
    } else {
        stats.selected += pending
            .iter()
            .filter(|p| !protected(project.get(&p.row.id), p.row.published))
            .count();
        stats.imported += pending.len();
    }
    println!(
        "  готово · {:.1} мин · найдено {}",
        started.elapsed().as_secs_f64() / 60.,
        pending.len()
    );
    if options.keep_temp {
        println!("  временные файлы: {}", scratch.keep().display());
    }
    Ok(())
}

pub fn run(config: catalog::Config, args: &[String]) -> Result<()> {
    let mut options = Options::parse(args)?;
    options.input = root(&options.input)?;
    let pack = label(&options.input, options.label.as_deref());
    // Take the same lock as the editor *before* reading any project shards.
    let _writer = if options.apply {
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(config.root.join("studio.lock"))?;
        lock.try_lock()
            .context("Проект занят. Закрой студию перед --apply")?;
        Some(lock)
    } else {
        None
    };
    let st = Studio::for_cli(config)?;
    let mut report = Report {
        pack,
        root: options.input.display().to_string(),
        mode: if options.apply { "apply" } else { "scan" },
        started: now(),
        finished: 0,
        imported: 0,
        selected: 0,
        skipped: 0,
        archives: BTreeMap::new(),
        error_count: 0,
        errors: Vec::new(),
    };
    println!(
        "Пак {} · {} · режим {}",
        report.pack, report.root, report.mode
    );
    if let Err(error) = process(&st, &options, &mut report) {
        report.errors.push(format!("{error:#}"));
    }
    for stats in report.archives.values() {
        report.imported += stats.imported;
        report.selected += stats.selected;
        report.skipped += stats.skipped;
    }
    report.finished = now();
    report.error_count = report.errors.len();
    report.errors.truncate(500);
    let path = st.config.root.join("imports/foreign-last.json");
    voice_live::atomic(&path, &serde_json::to_vec_pretty(&report)?, true)?;
    println!(
        "{} · дублей {} · в пакет {} · пропущено {} · ошибок {}",
        if options.apply {
            "Записано"
        } else {
            "Проверка"
        },
        report.imported,
        report.selected,
        report.skipped,
        report.error_count
    );
    println!("Отчёт {}", path.display());
    if let Some(first) = report.errors.first() {
        bail!("Неполный импорт. {first}");
    }
    if !options.apply && report.imported != 0 {
        println!("Для записи в проект повтори команду с --apply.");
    }
    Ok(())
}

fn process(st: &Studio, options: &Options, report: &mut Report) -> Result<()> {
    // library::refresh copies published WAVs into the editor. A scan must never do that.
    let (book, revision) = voice_live::Table::load(&st.config.root.join("live"))?;
    let published = book
        .entries
        .into_iter()
        .filter(|r| r.take.is_some())
        .map(|r| r.id)
        .collect();
    let selected = rows(st, &st.project.lock().unwrap(), &published, options)?;
    println!("Реплик в выборке {}", selected.len());
    let mut by_archive: BTreeMap<String, BTreeMap<String, Vec<RowInfo>>> = BTreeMap::new();
    for row in selected {
        by_archive
            .entry(row.archive.clone())
            .or_default()
            .entry(row.selector_a.clone())
            .or_default()
            .push(row);
    }
    // A partially downloaded second archive must not leave the first one applied.
    for archive in by_archive.keys() {
        let input = options.input.join(archive);
        if let Err(error) = check_archive(&input, &st.config.tools.game.join(archive)) {
            report.errors.push(format!("{archive}: {error:#}"));
        }
    }
    if !report.errors.is_empty() {
        return Ok(());
    }
    for (archive, groups) in by_archive {
        let stats = report.archives.entry(archive.clone()).or_default();
        for (selector, rows) in groups {
            stats.lines += rows.len();
            if let Err(error) = run_group(
                st,
                options,
                &report.pack,
                Group {
                    archive: &archive,
                    selector: &selector,
                    rows: &rows,
                    revision: &revision,
                },
                stats,
                &mut report.errors,
            ) {
                let counted =
                    stats.imported + stats.skipped + stats.unchanged + stats.missing + stats.silent;
                stats.failed = stats.lines.saturating_sub(counted);
                report
                    .errors
                    .push(format!("{archive} {selector}: {error:#}"));
                if options.apply {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}
