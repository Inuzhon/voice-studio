//! Resolve the actual published take, not the most recent draft. Scene channels
//! are slices of a longer source file and must match its packet clock.
use super::*;
use crate::catalog::Draft;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct Source {
    pub label: String,
    pub text: String,
    pub speaker: String,
    pub kind: String,
    pub speed: f64,
    pub neighbours: Vec<Value>,
    wav: Option<PathBuf>,
    scene: Option<(PathBuf, usize)>,
    matched: bool,
}

impl Source {
    pub fn original(&self, st: &Studio, r: &Route) -> Result<Vec<i16>> {
        let n = r.samples as usize;
        let pcm = if let Some((stem, first)) = &self.scene {
            let index: Value = serde_json::from_slice(&voice_live::bounded(
                &stem.with_extension("json"),
                32 << 20,
            )?)?;
            let packets = index["packets"].as_array().context("Нет индекса сцены")?;
            ensure!(
                *first < packets.len() && index["packets"][*first]["hash"] == r.packets[0].hash,
                "Канал не совпадает"
            );
            let skip = index["skip"].as_u64().context("Нет смещения сцены")? as usize;
            ensure!(skip <= 5760);
            let start = (first * 960).saturating_sub(skip);
            let mut reader = hound::WavReader::open(stem.with_extension("wav"))?;
            let spec = reader.spec();
            ensure!(spec.channels == 1 && spec.bits_per_sample == 16 && spec.sample_rate == 48000);
            ensure!(start + n <= reader.duration() as usize);
            reader.seek(start as u32)?;
            reader
                .samples::<i16>()
                .take(n)
                .collect::<Result<Vec<_>, _>>()?
        } else if let Some(path) = &self.wav {
            audio::read(path)?
        } else {
            audio::read(&st.original(&r.id)?)?
        };
        ensure!(pcm.len() == n, "Длина оригинала изменилась");
        Ok(pcm)
    }

    fn set(&mut self, v: &Value, speed: &str) {
        self.text = v["text"].as_str().unwrap_or(&self.text).to_owned();
        self.speaker = v["voice"]
            .as_str()
            .or(v["role"].as_str())
            .unwrap_or_default()
            .into();
        self.speed = v[speed].as_f64().unwrap_or(1.).max(1.);
        self.matched = true;
    }
}

fn sequence(label: &str) -> Option<(&str, u32)> {
    let (parent, ordinal) = label.rsplit_once('_')?;
    if parent.is_empty() || ordinal.is_empty() || !ordinal.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((parent, ordinal.parse().ok()?))
}

fn data(file: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&voice_live::bounded(
        file,
        64 << 20,
    )?)?)
}

pub(super) fn resolve(
    st: &Studio,
    table: &Table,
    list: &[(&Route, usize)],
) -> Result<HashMap<String, Source>> {
    let root = &st.config.root;
    let mut map = HashMap::new();
    let published: HashMap<_, _> = table
        .entries
        .iter()
        .filter_map(|r| Some((r.id.as_str(), r.take.as_deref()?)))
        .collect();
    for (r, _) in list {
        let mut s = Source {
            speed: 1.,
            kind: "catalog".into(),
            label: r.id.clone(),
            ..Source::default()
        };
        if let Ok(line) = st.catalog.get(&r.id) {
            s.label = line.label.clone();
            s.text = Draft::new(line).text;
        }
        map.insert(r.id.clone(), s);
    }
    let acting = root.join("acting");
    if acting.is_dir() {
        let mut packs = fs::read_dir(&acting)?.collect::<Result<Vec<_>, _>>()?;
        packs.sort_by_key(|e| e.file_name());
        for sub in packs {
            let pack = sub.path().join("pack");
            let report = pack.join("report.json");
            if !report.is_file() {
                continue;
            }
            let Ok(file) = data(&report) else { continue };
            for v in file["lines"].as_array().into_iter().flatten() {
                let Some(id) = v["id"].as_str() else { continue };
                let Some(s) = map.get_mut(id) else { continue };
                let file = pack.join(format!("originals/{id}.wav"));
                if file.is_file() {
                    s.wav = Some(file)
                }
                if s.matched {
                    continue;
                }
                s.label = v["label"].as_str().unwrap_or(&s.label).to_owned();
                if let Some(kind @ ("story" | "radio" | "patrol" | "command")) = v["kind"].as_str()
                {
                    s.kind = kind.into();
                }
                if v["hash"] == published[id] {
                    s.set(v, "tempo");
                }
            }
        }
        // A follow-up actor pass can have a different tempo and script.
        for sub in fs::read_dir(&acting)? {
            let checks = sub?.path().join("checks");
            if !checks.is_dir() {
                continue;
            }
            for file in fs::read_dir(&checks)? {
                let file = file?.path();
                let Some(s) = file
                    .file_stem()
                    .and_then(|v| v.to_str())
                    .and_then(|id| map.get_mut(id))
                else {
                    continue;
                };
                if let Ok(v) = data(&file)
                    && let Some(id) = v["id"].as_str()
                    && file.file_stem().and_then(|v| v.to_str()) == Some(id)
                    && v["hash"] == published[id]
                {
                    s.set(&v, "speed");
                }
            }
        }
    }
    let pilot = root.join("prologue/pilot.json");
    if pilot.is_file() {
        let pilot = data(&pilot)?;
        for v in pilot.as_array().into_iter().flatten() {
            if let Some(id) = v["id"].as_str()
                && let Some(s) = map.get_mut(id)
                && v["live"] == published[id]
            {
                s.set(v, "ratio");
            }
        }
    }
    let opening = root.join("opening/active.json");
    if opening.is_file() {
        let valid = regex::Regex::new(r"^([a-z0-9_]+)/([0-9A-F]{8})/([0-9]+)$")?;
        let scenes = data(&opening)?;
        for v in scenes.as_array().into_iter().flatten() {
            let Some(id) = v["id"].as_str() else { continue };
            let Some(s) = map.get_mut(id) else { continue };
            let label = v["label"].as_str().context("Нет метки сцены")?;
            let Some(m) = valid.captures(label) else {
                continue;
            };
            let first = v["first"].as_u64().context("Нет начала сцены")?;
            ensure!(first <= 1_000_000);
            s.label = label.into();
            s.kind = "scene".into();
            if v["hash"] == published[id] {
                s.set(v, "speed");
            }
            s.scene = Some((
                root.join("opening/source").join(&m[1]).join(&m[2]),
                first as usize,
            ));
        }
    }
    // A neighbouring variant is a hint, not a claim about exact story order.
    let groups: HashSet<_> = map
        .values()
        .filter_map(|s| sequence(&s.label).map(|p| p.0.to_owned()))
        .collect();
    let mut by_number = HashMap::<(&str, u32), Vec<_>>::new();
    for line in &st.catalog.rows {
        if let Some(key) = sequence(&line.label)
            && groups.contains(key.0)
        {
            by_number.entry(key).or_default().push(line);
        }
    }
    let gallery = {
        let project = st.project.lock().unwrap();
        st.speakers.lock().unwrap().view(&project)
    };
    for (id, s) in &mut map {
        if s.speaker.is_empty()
            && let Some(speaker) = gallery.labels.get(id)
        {
            s.speaker = speaker.name.clone();
        }
        if let Some((parent, n)) = sequence(&s.label) {
            for k in [n.checked_sub(1), n.checked_add(1)].into_iter().flatten() {
                for row in by_number.get(&(parent, k)).into_iter().flatten().take(3) {
                    s.neighbours.push(json!({"label":row.label,"id":row.id,"dubbed":published.contains_key(row.id.as_str())}));
                }
            }
        }
    }
    Ok(map)
}
#[cfg(test)]
mod tests {
    #[test]
    fn only_a_numeric_suffix_can_have_immediate_neighbours() {
        assert_eq!(super::sequence("X_3A_01"), Some(("X_3A", 1)));
        assert!(super::sequence("X_VO").is_none());
        assert!(super::sequence("X_01_D").is_none());
    }
}
