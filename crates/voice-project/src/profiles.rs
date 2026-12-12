//! Speaker profiles are immutable snapshots. A batch that is already queued keeps
//! its reference and target even when an editor saves another version.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use voice_analysis::similarity::{self, DIMENSIONS, ENCODER};
pub mod gallery;

const MAX: usize = 24;
static SAVE: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Match {
    pub id: String,
    pub name: String,
    pub percent: f64,
    pub samples: usize,
    pub calibrated: Option<f64>,
    pub nearest: Option<String>,
    pub margin: Option<f64>,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Source {
    pub id: String,
    pub take: String,
    pub voice: String,
    pub note: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sample {
    source: Source,
    label: String,
    line: String,
    hash: String,
    ms: usize,
    vector: Vec<f64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Profile {
    id: String,
    family: String,
    revision: u32,
    encoder: String,
    name: String,
    state: String,
    emotion: String,
    samples: Vec<Sample>,
    center: Vec<f64>,
    loo: Vec<f64>,
    pinned: Option<usize>,
    chosen: usize,
}

/// Resolve the pinned recording and verify that it still matches this revision.
pub fn reference(
    root: &Path,
    key: &str,
    resolve: impl FnOnce(&Source) -> Result<PathBuf>,
) -> Result<PathBuf> {
    let p = load(root, key)?;
    let s = &p.samples[p.chosen];
    let path = resolve(&s.source)?;
    ensure!(
        blake3::hash(&fs::read(&path)?).to_hex().as_str() == s.hash,
        "Звук образца изменился. Обнови профиль"
    );
    Ok(path)
}

/// Measure the resolved source without depending on the Studio voice library.
pub fn sample(
    root: &Path,
    path: &Path,
    source: Source,
    label: String,
    line: String,
) -> Result<Sample> {
    ensure!(
        (48000..=1_440_000).contains(&hound::WavReader::open(path)?.duration()),
        "Нужен образец от 1 до 30 секунд"
    );
    let (raw, ms, hash) = similarity::embedding(root, path)?;
    let vector = unit(raw.into_iter().map(f64::from).collect())?;
    Ok(Sample {
        source,
        label,
        line,
        hash,
        ms,
        vector,
    })
}

fn norm(v: &[f64]) -> f64 {
    v.iter().map(|x| x * x).sum::<f64>().sqrt()
}
fn unit(mut v: Vec<f64>) -> Result<Vec<f64>> {
    let n = norm(&v);
    ensure!(n.is_finite() && n > 1e-8, "Не удалось выделить общий голос");
    for x in &mut v {
        *x /= n;
    }
    Ok(v)
}
fn cos(a: &[f64], b: &[f64]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(x, y)| x * y)
        .sum::<f64>()
        .clamp(-1., 1.)
}
fn pct(c: f64) -> f64 {
    (c.clamp(0., 1.) * 1000.).round() / 10.
}
fn quantile(values: &[f64], q: f64) -> f64 {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let at = (v.len() - 1) as f64 * q;
    let i = at.floor() as usize;
    v[i] + (v[at.ceil() as usize] - v[i]) * at.fract()
}

/// Geometric median of unit vectors, via regularized Weiszfeld iterations.
/// A single outlier should not move the voice as far as a simple mean would.
fn center(samples: &[Sample], omit: Option<usize>) -> Result<Vec<f64>> {
    let items: Vec<_> = samples
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != omit)
        .map(|(_, s)| s)
        .collect();
    ensure!(!items.is_empty(), "Нет независимых образцов для сравнения");
    let mut avg = vec![0.; items[0].vector.len()];
    for _ in 0..16 {
        let n2 = norm(&avg).powi(2);
        let mut next = vec![0.; avg.len()];
        let mut weight = 0.;
        for s in &items {
            let d2 = (1. + n2 - 2. * cos(&avg, &s.vector)).max(0.);
            let w = 1. / (d2 + 0.0025).sqrt();
            weight += w;
            for (dst, x) in next.iter_mut().zip(&s.vector) {
                *dst += w * x;
            }
        }
        let mut delta = 0.;
        for (x, y) in avg.iter_mut().zip(next) {
            let v = y / weight;
            delta += (*x - v).powi(2);
            *x = v;
        }
        if delta < 1e-12 {
            break;
        }
    }
    unit(avg)
}
fn leave_out(samples: &[Sample]) -> Result<Vec<f64>> {
    samples
        .iter()
        .enumerate()
        .map(|(i, s)| Ok(cos(&s.vector, &center(samples, Some(i))?)))
        .collect()
}
fn representative(samples: &[Sample], target: &[f64]) -> usize {
    let metric = |s: &Sample| cos(&s.vector, target) - 0.15 * (1. - (s.ms as f64 / 3000.).min(1.));
    (0..samples.len())
        .max_by(|&i, &j| metric(&samples[i]).total_cmp(&metric(&samples[j])))
        .unwrap_or(0)
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit())
}
fn folder(root: &Path) -> PathBuf {
    root.join("profiles")
}
fn vector_ok(v: &[f64]) -> bool {
    v.len() == DIMENSIONS && (norm(v) - 1.).abs() < 1e-5
}
fn load(root: &Path, key: &str) -> Result<Profile> {
    let id = key.strip_prefix("profile:").unwrap_or(key);
    ensure!(valid_id(id), "Неверный профиль голоса");
    let p: Profile = serde_json::from_slice(
        &fs::read(folder(root).join(format!("{id}.json"))).context("Не найден профиль")?,
    )?;
    ensure!(
        p.id == id
            && valid_id(&p.family)
            && p.encoder == ENCODER
            && (2..=MAX).contains(&p.samples.len())
            && p.chosen < p.samples.len()
            && p.loo.len() == p.samples.len()
            && vector_ok(&p.center)
            && p.samples.iter().all(|s| vector_ok(&s.vector)),
        "Профиль повреждён или создан другой моделью"
    );
    Ok(p)
}
fn latest(root: &Path) -> Result<Vec<Profile>> {
    let dir = folder(root);
    if !dir.is_dir() {
        return Ok(vec![]);
    }
    let mut by_family = BTreeMap::<String, Profile>::new();
    for file in fs::read_dir(dir)? {
        let path = file?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| valid_id(s))
        else {
            continue;
        };
        let profile = load(root, id)?;
        if by_family
            .get(&profile.family)
            .is_none_or(|old| profile.revision > old.revision)
        {
            by_family.insert(profile.family.clone(), profile);
        }
    }
    let mut all: Vec<_> = by_family.into_values().collect();
    all.sort_by_key(|p| p.name.to_lowercase());
    Ok(all)
}

#[derive(Serialize)]
struct Calibration {
    low: f64,
    median: f64,
    high: f64,
    foreign: Option<f64>,
    neighbors: usize,
    warning: Option<String>,
}

fn distinct(samples: &[Sample]) -> usize {
    samples
        .iter()
        .map(|s| &s.line)
        .collect::<HashSet<_>>()
        .len()
}
fn actor(name: &str) -> String {
    name.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('ё', "е")
}
fn rivals<'a>(p: &Profile, others: &'a [Profile]) -> Vec<&'a Profile> {
    others
        .iter()
        .filter(|b| {
            b.family != p.family
                && actor(&b.name) != actor(&p.name)
                && !b
                    .samples
                    .iter()
                    .any(|s| p.samples.iter().any(|a| a.hash == s.hash))
        })
        .collect()
}

fn calibrate(p: &Profile, rivals: &[&Profile]) -> Calibration {
    let low = quantile(&p.loo, 0.10);
    let high = quantile(&p.loo, 0.90);
    let median = quantile(&p.loo, 0.50);
    // Compare the same set of samples to the nearest competing profile.
    // Separate moods of one speaker must not count as separate identities.
    let reliable: Vec<_> = rivals
        .iter()
        .filter(|b| distinct(&b.samples) >= 3)
        .collect();
    let neighbors = reliable
        .iter()
        .map(|r| actor(&r.name))
        .collect::<HashSet<_>>()
        .len();
    let foreign = if reliable.is_empty() {
        None
    } else {
        let impostor: Vec<_> = p
            .samples
            .iter()
            .map(|s| {
                reliable
                    .iter()
                    .map(|b| cos(&s.vector, &b.center))
                    .fold(-1., f64::max)
            })
            .collect();
        Some(quantile(&impostor, 0.90).max(0.))
    };
    let mut warnings = Vec::new();
    if p.samples.len() < 5 || distinct(&p.samples) < 5 {
        warnings.push("Нужно 5 разных реплик");
    }
    if p.samples.iter().filter(|s| s.ms >= 1000).count() < 3 {
        warnings.push("Мало длинных образцов");
    }
    if neighbors < 2 {
        warnings.push("Нужны два других голоса с тремя разными репликами каждый");
    }
    if foreign.is_some_and(|f| low - f < 0.05) {
        warnings.push("Диапазоны близки или перекрываются");
    }
    Calibration {
        low: pct(low),
        median: pct(median),
        high: pct(high),
        foreign: foreign.map(pct),
        neighbors,
        warning: (!warnings.is_empty()).then(|| warnings.join(" · ")),
    }
}

fn score(p: &Profile, all: &[Profile], vector: &[f64], hash: &str, ms: usize) -> Result<Match> {
    let leave = p.samples.iter().position(|s| s.hash == hash);
    let held;
    let target = if leave.is_some() {
        held = center(&p.samples, leave)?;
        &held
    } else {
        &p.center
    };
    let others: Vec<_> = rivals(p, all)
        .into_iter()
        .filter(|b| !b.samples.iter().any(|s| s.hash == hash))
        .collect();
    let cal = calibrate(p, &others);
    let raw = cos(vector, target);
    let nearest = others
        .iter()
        .map(|b| (cos(vector, &b.center), &b.name))
        .max_by(|a, b| a.0.total_cmp(&b.0));
    let mut warning = cal.warning;
    if leave.is_some() {
        warning = Some("Это образец профиля, он исключён из сравнения".into());
    } else if ms < 1000 {
        warning = Some("Меньше секунды активного звука".into());
    }
    let percent = pct(raw);
    let calibrated = cal
        .foreign
        .filter(|&f| warning.is_none() && cal.median > f)
        .map(|f| pct((percent - f) / (cal.median - f)));
    Ok(Match {
        id: p.id.clone(),
        name: p.name.clone(),
        percent,
        samples: p.samples.len() - usize::from(leave.is_some()),
        calibrated,
        nearest: nearest.map(|(_, name)| name.clone()),
        margin: nearest.map(|(v, _)| ((raw - v) * 1000.).round() / 10.),
        warning,
    })
}

/// Compare against a pinned revision while using the latest competing voices.
/// Fast comparison to the exact synthesis profile, without recalibrating the roster.
pub fn center_similarity(root: &Path, voice: &str, wav: &Path) -> Result<f64> {
    let p = load(root, voice)?;
    let (v, _, hash) = similarity::embedding(root, wav)?;
    let vector = unit(v.into_iter().map(f64::from).collect())?;
    let target = match p.samples.iter().position(|s| s.hash == hash) {
        Some(i) => center(&p.samples, Some(i))?,
        None => p.center,
    };
    Ok(pct(cos(&vector, &target)))
}
pub fn assess(root: &Path, voice: &str, wav: &Path) -> Result<Match> {
    let key = voice
        .strip_prefix("profile:")
        .context("Не выбран профиль")?;
    let p = load(root, key)?;
    let (v, ms, hash) = similarity::embedding(root, wav)?;
    let vector = unit(v.into_iter().map(f64::from).collect())?;
    score(&p, &latest(root)?, &vector, &hash, ms)
}

pub fn public_sample(s: &Sample) -> Value {
    json!({"label":s.label,"source":s.source,"hash":s.hash,"ms":s.ms,"line":s.line})
}
fn view(p: &Profile, all: &[Profile]) -> Value {
    let others = rivals(p, all);
    let cal = calibrate(p, &others);
    let mut near = others
        .iter()
        .map(|v| (&v.name, pct(cos(&p.center, &v.center))))
        .collect::<Vec<_>>();
    near.sort_by(|a, b| b.1.total_cmp(&a.1));
    near.truncate(3);
    json!({"id":p.id,"name":p.name,"state":p.state,"emotion":p.emotion,
        "revision":p.revision,"samples":p.samples.iter().map(public_sample).collect::<Vec<_>>(),
        "pinned":p.pinned,"chosen":p.chosen,"loo":p.loo.iter().copied().map(pct).collect::<Vec<_>>(),
        "calibration":cal,"nearest":near})
}

pub fn list(root: &Path) -> Result<Value> {
    let all = latest(root)?;
    Ok(Value::Array(all.iter().map(|p| view(p, &all)).collect()))
}

#[derive(Deserialize)]
pub struct Edit {
    #[serde(default)]
    id: String,
    name: String,
    state: String,
    emotion: String,
    sources: Vec<Source>,
    pinned: Option<usize>,
}
/// Resolve sources before taking the write lock, then reject outdated revisions.
pub fn save(
    root: &Path,
    edit: Edit,
    mut collect: impl FnMut(Source) -> Result<Sample>,
) -> Result<Value> {
    let name = edit.name.trim();
    ensure!(
        !name.is_empty() && name.chars().count() <= 72,
        "Укажи имя до 72 символов"
    );
    ensure!(
        edit.state.chars().count() <= 48 && edit.emotion.chars().count() <= 48,
        "Сократи описание"
    );
    ensure!(
        (2..=MAX).contains(&edit.sources.len()),
        "Нужно от 2 до {MAX} образцов"
    );
    ensure!(
        edit.pinned.is_none_or(|i| i < edit.sources.len()),
        "Выбери образец для синтеза"
    );
    let mut samples = Vec::new();
    let mut hashes = HashSet::new();
    for (i, s) in edit.sources.into_iter().enumerate() {
        let sample = collect(s).with_context(|| format!("Запись {}", i + 1))?;
        ensure!(vector_ok(&sample.vector), "Неверный слепок голоса");
        ensure!(
            hashes.insert(sample.hash.clone()),
            "Один WAV добавлен больше одного раза"
        );
        samples.push(sample);
    }
    let center = center(&samples, None)?;
    let loo = leave_out(&samples)?;
    let chosen = edit
        .pinned
        .unwrap_or_else(|| representative(&samples, &center));
    let _guard = SAVE.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = latest(root)?;
    let id = format!("{:032x}", rand::random::<u128>());
    let (family, revision) = if edit.id.is_empty() {
        (id.clone(), 1)
    } else {
        let old = all
            .iter()
            .find(|p| p.id == edit.id)
            .context("Профиль уже изменён. Открой его заново")?;
        (
            old.family.clone(),
            old.revision
                .checked_add(1)
                .context("Слишком много версий")?,
        )
    };
    let p = Profile {
        id,
        family,
        revision,
        encoder: ENCODER.into(),
        name: name.into(),
        state: edit.state.trim().into(),
        emotion: edit.emotion.trim().into(),
        samples,
        center,
        loo,
        pinned: edit.pinned,
        chosen,
    };
    let dir = folder(root);
    fs::create_dir_all(&dir)?;
    let file = tempfile::NamedTempFile::new_in(&dir)?;
    serde_json::to_writer(file.as_file(), &p)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(dir.join(format!("{}.json", p.id)))?;
    all.retain(|v| v.family != p.family);
    Ok(view(&p, &all))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(name: &str, axis: usize, count: usize) -> Profile {
        let mut v = vec![0.; DIMENSIONS];
        v[axis] = 1.;
        let samples = (0..count)
            .map(|i| Sample {
                source: Source::default(),
                label: String::new(),
                line: format!("{i}"),
                hash: format!("{name}{i}"),
                vector: v.clone(),
                ms: 1500,
            })
            .collect::<Vec<_>>();
        Profile {
            id: name.into(),
            family: name.into(),
            revision: 1,
            encoder: ENCODER.into(),
            name: name.into(),
            state: String::new(),
            emotion: String::new(),
            center: v,
            loo: leave_out(&samples).unwrap(),
            samples,
            pinned: None,
            chosen: 0,
        }
    }

    #[test]
    fn profile_files_require_current_encoder_and_complete_vectors() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let mut p = example("A", 0, 3);
        p.id = "ab".repeat(16);
        p.family = p.id.clone();
        fs::create_dir(folder(root))?;
        let path = folder(root).join(format!("{}.json", p.id));
        fs::write(&path, serde_json::to_vec(&p)?)?;
        let key = format!("profile:{}", p.id);
        assert_eq!(load(root, &key)?.name, "A");
        p.encoder = "other".into();
        fs::write(&path, serde_json::to_vec(&p)?)?;
        assert!(load(root, &key).is_err());
        p.encoder = ENCODER.into();
        p.samples[0].vector.pop();
        fs::write(&path, serde_json::to_vec(&p)?)?;
        assert!(load(root, &key).is_err());
        Ok(())
    }

    #[test]
    fn outlier_and_self_match_do_not_inflate_similarity() -> Result<()> {
        let mut p = example("A", 0, 5);
        p.samples[0].vector.swap(0, 1);
        p.center = center(&p.samples, None)?;
        p.loo = leave_out(&p.samples)?;
        assert!(p.center[0] > 0.999 && p.loo[0] < 0.001);
        assert_ne!(representative(&p.samples, &p.center), 0);
        let held = score(&p, &[], &p.samples[0].vector, &p.samples[0].hash, 1400)?;
        assert_eq!(held.samples, 4);
        assert_eq!(held.percent, 0.);
        assert!(held.calibrated.is_none());
        Ok(())
    }

    #[test]
    fn calibration_needs_independent_examples_and_clear_separation() -> Result<()> {
        let p = example("A", 0, 5);
        let b = example("B", 1, 3);
        let mut c = example("C", 2, 3);
        let v = unit(vec![0.6, 0.0, 0.0, 0.8])?;
        assert!(
            score(&p, std::slice::from_ref(&b), &v, "new", 1200)?
                .calibrated
                .is_none()
        );
        c.samples[0].line = c.samples[1].line.clone();
        assert!(calibrate(&p, &[&b, &c]).warning.is_some());
        c.samples[0].line = "0".into();
        let voices = [b, c];
        let m = score(&p, &voices, &v, "new", 1200)?;
        assert_eq!(m.calibrated, Some(60.));
        assert!(score(&p, &voices, &v, "new", 850)?.calibrated.is_none());
        let other = score(&p, &voices, &voices[1].center, "new", 1200)?;
        assert_eq!(other.nearest.as_deref(), Some("C"));
        assert_eq!(other.margin, Some(-100.));
        assert!(
            calibrate(&p, &[&voices[0], &example("D", 0, 4)])
                .warning
                .is_some()
        );
        let mut shared = example("D", 0, 4);
        shared.samples[0].hash = p.samples[0].hash.clone();
        assert!(rivals(&p, &[shared, example(" a ", 0, 4)]).is_empty());
        Ok(())
    }
}
