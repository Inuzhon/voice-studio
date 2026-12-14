//! Offline paired voice experiment. No writes to the catalogue, takes or game.
use crate::{asr, audio, delivery, similarity};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

mod native;
pub(super) use native::run as compare_native;
mod report;
type Groups = BTreeMap<String, Vec<f32>>;
pub(super) const MODES: [&str; 4] = ["vox/line", "vox/fixed", "zonos/line", "zonos/fixed"];
const ALL: [&str; 6] = [
    MODES[0],
    MODES[1],
    MODES[2],
    MODES[3],
    "qwen/fixed",
    "qwen/line",
];
#[derive(Clone, Debug)]
struct Line {
    actor: String,
    id: String,
    text: String,
    path: PathBuf,
}
fn load(dir: &Path, file: &str) -> Result<Vec<Line>> {
    let content = fs::read_to_string(dir.join("sources").join(file))?;
    let mut lines = content.trim_start_matches('\u{feff}').lines();
    ensure!(
        lines.next() == Some("actor\tid\ttext\twav"),
        "Проверь поля {file}"
    );
    lines
        .filter(|s| !s.trim().is_empty())
        .map(|s| {
            let p: Vec<_> = s.split('\t').collect();
            ensure!(
                p.len() == 4
                    && p[1].len() == 24
                    && p[1].bytes().all(|c| c.is_ascii_hexdigit())
                    && !p[0].is_empty()
                    && !p[2].is_empty(),
                "Проверь строку {s}"
            );
            Ok(Line {
                actor: p[0].into(),
                id: p[1].into(),
                text: p[2].into(),
                path: p[3].into(),
            })
        })
        .collect()
}
fn unit(mut v: Vec<f32>) -> Result<Vec<f32>> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    ensure!(norm.is_finite() && norm > 1e-6, "Пустой голос");
    v.iter_mut().for_each(|x| *x /= norm);
    Ok(v)
}
fn centroid(samples: &[Vec<f32>]) -> Result<Vec<f32>> {
    ensure!(samples.len() >= 2, "Нужны два независимых образца");
    let mut v = vec![0.; samples[0].len()];
    for s in samples {
        ensure!(s.len() == v.len(), "Неверный размер");
        for (x, y) in v.iter_mut().zip(unit(s.to_vec())?) {
            *x += y;
        }
    }
    unit(v)
}
fn atomic(file: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut temp = tempfile::NamedTempFile::new_in(file.parent().unwrap())?;
    temp.write_all(bytes)?;
    temp.persist(file)?;
    Ok(())
}
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Measurement {
    key: String,
    ms: usize,
    active: usize,
    vector: Vec<f32>,
    heard: String,
    pair: f64,
    other: Option<f64>,
    fit: Option<Fit>,
    reason: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Fit {
    heard: String,
    pair: f64,
    ratio: f64,
    timing: f64,
    contour: Option<f64>,
    dynamics: Option<f64>,
    hz: Option<u16>,
    orig_hz: Option<u16>,
}
fn recognize(root: &Path, path: &Path, target: &str) -> Result<String> {
    match asr::transcribe(&root.join("gigaam"), path, target) {
        Ok(t) => Ok(t.text),
        Err(e) if e.to_string().contains("не обнаружил речь") => Ok(String::new()),
        Err(e) => Err(e),
    }
}
fn measure(root: &Path, dir: &Path, line: &Line, mode: &str, raw: &Path) -> Result<Measurement> {
    let out = dir.join("metrics").join(mode).join(&line.id);
    fs::create_dir_all(&out)?;
    let dest = out.join("result.json");
    let mut hash = blake3::Hasher::new();
    hash.update(b"compare1")
        .update(line.text.as_bytes())
        .update(&fs::read(raw)?)
        .update(&fs::read(&line.path)?);
    let key = hash.finalize().to_hex().to_string();
    if let Ok(data) = fs::read(&dest)
        && let Ok(m) = serde_json::from_slice::<Measurement>(&data)
        && m.key == key
        && (m.other.is_some() || m.vector.is_empty())
        && (m.fit.is_none() || out.join("ready.wav").is_file())
    {
        return Ok(m);
    }
    let temp = tempfile::tempdir_in(&out)?;
    let file = temp.path().join("normalized.wav");
    let pcm = audio::convert(raw, &file, "anull")?;
    if similarity::active(&pcm).is_err() || audio::measure(&pcm).peak < -50. {
        let result = Measurement {
            key,
            ms: pcm.len() / 48,
            active: 0,
            vector: vec![],
            heard: String::new(),
            pair: 0.,
            other: None,
            fit: None,
            reason: Some("Обрыв, тишина или длительность вне 0,25–30 с".into()),
        };
        atomic(&dest, &serde_json::to_vec(&result)?)?;
        return Ok(result);
    }
    let (vector, active, _) = similarity::embedding(root, &file)?;
    let matched = similarity::compare(root, &line.path, &file)?;
    let heard = recognize(root, &file, &line.text)?;
    let mut result = Measurement {
        key,
        ms: pcm.len() / 48,
        active,
        vector,
        heard,
        pair: matched.cosine,
        other: matched.second,
        fit: None,
        reason: None,
    };
    match audio::align(temp.path(), &file, &line.path, audio::Settings::default()) {
        Ok(a) => {
            let ready = temp.path().join("ready.wav");
            let perf = delivery::compare(&line.path, &ready)?;
            if similarity::active(&audio::read(&ready)?).is_err() {
                result.reason = Some("Мало звука после подгонки".into());
                atomic(&dest, &serde_json::to_vec(&result)?)?;
                return Ok(result);
            }
            let (v, _, _) = similarity::embedding(root, &ready)?;
            let (o, _, _) = similarity::embedding(root, &line.path)?;
            result.fit = Some(Fit {
                heard: recognize(root, &ready, &line.text)?,
                pair: similarity::cosine(&o, &v)?,
                ratio: a.ratio,
                timing: perf.timing,
                contour: perf.contour,
                dynamics: perf.dynamics,
                hz: perf.take.median_hz,
                orig_hz: perf.original.median_hz,
            });
            atomic(&out.join("ready.wav"), &fs::read(ready)?)?;
        }
        Err(e) => result.reason = Some(e.to_string()),
    }
    atomic(&dest, &serde_json::to_vec(&result)?)?;
    Ok(result)
}
#[derive(Clone, Serialize, Debug)]
struct Row {
    actor: String,
    id: String,
    mode: String,
    text: String,
    heard: String,
    ms: usize,
    active: usize,
    words: usize,
    errors: usize,
    pair: f64,
    other: Option<f64>,
    profile: f64,
    margin: f64,
    rival: String,
    fit: Option<Fit>,
    fit_ok: bool,
    reason: Option<String>,
    #[serde(skip)]
    vector: Vec<f32>,
}
fn row(line: &Line, mode: &str, m: Measurement, groups: &Groups) -> Result<Row> {
    let expected = asr::words(&line.text);
    let errors = delivery::edits(&expected, &asr::words(&m.heard));
    let score = if m.vector.is_empty() {
        0.
    } else {
        similarity::cosine(&m.vector, &groups[&line.actor])?
    };
    let mut rivals = vec![];
    for (name, other) in groups {
        if *name != line.actor {
            rivals.push((
                name,
                if m.vector.is_empty() {
                    0.
                } else {
                    similarity::cosine(&m.vector, other)?
                },
            ));
        }
    }
    let (rival, next) = rivals
        .into_iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .context("Нужны разные голоса")?;
    let fit_ok = m
        .fit
        .as_ref()
        .is_some_and(|f| asr::words(&f.heard) == expected);
    Ok(Row {
        actor: line.actor.clone(),
        id: line.id.clone(),
        mode: mode.into(),
        text: line.text.clone(),
        heard: m.heard,
        ms: m.ms,
        active: m.active,
        words: expected.len(),
        errors,
        pair: m.pair,
        other: m.other,
        profile: score,
        margin: score - next,
        rival: if m.vector.is_empty() {
            String::new()
        } else {
            rival.clone()
        },
        fit: m.fit,
        fit_ok,
        reason: m.reason,
        vector: m.vector,
    })
}
fn prepare(root: &Path, dir: &Path, lines: &[Line], refs: &[Line]) -> Result<(Groups, Vec<Row>)> {
    let mut ids = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut samples: BTreeMap<String, Vec<Vec<f32>>> = BTreeMap::new();
    for line in refs.iter().chain(lines) {
        ensure!(ids.insert(line.id.clone()), "Повтор id {}", line.id);
        let hash = blake3::hash(&fs::read(&line.path)?);
        ensure!(
            seen.insert(hash.to_hex().to_string()),
            "Повтор исходной записи {}",
            line.id
        );
    }
    for line in refs {
        let (v, _, _) = similarity::embedding(root, &line.path)?;
        samples.entry(line.actor.clone()).or_default().push(v);
    }
    let mut groups = Groups::new();
    for (actor, entries) in samples {
        // The first sample is supplied to TTS, so it is not used to assess that voice.
        groups.insert(actor, centroid(&entries[1..])?);
    }
    ensure!(groups.len() >= 2, "Для сравнения нужны два голоса");
    let mut rows = vec![];
    let originals = dir.join("original");
    fs::create_dir_all(&originals)?;
    for line in lines {
        ensure!(
            groups.contains_key(&line.actor),
            "Нет образцов для {}",
            line.actor
        );
        let (vector, active, _) = similarity::embedding(root, &line.path)?;
        similarity::warm_original(root, &line.path)?;
        let pcm = audio::read(&line.path)?;
        let dest = originals.join(format!("{}.wav", line.id));
        if !dest.exists() || fs::read(&dest)? != fs::read(&line.path)? {
            atomic(&dest, &fs::read(&line.path)?)?;
        }
        let m = Measurement {
            key: String::new(),
            ms: pcm.len() / 48,
            active,
            vector,
            heard: line.text.clone(),
            pair: 1.,
            other: None,
            fit: None,
            reason: None,
        };
        let r = row(line, "original", m, &groups)?;
        if r.margin <= 0. {
            eprintln!(
                "Проверь исходник {} {} → {} ({:.2})",
                line.actor, line.id, r.rival, r.margin
            )
        }
        rows.push(r);
    }
    Ok((groups, rows))
}
pub(super) fn run(root: &Path, watch: bool) -> Result<()> {
    experiment(root, watch, false)
}
pub(super) fn experiment(root: &Path, watch: bool, qwen: bool) -> Result<()> {
    let modes: &[&str] = if !qwen {
        &MODES
    } else if std::env::args().any(|a| a == "--fixed") {
        &ALL[..5]
    } else {
        &ALL
    };
    let dir = root.join("cast100");
    ensure!(
        dir.canonicalize()?.starts_with(root.canonicalize()?),
        "Проверь путь выборки"
    );
    let mut lines = load(&dir, "test.tsv")?;
    let mut indexes = BTreeMap::<String, usize>::new();
    lines.sort_by_cached_key(|line| {
        let next = indexes.entry(line.actor.clone()).or_default();
        *next += 1;
        (*next, line.actor.clone())
    });
    let refs = load(&dir, "refs.tsv")?;
    ensure!(
        !lines.is_empty() && lines.len() <= 5000,
        "Некорректный объём выборки"
    );
    let (groups, mut rows) = prepare(root, &dir, &lines, &refs)?;
    let mut seen = BTreeSet::new();
    let total = lines.len() * modes.len();
    let save =
        |rows: &[Row]| report::publish(&dir, rows, modes, if qwen { Some("qwen") } else { None });
    let mut rounds = 0;
    loop {
        let mut changed = false;
        for l in &lines {
            for &mode in modes {
                let file = dir.join(mode).join(format!("{}.wav", l.id));
                if seen.contains(&file) || !file.is_file() {
                    continue;
                }
                let m = measure(root, &dir, l, mode, &file).and_then(|m| row(l, mode, m, &groups));
                match m {
                    Ok(r) => {
                        seen.insert(file);
                        println!(
                            "{}/{} {} {} {} · голос {:.1} · ошибок {}",
                            seen.len(),
                            total,
                            mode,
                            l.actor,
                            l.id,
                            100. * r.profile,
                            r.errors
                        );
                        rows.push(r);
                        changed = true;
                        if !qwen && seen.len().is_multiple_of(25) {
                            save(&rows)?;
                        }
                    }
                    Err(e) => eprintln!("{mode} {} {e:#}", l.id),
                }
            }
        }
        if changed || rounds == 0 {
            save(&rows)?;
        }
        if !watch || seen.len() == total || dir.join("stop-analysis").exists() {
            break;
        }
        rounds += 1;
        ensure!(
            rounds <= 3600,
            "Долгое ожидание, обработано {} из {total}",
            seen.len()
        );
        std::thread::sleep(Duration::from_secs(3));
    }
    println!("Готово {} из {total}", seen.len());
    ensure!(
        seen.len() == total,
        "Неполная выборка. Проверь WAV и сообщения обработки"
    );
    Ok(())
}
pub fn audio_path(st: &crate::studio::Studio, id: &str, mode: &str, fit: bool) -> Result<PathBuf> {
    st.catalog.get(id)?;
    ensure!(
        ALL.contains(&mode) || mode == "original",
        "Выбери вариант сравнения"
    );
    let dir = st.config.root.join("cast100");
    let path = if fit && mode != "original" {
        dir.join("metrics").join(mode).join(id).join("ready.wav")
    } else {
        dir.join(mode).join(format!("{id}.wav"))
    };
    ensure!(
        path.canonicalize()?.starts_with(dir.canonicalize()?)
            && path.metadata()?.len() < 64 * 1024 * 1024,
        "Недоступная запись"
    );
    Ok(path)
}
pub fn prepared(
    st: &crate::studio::Studio,
    id: &str,
    mode: &str,
) -> Result<(String, String, PathBuf)> {
    ensure!(ALL.contains(&mode), "Нет такого варианта синтеза");
    let raw = audio_path(st, id, mode, false)?;
    let dir = st.config.root.join("cast100");
    let l = load(&dir, "test.tsv")?
        .into_iter()
        .find(|l| l.id == id)
        .context("Нет реплики в выборке")?;
    audio_path(st, id, mode, true).context("Нужна запись, проверенная после подгонки")?;
    let name = if mode.starts_with("vox/") {
        "VoxCPM2"
    } else if mode.starts_with("qwen/") {
        "Qwen3-TTS 0.6B"
    } else {
        "ZONOS3-Mini"
    };
    let kind = if mode.ends_with("/line") {
        "реплика"
    } else {
        "образец"
    };
    Ok((format!("{name} · {kind}"), l.text, raw))
}
pub(super) fn continuation(root: &Path) -> Result<()> {
    let dir = root.join("cast100");
    ensure!(
        dir.canonicalize()?.starts_with(root.canonicalize()?),
        "Проверь каталог сравнения"
    );
    let refs = load(&dir, "refs.tsv")?;
    let lines = load(&dir, "test.tsv")?;
    let mut count = BTreeMap::<String, usize>::new();
    let subset: Vec<_> = lines
        .into_iter()
        .filter(|l| {
            let i = count.entry(l.actor.clone()).or_default();
            *i += 1;
            (18..=20).contains(i)
        })
        .collect();
    ensure!(subset.len() == 15, "Проверь план эксперимента");
    let (groups, mut rows) = prepare(root, &dir, &subset, &refs)?;
    let modes = ["vox/line", "vox/fixed", "vox-ru/line", "vox-ru/fixed"];
    for l in &subset {
        for mode in modes {
            let path = dir.join(mode).join(format!("{}.wav", l.id));
            let m = measure(root, &dir, l, mode, &path)?;
            let r = row(l, mode, m, &groups)?;
            println!("{} {mode} {} · ошибок {}", l.actor, l.id, r.errors);
            rows.push(r)
        }
    }
    report::publish(&dir, &rows, &modes, Some("continuation"))
}
