//! The game owns the JSONL segments. Studio keeps per-line totals in memory,
//! reads appended bytes on demand and never holds the relay lock during I/O.
use super::*;
mod batch;
mod published;
pub use batch::Originals;
use std::{cmp::Reverse, collections::HashMap, time::SystemTime};
use voice_project::misses::{Journal, Totals};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
}

fn stamp(path: &Path) -> Result<Option<Stamp>> {
    match fs::metadata(path) {
        Ok(meta) => Ok(Some(Stamp {
            len: meta.len(),
            modified: meta.modified()?,
            created: meta.created().ok(),
        })),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[derive(Default)]
pub(super) struct Coverage {
    stamps: Option<(Stamp, Stamp)>,
    summary: Value,
}

#[derive(Deserialize, Serialize)]
struct Report {
    version: u32,
    hash: String,
    covered: u32,
    eligible: u32,
    anchors: u32,
}

// Only report disk coverage if the report and the 48-byte index header
// agree. Full payload validation belongs to the game and index builder.
fn read_report(dir: &Path, binary: Stamp) -> Result<Value> {
    let report: Report = serde_json::from_slice(&bounded(&dir.join("global-v1.json"), 32 << 20)?)?;
    let mut header = [0; 48];
    fs::File::open(dir.join("global-v1.bin"))?.read_exact(&mut header)?;
    ensure!(
        report.version == 1
            && (1..=report.eligible).contains(&report.covered)
            && (report.covered..=report.covered.saturating_mul(4)).contains(&report.anchors)
            && binary.len == 48 + u64::from(report.anchors) * 32
            && &header[..8] == b"VSGLOB01"
            && header[8..12] == report.covered.to_le_bytes()
            && header[12..16] == report.anchors.to_le_bytes()
            && &header[16..] == blake3::Hash::from_hex(&report.hash)?.as_bytes()
    );
    Ok(json!(report))
}

pub(super) fn coverage(st: &impl Host, dir: &Path) -> Value {
    let binary = stamp(&dir.join("global-v1.bin"));
    let report = stamp(&dir.join("global-v1.json"));
    let stamps = match (binary, report) {
        (Ok(None), Ok(None)) => return Value::Null,
        (Ok(Some(index)), Ok(Some(report))) => (index, report),
        _ => return json!({"error":true}),
    };
    let coverage = st.heard().lock().unwrap().coverage.clone();
    let mut coverage = coverage.lock().unwrap();
    if coverage.stamps != Some(stamps) {
        coverage.summary = read_report(dir, stamps.0).unwrap_or_else(|_| json!({"error":true}));
        coverage.stamps = Some(stamps);
    }
    coverage.summary.clone()
}

// Tiny change hint for liveStatus, including sessions without a relay.
pub(super) fn revision(dir: &Path) -> String {
    let mut revision = String::new();
    for file in [
        "missing.jsonl",
        "missing.1.jsonl",
        "current.json",
        "missing-archive",
        "picks.json",
    ] {
        if let Ok(Some(s)) = stamp(&dir.join(file)) {
            let time = s
                .modified
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default();
            revision.push_str(&format!("{}-{}", time.as_nanos(), s.len));
        }
        revision.push('/');
    }
    revision
}

#[derive(Default)]
pub(super) struct Cache {
    picks: BTreeMap<String, String>,
    recognizing: HashSet<String>,
    picks_stamp: Option<Stamp>,
    discovery: String,
    generation: u64,
    journal: Journal,
    releases: published::Releases,
    table_stamp: Option<Stamp>,
    active: HashSet<String>,
    scene_stamp: Option<Stamp>,
    scenes: HashMap<String, (String, String)>,
    scene_error: bool,
}

impl Cache {
    fn load_scenes(&mut self, root: &Path) {
        let path = root.join("opening/active.json");
        let Ok(s) = stamp(&path) else {
            self.scene_error = true;
            self.scene_stamp = None;
            self.scenes.clear();
            return;
        };
        if self.scene_stamp == s && (s.is_some() || !self.scene_error) {
            return;
        }
        self.scene_stamp = s;
        self.scenes.clear();
        self.scene_error = false;
        if s.is_some() {
            match bounded(&path, 16 << 20)
                .and_then(|bytes| Ok(serde_json::from_slice::<Vec<SceneLine>>(&bytes)?))
            {
                Ok(lines) => self
                    .scenes
                    .extend(lines.into_iter().map(|l| (l.id, (l.label, l.text)))),
                Err(_) => self.scene_error = true,
            }
        }
    }

    fn refresh(&mut self, dir: &Path) -> Result<()> {
        self.journal.refresh(dir)?;
        let path = dir.join("picks.json");
        let stamp_picks = stamp(&path)?;
        if self.picks_stamp != stamp_picks {
            self.picks = if stamp_picks.is_some() {
                serde_json::from_slice(&bounded(&path, 16 << 20)?)?
            } else {
                BTreeMap::new()
            };
            self.picks_stamp = stamp_picks;
        }
        let s = stamp(&dir.join("current.json"))?;
        if self.table_stamp != s {
            self.active = Table::load(dir)?
                .0
                .entries
                .into_iter()
                .filter(|r| r.take.is_some())
                .map(|r| r.id)
                .collect();
            self.table_stamp = s;
        }
        Ok(())
    }

    // Both discovery and direct page requests may be first to see new hits.
    // Count the union so hiding an already published line never subtracts it twice.
    fn sync_waiting(&self, st: &impl Host) -> std::sync::Arc<HashSet<String>> {
        let hidden = st.heard().lock().unwrap().hidden.clone();
        let rows = &self.journal.merged.all.rows;
        let excluded = self
            .active
            .union(&hidden)
            .filter(|id| rows.contains_key(*id))
            .count();
        st.heard().lock().unwrap().waiting = rows.len() - excluded;
        hidden
    }

    fn page(&mut self, catalog: &Catalog, hidden: &HashSet<String>, v: &Value) -> Result<Value> {
        let key = v["build"].as_str().unwrap_or_default();
        let check = v["checkBuild"].as_str().unwrap_or_default();
        ensure!(key.len() <= 64 && check.len() <= 64, "Неверная сборка");
        let builds = &self.journal.builds;
        let build = builds.get(key);
        let empty_counts = voice_project::misses::Counts::default();
        let counts = if key.is_empty() {
            &self.journal.merged
        } else {
            build.map_or(&empty_counts, |b| &b.counts)
        };
        // History and playback can belong to different builds. An explicit
        // playback choice is exact, even if a newer live take already exists.
        // With no selection preserve the shared work queue's union with live.
        let table = if check.is_empty() { key } else { check };
        let (extra, edition_error) = match table {
            "" | "live" => (None, false),
            _ => match builds.get(table) {
                Some(b) => match self.releases.read(table, b) {
                    Ok(Some(set)) => (Some(set), false),
                    _ => (None, true),
                },
                None => (None, !check.is_empty()),
            },
        };
        let include_live = check.is_empty() || extra.is_none();
        let is_active = |id: &str| {
            (include_live && self.active.contains(id)) || extra.is_some_and(|ids| ids.contains(id))
        };
        let mut skipped = 0;
        let mut sources = Vec::new();
        for (name, b) in builds {
            let (total, last) = b.counts.all.session_stats(hidden);
            if key.is_empty() || key == name {
                skipped += b.skipped();
            }
            // A staged release can be selected before its first miss. Other
            // working packs without an index or history stay out of the list.
            if total > 0
                || b.failed
                || b.skipped() > 0
                || key == name
                || b.dir.join("global-v1.bin").is_file()
            {
                sources.push(
                    json!({"id":name,"total":total,"at_ms":last,"failed":b.failed,
                    "table":name=="live" || b.dir.join("current.json").is_file()}),
                );
            }
        }
        let mut sessions = counts
            .sessions
            .iter()
            .filter_map(|(&key, totals)| {
                let (total, last) = totals.session_stats(hidden);
                (total > 0).then_some((Reverse(last), key, total))
            })
            .collect::<Vec<_>>();
        sessions.sort_unstable();
        let sessions = sessions.into_iter().map(|(Reverse(last), (pid, session_ms), total)| {
            let sources = builds.iter().filter_map(|(name,b)|{
                ((key.is_empty() || key==name) && b.counts.sessions.get(&(pid,session_ms))
                    .is_some_and(|t|t.visible(hidden).next().is_some())).then_some(name)
            }).collect::<Vec<_>>();
            json!({"pid":pid,"session_ms":session_ms,"total":total,"at_ms":last,"builds":sources})
        }).collect::<Vec<_>>();
        let empty = Totals::default();
        let session = if v["pid"].is_null() {
            None
        } else {
            let pid = u32::try_from(v["pid"].as_u64().context("Неверный PID")?)?;
            let session = v["session_ms"].as_u64().unwrap_or_default();
            Some((pid, session))
        };
        let totals = counts.view(session).unwrap_or(&empty);
        let limit = v["limit"].as_u64().unwrap_or(100).clamp(1, 100) as usize;
        let offset = v["offset"].as_u64().unwrap_or_default() as usize;
        let search = v["search"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_lowercase()
            .replace('ё', "е");
        ensure!(search.len() <= 1024, "Слишком длинный запрос");
        let mut total = 0;
        let mut unique = 0;
        let mut remaining = 0;
        let mut selected = 0;
        let frequent = v["order"] == "frequency";
        let filter = v["group"].as_str().unwrap_or("");
        let mut rows = Vec::new();
        for (id, hits) in totals.visible(hidden) {
            unique += 1;
            total += hits.count;
            let resolved = is_active(id);
            if !resolved {
                remaining += 1;
            } else if v["unresolved"] == true {
                continue;
            }
            if !filter.is_empty() {
                let kind = group(catalog, id, &self.scenes);
                if filter != kind
                    && !(filter == "police" && matches!(kind, "patrol" | "center" | "heli"))
                {
                    continue;
                }
            }
            if !search.is_empty() && !id.contains(&search) {
                let found = if let Ok(row) = catalog.get(id) {
                    row.search.contains(&search)
                        || row
                            .original_text
                            .get()
                            .is_some_and(|s| s.to_lowercase().replace('ё', "е").contains(&search))
                } else {
                    self.scenes.get(id).is_some_and(|(label, text)| {
                        [label, text]
                            .iter()
                            .any(|s| s.to_lowercase().replace('ё', "е").contains(&search))
                    })
                };
                if !found {
                    continue;
                }
            }
            let picked = self.picks.contains_key(id);
            selected += usize::from(picked);
            if v["picked"] == true && !picked {
                continue;
            }
            rows.push((
                resolved,
                Reverse(if frequent { hits.count } else { 0 }),
                Reverse(hits.last),
                id,
                hits.count,
            ));
        }
        let matched = rows.len();
        let offset = if offset >= matched {
            matched.saturating_sub(1) / limit * limit
        } else {
            offset
        };
        // Select just this page before sorting. The default opening stays
        // linear in the number of unique misses, independent of repeat count.
        if offset > 0 {
            rows.select_nth_unstable(offset);
        }
        let page = &mut rows[offset..];
        if page.len() > limit {
            page.select_nth_unstable(limit);
        }
        let page = &mut page[..limit.min(matched - offset)];
        page.sort_unstable();
        let mut resolved = Vec::new();
        let mut items = Vec::new();
        let markup = regex::Regex::new(r"~[^~]*~")?;
        for &(active, _, Reverse(last), id, count) in page.iter() {
            if active {
                resolved.push(id);
            }
            let source_counts = builds
                .iter()
                .filter_map(|(name, b)| {
                    if !key.is_empty() && key != name {
                        return None;
                    }
                    let hit = b.counts.view(session)?.rows.get(id)?;
                    Some(json!({"id":name,"count":hit.count,"at_ms":hit.last}))
                })
                .collect::<Vec<_>>();
            let mut item = json!({"id":id,"source":"unknown","group":"unknown","at_ms":last,"count":count,
                "builds":source_counts,"pickedBy":self.picks.get(id),"inLive":self.active.contains(id),
                "inBuild":extra.is_some_and(|ids|ids.contains(id))});
            let (source, label, text) = if let Ok(row) = catalog.get(id) {
                ("catalog", &row.label, &row.ru)
            } else if let Some((label, text)) = self.scenes.get(id) {
                ("opening", label, text)
            } else {
                items.push(item);
                continue;
            };
            let text = markup
                .replace_all(text, " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let row = catalog.get(id).ok();
            item["source"] = json!(source);
            item["label"] = json!(label);
            item["text"] = json!(text);
            item["group"] = json!(group(catalog, id, &self.scenes));
            item["speaker"] = json!(row.map(|r| &r.hint));
            item["en"] = json!(row.map(|r| r.original_text.get().unwrap_or(&r.en)));
            item["playable"] = json!(row.is_some_and(|r| r.status == "single"));
            if row.is_some_and(batch::recognizable) {
                item["recognition"] = json!(if self.recognizing.contains(id) {
                    "pending"
                } else {
                    "available"
                });
            }
            items.push(item);
        }
        let mut result = json!({"items":items,"sessions":sessions,"total":total,"unique":unique,"selected":selected,"discovery":self.discovery,
            "remaining":remaining,"matched":matched,"offset":offset,"limit":limit,"resolved":resolved,
            "skipped":skipped,"sceneError":self.scene_error,"builds":sources,
            "buildError":edition_error,"buildMissing":!key.is_empty() && build.is_none(),
            "buildPublished":extra.map(HashSet::len)});
        // Off-page choices can change too (job cancellation, another editor).
        // Refresh them with the current page, never with a query per line.
        if v.get("ids").is_some() {
            let mut selection = serde_json::Map::new();
            for id in batch::ids(v)? {
                let options = if hidden.contains(id)
                    || !self.journal.merged.all.rows.contains_key(id)
                {
                    Value::Null
                } else {
                    json!({
                        "pick": !is_active(id) && !self.active.contains(id) && !self.picks.contains_key(id),
                        "recognize": !self.recognizing.contains(id) && catalog.get(id).is_ok_and(batch::recognizable)
                    })
                };
                selection.insert(id.to_owned(), options);
            }
            result["selection"] = Value::Object(selection);
        }
        Ok(result)
    }
}

fn group(catalog: &Catalog, id: &str, scenes: &HashMap<String, (String, String)>) -> &'static str {
    let Ok(r) = catalog.get(id) else {
        return if scenes.contains_key(id) {
            "scene"
        } else {
            "unknown"
        };
    };
    match r.selector.split('/').next().unwrap_or("") {
        "0xd22595cd38f2e2ed" => "center",
        "0x8d69c701181f6777" => "heli",
        "0xdba16ef85233fb29" if r.bank.starts_with("audio/sfx/chase/") => "patrol",
        "0xdba16ef85233fb29" => "ped",
        _ => "catalog",
    }
}

pub(super) fn pick(st: &impl Host, author: &Author, dir: &Path, v: &Value) -> Result<Value> {
    ensure!(author.editor(), "Только редактор может менять очередь");
    let enabled = v["picked"].as_bool().context("Укажи действие")?;
    let batch = v.get("ids").is_some();
    ensure!(
        !batch || enabled,
        "Можно только добавить подборку в озвучку"
    );
    let ids = batch::ids(v)?;
    let cache = st.heard().lock().unwrap().journal.clone();
    let mut c = cache.lock().unwrap();
    c.refresh(dir)?;
    let hidden = st.heard().lock().unwrap().hidden.clone();
    let mut next = c.picks.clone();
    let mut added = Vec::new();
    for id in ids {
        if !c.journal.merged.all.rows.contains_key(id) {
            ensure!(batch, "Пропуск не найден");
        } else if !enabled {
            next.remove(id);
        } else if hidden.contains(id) {
            ensure!(batch, "Реплика скрыта из каталога");
        } else if c.active.contains(id) {
            ensure!(batch, "Дубль уже подключён");
        } else if !next.contains_key(id) {
            next.insert(id.to_owned(), author.name.clone());
            added.push(id);
        }
    }
    let result = if batch {
        json!({"accepted":added})
    } else {
        json!(true)
    };
    if next == c.picks {
        return Ok(result);
    }
    let bytes = serde_json::to_vec(&next)?;
    ensure!(bytes.len() <= 16 << 20);
    let file = dir.join("picks.json");
    atomic(&file, &bytes, true)?;
    c.picks = next;
    c.picks_stamp = stamp(&file)?;
    c.generation += 1;
    Ok(result)
}

pub(super) fn summary(st: &impl Host, dir: &Path, v: &mut Value) {
    let cache = st.heard().lock().unwrap().journal.clone();
    let c = cache.lock().unwrap();
    v["missingRevision"] = json!(format!(
        "{}-{}-{}-{}",
        revision(dir),
        c.generation,
        c.journal.revision,
        c.journal.builds.len()
    ));
    v["publishedTotal"] = json!(c.active.len());
}

/// Called after a successful project save. Keep the game journal and editor
/// picks intact so restoring a line also restores its full history.
pub fn set_hidden(st: &impl Host, id: &str, hidden: bool) {
    let cache = st.heard().lock().unwrap().journal.clone();
    let mut c = cache.lock().unwrap();
    {
        let mut heard = st.heard().lock().unwrap();
        let ids = std::sync::Arc::make_mut(&mut heard.hidden);
        if hidden {
            ids.insert(id.to_owned());
        } else {
            ids.remove(id);
        }
    }
    c.generation += 1;
    c.sync_waiting(st);
}

/// Poll file stamps in the server even when nobody has the browser open.
/// Only hand off new IDs; reading the large map must never hold this lock.
pub fn discovery_batch(st: &impl Host, cursor: &mut (u64, usize)) -> Result<Vec<String>> {
    let cache = st.heard().lock().unwrap().journal.clone();
    let mut c = cache.lock().unwrap();
    c.refresh(&st.root().join("live"))?;
    c.sync_waiting(st);
    let list = &c.journal.firsts;
    if cursor.0 != c.journal.epoch || cursor.1 > list.len() {
        *cursor = (c.journal.epoch, 0)
    }
    let ids = list[cursor.1..]
        .iter()
        .filter(|hit| st.catalog().position(&hit.id).is_none())
        .map(|hit| hit.id.clone())
        .collect();
    cursor.1 = list.len();
    Ok(ids)
}
pub fn discovery_state(st: &impl Host, status: &str, changed: bool) {
    let cache = st.heard().lock().unwrap().journal.clone();
    let mut c = cache.lock().unwrap();
    if c.discovery != status || changed {
        c.discovery = status.into();
        c.generation += 1
    }
}

pub(super) fn add_scene(st: &impl Host, id: &str, value: &mut Value) {
    let cache = st.heard().lock().unwrap().journal.clone();
    let mut cache = cache.lock().unwrap();
    cache.load_scenes(st.root());
    if let Some((label, text)) = cache.scenes.get(id) {
        value["scene"] = json!(label);
        value["text"] = json!(text);
    }
}

pub(super) fn page(st: &impl Host, dir: &Path, v: &Value) -> Result<Value> {
    let cache = st.heard().lock().unwrap().journal.clone();
    let mut cache = cache.lock().unwrap();
    cache.refresh(dir)?;
    cache.load_scenes(st.root());
    let hidden = cache.sync_waiting(st);
    cache.page(st.catalog(), &hidden, v)
}

/// One miss per visible unresolved ID in first encounter order, including globally
/// recognized lines that have no entry in the replacement table yet.
pub fn unresolved_misses(st: &impl Host) -> Result<Vec<Miss>> {
    let cache = st.heard().lock().unwrap().journal.clone();
    let mut cache = cache.lock().unwrap();
    cache.refresh(&st.root().join("live"))?;
    let hidden = st.heard().lock().unwrap().hidden.clone();
    let mut misses = cache
        .journal
        .firsts
        .iter()
        .filter(|hit| !hidden.contains(&hit.id) && !cache.active.contains(&hit.id))
        .cloned()
        .collect::<Vec<_>>();
    drop(cache);
    misses.sort_by_key(|hit| hit.at_ms);
    Ok(misses)
}
#[cfg(test)]
mod tests;
