use super::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use voice_analysis::similarity::{DIMENSIONS, cosine, embedding};
fn read(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn median(scores: &mut [f64]) -> f64 {
    scores.sort_by(f64::total_cmp);
    (scores[scores.len() / 2] + scores[(scores.len() - 1) / 2]) / 2.
}
/// Score previously unheard sentences against each actor's enrollment centroid.
/// Do not count the phrases used to build the sample, including their translations.
pub(super) fn check(cfg: &Config, name: &str, limit: usize) -> Result<()> {
    ensure!((1..=200).contains(&limit));
    let dir = cfg.root.join("acting").join(name);
    let list = read(&dir.join("plan.json"))?;
    let jobs = list.as_array().context("Нет плана")?;
    let mut profiles = BTreeMap::new();
    let mut used = HashSet::new();
    for job in jobs {
        let role = crate::arg(job, "role")?;
        ensure!(valid_role(role) && job["profile"] == format!("chase:{role}"));
        if profiles.contains_key(role) {
            continue;
        }
        let src = cfg.root.join("chase/jobs").join(role);
        let sample = read(&src.join("selection.json"))?;
        let receipt = read(&src.join("voice.json"))?;
        ensure!(receipt["hash"] == sample["hash"] && receipt["id"] == job["voice"]);
        let ext = if dispatch(crate::arg(&sample, "source")?) {
            "radio.wav"
        } else {
            "wav"
        };
        let mut center = vec![0f32; DIMENSIONS];
        for line in sample["rows"].as_array().context("Нет слепков")? {
            let id = crate::arg(line, "id")?;
            ensure!(voice_live::hex(id, 24));
            used.insert(id.to_string());
            let (vec, _, _) = embedding(&cfg.root, &src.join(format!("wav/{id}.{ext}")))?;
            let norm = vec.iter().map(|x| x * x).sum::<f32>().sqrt();
            ensure!(norm > 0.);
            for (dst, v) in center.iter_mut().zip(vec) {
                *dst += v / norm
            }
        }
        profiles.insert(role, center);
    }
    let mut result = vec![];
    for (&role, center) in &profiles {
        let mut baseline = vec![];
        let mut dubbed = vec![];
        let mut wins = 0;
        for job in jobs.iter().filter(|j| j["role"] == role) {
            let id = crate::arg(job, "id")?;
            ensure!(voice_live::hex(id, 24));
            let path = dir.join(format!("metrics/police-{id}.json"));
            if used.contains(id) || !path.try_exists()? {
                continue;
            }
            let m = read(&path)?;
            if m["ms"].as_u64().unwrap_or(0) < 1900
                || m["words"].as_f64().unwrap_or(0.) < 80.
                || m["tempo"].as_f64().unwrap_or(2.) > 1.25
            {
                continue;
            }
            let mut wav = dir.join(format!("listen/{id}.wav"));
            ensure!(blake3::hash(&fs::read(&wav)?).to_hex().as_str() == m["hash"]);
            let tmp = tempfile::tempdir_in(&dir)?;
            let ext = if m["radio32"] == true {
                let p = tmp.path().join("normal.wav");
                audio::convert(&wav, &p, "asetrate=32000,aresample=48000")?;
                wav = p;
                "radio.wav"
            } else {
                "wav"
            };
            let orig = cfg.root.join(format!("chase/jobs/{role}/wav/{id}.{ext}"));
            let (a, _, _) = embedding(&cfg.root, &orig)?;
            let (b, _, _) = embedding(&cfg.root, &wav)?;
            let score = cosine(center, &b)?;
            let reference = cosine(center, &a)?;
            let mut best = score;
            let mut closest = role;
            for (&other, v) in &profiles {
                let sim = cosine(v, &b)?;
                if sim > best {
                    best = sim;
                    closest = other
                }
            }
            if closest == role {
                wins += 1
            }
            let pitch = voice_analysis::delivery::compare_raw(&orig, &wav)?;
            result.push(json!({"role":role,"id":id,"original":reference,"dub":score,"closest":closest,"text":job["text"],"hz":[pitch.original.median_hz,pitch.take.median_hz]}));
            baseline.push(reference);
            dubbed.push(score);
            if dubbed.len() == limit {
                break;
            }
        }
        if !dubbed.is_empty() {
            let rank = if profiles.len() > 1 {
                format!("{wins}/{}", dubbed.len())
            } else {
                format!("{} фраз", dubbed.len())
            };
            println!(
                "{role} · {rank} · оригинал {:.3} · дубль {:.3}",
                median(&mut baseline),
                median(&mut dubbed)
            )
        }
    }
    ensure!(!result.is_empty(), "Нет сведённых реплик для сравнения");
    voice_live::atomic(
        &dir.join("voice-check.json"),
        &serde_json::to_vec_pretty(&result)?,
        true,
    )
}
