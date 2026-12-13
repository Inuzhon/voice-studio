//! The in-game table is independent of pack approvals. Bring published
//! standalone audio into the editor without re-synthesising it or restoring trash.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};
use voice_core::audio;
use voice_project::catalog::Take;

#[derive(Default)]
pub struct Library {
    pub lines: BTreeMap<String, String>,
    scenes: Vec<Value>,
    errors: usize,
}
impl Library {
    pub fn summary(&self) -> Value {
        json!({"lines":self.lines.len(),"scenes":self.scenes.len(),"errors":self.errors})
    }
    pub fn scenes(&self) -> Value {
        json!(self.scenes)
    }
}

fn copy_take(
    st: &impl Host,
    route: &Route,
    hash: &str,
    metadata: Option<&Value>,
) -> Result<String> {
    let id = &route.id;
    let row = st.catalog().get(id)?;
    ensure!(row.samples == route.samples && hex(hash, 64));
    let take_id = hash[..32].to_owned();
    let previous = st
        .project()
        .lock()
        .unwrap()
        .get(id)
        .cloned()
        .unwrap_or_default();
    // A discarded take is never resurrected. An ordinary editor publish is recognised too.
    for t in previous.takes.iter().chain(&previous.trash) {
        if t.id == take_id {
            return Ok(take_id);
        }
        if let Ok(path) = st.take_path(id, &t.id, false)
            && let Ok(bytes) = wav(&path, route.samples)
            && blake3::hash(&bytes).to_string() == hash
        {
            return Ok(t.id.clone());
        }
    }
    let source = st.root().join("live/takes").join(format!("{hash}.wav"));
    let bytes = bounded(&source, MAX_SAMPLES as u64 * 2 + 44)?;
    ensure!(blake3::hash(&bytes).to_string() == hash);
    let pcm = audio::read(&source)?;
    ensure!(pcm.len() == route.samples as usize);
    let mut draft = Draft::new(row);
    if let Some(meta) = metadata.filter(|v| v["live"] == hash) {
        if let Some(text) = meta["text"].as_str() {
            draft.text = text.into()
        }
        if let Some(role) = meta["role"].as_str() {
            draft.actor = match role {
                "lucia" => "Люсия",
                "jason" => "Джейсон",
                other => other,
            }
            .into();
        }
        draft.style = meta["tag"].as_str().unwrap_or_default().into();
    }
    draft.check()?;
    // The exported PCM is the source for this copy. Raw TTS and live files stay immutable.
    for raw in [false, true] {
        let path = st.take_path(id, &take_id, raw)?;
        if path.try_exists()? {
            ensure!(bounded(&path, bytes.len() as u64)? == bytes)
        } else {
            atomic(&path, &bytes, false)?;
        }
    }
    let created = source
        .metadata()?
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let take = Take {
        imported: None,
        id: take_id.clone(),
        source: "Из игры · опубликованный WAV".into(),
        draft,
        metrics: audio::measure(&pcm),
        created,
        raw_ms: route.samples as u64 / 48,
        ratio: 1.,
        gain: 0.,
        offset: 0,
        reference: String::new(),
        montage: None,
        profile: None,
        delivery: None,
        series: None,
        similarity: None,
        transcript: None,
    };
    st.update(id, |e| {
        if !e.takes.iter().chain(&e.trash).any(|t| t.id == take_id) {
            e.takes.insert(0, take);
        }
        Ok(())
    })?;
    Ok(take_id)
}

fn load(st: &impl Host) -> Result<Library> {
    let dir = st.root();
    let (book, _) = Table::load(&dir.join("live"))?;
    let mut library = Library::default();
    let mut meta = published_solo(st).unwrap_or_default();
    if let Ok(data) = bounded(&dir.join("prologue/pilot.json"), TABLE_BYTES)
        && let Ok(items) = serde_json::from_slice::<Vec<Value>>(&data)
    {
        for row in items {
            if let Some(id) = row["id"].as_str() {
                meta.entry(id.to_owned()).or_insert(row);
            }
        }
    }
    let mut scenes = BTreeMap::new();
    for route in &book.entries {
        let Some(hash) = route.take.as_deref() else {
            continue;
        };
        if route.scene_track() {
            scenes.insert(route.id.as_str(), hash);
            continue;
        }
        match copy_take(st, route, hash, meta.get(&route.id)) {
            Ok(take) => {
                library.lines.insert(route.id.clone(), take);
            }
            Err(err) => {
                library.errors += 1;
                eprintln!("Дубль {}: {err}", route.id);
            }
        }
    }
    if !scenes.is_empty()
        && let Ok(bytes) = bounded(&dir.join("opening/active.json"), 16 << 20)
        && let Ok(active) = serde_json::from_slice::<Vec<Value>>(&bytes)
        && !active.is_empty()
        && active.iter().all(|v| {
            v["id"]
                .as_str()
                .and_then(|id| scenes.get(id))
                .is_some_and(|h| v["hash"] == *h)
        })
        && let Ok(data) = bounded(&dir.join("opening/mix.json"), 16 << 20)
        && let Ok(mix) = serde_json::from_slice::<Vec<Value>>(&data)
    {
        library.scenes = mix
            .into_iter()
            .filter(|v| {
                v["id"].as_str().is_some_and(|s| hex(s, 24))
                    && matches!(
                        v["bank"].as_str(),
                        Some("intro" | "cafe" | "fail" | "back" | "ext" | "interview")
                    )
            })
            .collect();
    }
    Ok(library)
}

pub fn clip(st: &impl Host, id: &str) -> Result<Vec<u8>> {
    ensure!(
        hex(id, 24)
            && st
                .library()
                .lock()
                .unwrap()
                .scenes
                .iter()
                .any(|v| v["id"] == id)
    );
    bounded(
        &st.root().join("opening/clips").join(format!("{id}.wav")),
        4 << 20,
    )
}

fn stamp(st: &impl Host) -> Option<SystemTime> {
    st.root()
        .join("live/current.json")
        .metadata()
        .ok()?
        .modified()
        .ok()
}

pub fn observe(st: &std::sync::Arc<impl Host>) -> Result<()> {
    let mut before = stamp(st.as_ref());
    if before.is_some() {
        refresh(st.as_ref())
    }
    let weak = std::sync::Arc::downgrade(st);
    std::thread::Builder::new()
        .name("voice-library".into())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let Some(st) = weak.upgrade() else { break };
                let now = stamp(st.as_ref());
                if now != before {
                    refresh(st.as_ref());
                    before = now;
                }
            }
        })?;
    Ok(())
}
pub fn refresh(st: &impl Host) {
    match load(st) {
        Ok(lib) => *st.library().lock().unwrap() = lib,
        Err(e) => eprintln!("Не удалось прочитать публикацию: {e}"),
    }
}
pub fn published_solo(st: &impl Host) -> Result<BTreeMap<String, Value>> {
    let dir = st.root().join("opening");
    let table = dir.join("published.json");
    if !table.is_file() {
        return Ok(BTreeMap::new());
    }
    let digest = blake3::hash(&bounded(&table, TABLE_BYTES)?);
    let path = dir.join(format!("solo-{digest}.json"));
    if !path.is_file() {
        return Ok(BTreeMap::new());
    }
    Ok(serde_json::from_slice(&bounded(&path, 16 << 20)?)?)
}
