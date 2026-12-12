//! Repeatable, local speaker selection for the two playable roles.
use crate::{catalog::Line, similarity, studio::Studio};
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, HashSet};

const ROLES: [&str; 2] = ["Люсия", "Джейсон"];
// These lines explicitly introduce the speaker. Identity is not inferred from the suffix alone.
const SEEDS: [[&str; 5]; 2] = [
    [
        "CI_UP_BAREIN_V1_TALK_1_B_L_1",
        "CI_UP_BAREIN_V1_TALK_1_S_L_1",
        "CI_UP_PRWOR_CBDL_GRT_L_3",
        "CON_HUNT_MEET_L_2",
        "CON_KRTH_MEET_L_2",
    ],
    [
        "CI_UP_BAREIN_V1_TALK_1_B_J_1",
        "CI_UP_BAREIN_V1_TALK_1_S_J_1",
        "CI_UP_ADDTRAI_REACT_N_M_1",
        "CON_MECH_MEET_J_2",
        "CON_SHOW_DELIVER_J_2",
    ],
];
// Whole scenes are reserved for independent evaluation.
const TESTS: [&str; 6] = [
    "CSC_ECO_FRACK_INT_LI",
    "CSS_FARMCD_RETREQACPT",
    "CSS_FARMCW_GATEREPLY",
    "CSS_FARMTR_YOUOKNEW",
    "CSS_FARMTR_INTR_A_TRUB",
    "DISCOPSY_GREET_ALT_V2",
];
fn group(label: &str) -> &str {
    label
        .match_indices('_')
        .nth(1)
        .map_or(label, |(i, _)| &label[..i])
}
fn side(i: usize) -> &'static str {
    ["L", "J"][i]
}
fn row<'a>(st: &'a Studio, label: &str) -> Result<&'a Line> {
    let mut list = st
        .catalog
        .rows
        .iter()
        .filter(|x| x.status == "single" && x.label == label);
    let r = list.next().with_context(|| format!("Нет {label}"))?;
    ensure!(list.next().is_none(), "Неоднозначная метка {label}");
    Ok(r)
}
struct Sample<'a> {
    line: &'a Line,
    v: Vec<f32>,
    ms: usize,
    hash: String,
}
fn sample<'a>(st: &Studio, line: &'a Line) -> Result<Sample<'a>> {
    let path = st.original(&line.id)?;
    let (v, ms, hash) = similarity::embedding(&st.config.root, &path)?;
    Ok(Sample { line, v, ms, hash })
}
fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    (values[(values.len() - 1) / 2] + values[values.len() / 2]) * 0.5
}
fn matching(a: &Sample, b: &[Sample]) -> Result<f64> {
    let values = b
        .iter()
        .filter(|s| a.hash != s.hash)
        .map(|s| similarity::cosine(&a.v, &s.v))
        .collect::<Result<Vec<_>>>()?;
    ensure!(!values.is_empty());
    Ok(median(values))
}
fn eligible(a: &Line) -> bool {
    a.status == "single"
        && (145000..=312000).contains(&a.samples)
        && !a.en.contains('~')
        && a.en.split_whitespace().count() >= 6
}
fn candidates(st: &Studio) -> Vec<[&Line; 2]> {
    let reserved = TESTS.iter().map(|t| group(t)).collect::<HashSet<_>>();
    let mut pair = BTreeMap::new();
    for a in st.catalog.rows.iter().filter(|a| eligible(a)) {
        for (i, end) in ["_L_1", "_J_1"].iter().enumerate() {
            let Some(prefix) = a.label.strip_suffix(end) else {
                continue;
            };
            if reserved.contains(group(prefix))
                || SEEDS.iter().flatten().any(|s| s.starts_with(prefix))
            {
                continue;
            }
            pair.entry(prefix).or_insert([vec![], vec![]])[i].push(a);
        }
    }
    let mut scenes = BTreeMap::new();
    for (p, [a, b]) in pair {
        if let ([x], [y]) = (a.as_slice(), b.as_slice())
            && x.samples != y.samples
        {
            scenes
                .entry(group(p))
                .or_insert_with(Vec::new)
                .push([*x, *y]);
        }
    }
    let mut batches = Vec::new();
    for lines in scenes.values_mut() {
        lines.sort_by_key(|[x, _]| blake3::hash(x.label.as_bytes()).as_bytes()[0]);
        for (rank, p) in lines.iter().take(6).enumerate() {
            batches.push((rank, *p))
        }
    }
    batches.sort_by_key(|(rank, [x, _])| (*rank, *blake3::hash(x.label.as_bytes()).as_bytes()));
    batches.into_iter().take(108).map(|(_, p)| p).collect()
}
use crate::{audio, profiles};
use serde_json::{Value, json};
use std::{fs, path::Path};

const DIR: &str = "lead-cast";
const SLUG: [&str; 2] = ["lucia", "jason"];
fn profile(st: &Studio, role: usize, clips: &[Sample]) -> Result<Value> {
    named_profile(st, ROLES[role], clips)
}
fn named_profile(st: &Studio, actor: &str, clips: &[Sample]) -> Result<Value> {
    let name = format!("{actor} · Диалоги");
    let list = profiles::api(st, &json!({"action":"list"}))?;
    let ids = clips.iter().map(|s| s.line.id.as_str()).collect::<Vec<_>>();
    if let Some(old) = list.as_array().unwrap().iter().find(|p| p["name"] == name) {
        let prior = old["samples"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["line"].as_str().unwrap_or(""));
        ensure!(
            prior.eq(ids.iter().copied()),
            "Существующий профиль {name} имеет другой состав"
        );
        return Ok(old.clone());
    }
    let sources = clips
        .iter()
        .map(|s| json!({"id":s.line.id,"note":s.line.label}))
        .collect::<Vec<_>>();
    profiles::api(
        st,
        &json!({"action":"save","name":name,"state":"Автоотбор · проверить на слух","emotion":"Разговор","sources":sources}),
    )
}

fn write_json(path: &Path, v: &Value) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    serde_json::to_writer_pretty(&mut tmp, v)?;
    tmp.persist(path)?;
    Ok(())
}
fn montage(st: &Studio, clips: &[Sample], dest: &Path) -> Result<()> {
    let mut pcm = Vec::new();
    for s in clips {
        let wav = audio::read(&st.original(&s.line.id)?)?;
        let peak = wav
            .iter()
            .map(|x| x.unsigned_abs())
            .max()
            .context("Нет звука")?;
        let gain = (25000. / f64::from(peak)).min(3.);
        pcm.extend(wav.iter().map(|x| (f64::from(*x) * gain).round() as i16));
        pcm.extend([0; 9600]);
    }
    let tmp = tempfile::NamedTempFile::new_in(dest.parent().unwrap())?;
    audio::write(tmp.path(), &pcm)?;
    tmp.persist(dest)?;
    Ok(())
}

fn scan(st: &Studio, save: bool) -> Result<()> {
    let mut seeds = [vec![], vec![]];
    let mut tests = [vec![], vec![]];
    let mut hashes = HashSet::new();
    let mut texts = HashSet::new();
    for i in 0..2 {
        for label in SEEDS[i] {
            seeds[i].push(sample(st, row(st, label)?)?)
        }
        for prefix in TESTS {
            tests[i].push(sample(st, row(st, &format!("{prefix}_{}_1", side(i)))?)?)
        }
        for s in seeds[i].iter().chain(&tests[i]) {
            ensure!(hashes.insert(s.hash.clone()), "Дубликат {}", s.line.label);
            texts.insert(crate::asr::words(&s.line.en));
        }
    }
    let pairs = candidates(st);
    println!("{} пар", pairs.len());
    let mut choices = [vec![], vec![]];
    let mut failed = 0;
    for p in &pairs {
        for i in 0..2 {
            let s = match sample(st, p[i]) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("{} {e}", p[i].label);
                    failed += 1;
                    continue;
                }
            };
            let own = matching(&s, &seeds[i])?;
            let other = matching(&s, &seeds[1 - i])?;
            if own >= 0.43
                && own - other >= 0.25
                && s.ms >= 2400
                && s.ms * 48 * 100 >= s.line.samples as usize * 60
            {
                choices[i].push((own, s));
            }
        }
    }
    println!("Ошибки извлечения: {failed}");
    let mut manifest = Vec::new();
    let out = st.config.root.join(DIR);
    if save {
        fs::create_dir_all(&out)?
    }
    for i in 0..2 {
        let mut scenes = BTreeMap::new();
        let candidates = &mut choices[i];
        candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
        println!("{}: прошли первичный отбор {}", ROLES[i], candidates.len());
        let mut clips = std::mem::take(&mut seeds[i]);
        for (_, s) in candidates.drain(..) {
            let count = scenes.entry(group(&s.line.label)).or_insert(0);
            if *count >= 3
                || hashes.contains(&s.hash)
                || !texts.insert(crate::asr::words(&s.line.en))
            {
                continue;
            }
            *count += 1;
            hashes.insert(s.hash.clone());
            clips.push(s);
            if clips.len() >= 24 {
                break;
            }
        }
        let ms: usize = clips.iter().map(|s| s.ms).sum();
        println!(
            "{}: {} фраз, {} мс, {}",
            ROLES[i],
            clips.len(),
            ms,
            clips
                .iter()
                .map(|s| s.line.label.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        );
        if !save {
            continue;
        }
        ensure!(ms >= 60000 && clips.len() >= 15, "Мало качественной речи");
        let p = profile(st, i, &clips)?;
        let key = format!("profile:{}", p["id"].as_str().unwrap());
        montage(st, &clips, &out.join(format!("{}-reference.wav", SLUG[i])))?;
        montage(st, &tests[i], &out.join(format!("{}-test.wav", SLUG[i])))?;
        let mut metrics = Vec::new();
        for test in &tests[i] {
            let score = profiles::assess(st, &key, &st.original(&test.line.id)?)?;
            metrics.push(json!({"label":test.line.label,"id":test.line.id,"score":score.percent}));
        }
        let baseline = median(
            metrics
                .iter()
                .map(|s| s["score"].as_f64().unwrap())
                .collect(),
        );
        println!(
            "{}: контроль {:.1}, калибровка {}",
            ROLES[i], baseline, p["calibration"]
        );
        manifest.push(json!({"profile":key,"name":p["name"],"samples":p["samples"],"calibration":p["calibration"],"active_ms":ms,"baseline":baseline,"tests":metrics}));
    }
    if save {
        write_json(&out.join("profiles.json"), &json!(manifest))?
    }
    Ok(())
}

pub(crate) fn prepared(st: &Studio) -> Result<[Value; 2]> {
    let rows: [Value; 2] = serde_json::from_slice(
        &fs::read(st.config.root.join(DIR).join("profiles.json"))
            .context("Сначала выполни --leads prepare")?,
    )?;
    for (i, p) in rows.iter().enumerate() {
        ensure!(
            p["name"] == format!("{} · Диалоги", ROLES[i])
                && p["profile"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("profile:"))
        );
        profiles::reference(st, p["profile"].as_str().unwrap())?;
    }
    Ok(rows)
}

fn demos(st: &Studio) -> Result<()> {
    use crate::{cloud::actors, team::Author};
    let roles = prepared(st)?;
    let me = Author {
        id: "owner".into(),
        role: "owner".into(),
        name: "Кастинг".into(),
    };
    let data = actors::api(st, &me, &json!({"action":"list"}), None)?;
    let mut scores = [vec![], vec![]];
    for v in data["voices"]
        .as_array()
        .context("Нет голосов")?
        .iter()
        .filter(|v| v["category"] == "premade" && v["demo"] == true)
    {
        let bytes = actors::preview(&me, crate::arg(v, "id")?)?;
        for i in 0..2 {
            let result = actors::api(
                st,
                &me,
                &json!({"action":"score","reference":roles[i]["profile"]}),
                Some(bytes.clone()),
            )?;
            scores[i].push(json!({"voice":v["id"],"name":v["name"],"score":result["percent"]}));
        }
    }
    for (i, items) in scores.iter_mut().enumerate() {
        ensure!(!items.is_empty(), "Нет доступных демо");
        items.sort_by(|a, b| {
            b["score"]
                .as_f64()
                .unwrap()
                .total_cmp(&a["score"].as_f64().unwrap())
        });
        println!("{}: {} демо", ROLES[i], items.len());
        for item in items.iter().take(6) {
            println!("{} {}", item["name"], item["score"])
        }
    }
    write_json(&st.config.root.join(DIR).join("demos.json"), &json!(scores))
}
pub fn run(st: &Studio, mode: &str) -> Result<()> {
    match mode {
        "scan" | "prepare" => scan(st, mode == "prepare"),
        "demos" => demos(st),
        "clone" => clone_voices(st),
        "eleven" => eleven(st),
        "opening" => opening(st),
        "qwen" => qwen(st),
        "report" => report(st),
        _ => anyhow::bail!("Укажи scan, prepare, opening, demos, clone, eleven, qwen или report"),
    }
}
// The same four representative recordings are reused across all test utterances.
// Qwen's local x-vector mode does not update model weights.
fn qwen(st: &Studio) -> Result<()> {
    let roles = prepared(st)?;
    let dir = st.config.root.join(DIR).join("qwen");
    fs::create_dir_all(&dir)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("run.lock"))?;
    lock.try_lock().context("Уже идёт синтез")?;
    let mut keys = vec![];
    for (i, p) in roles.iter().enumerate() {
        let key = crate::arg(p, "profile")?;
        let mut refs = vec![];
        for item in p["samples"].as_array().context("Нет записей")? {
            let s = sample(st, st.catalog.get(crate::arg(item, "line")?)?)?;
            ensure!(item["hash"] == s.hash, "Запись изменилась");
            let score = profiles::assess(st, key, &st.original(&s.line.id)?)?.percent;
            if s.ms >= 2600 {
                refs.push((score, s))
            }
        }
        refs.sort_by(|x, y| y.0.total_cmp(&x.0));
        let chosen = refs.into_iter().take(4).map(|p| p.1).collect::<Vec<_>>();
        ensure!(chosen.len() == 4);
        let wav = dir.join(format!("{}-prompt.wav", SLUG[i]));
        montage(st, &chosen, &wav)?;
        let digest = blake3::hash(&fs::read(&wav)?);
        write_json(
            &dir.join(format!("{}-prompt.json", SLUG[i])),
            &json!({"labels":chosen.iter().map(|s|&s.line.label).collect::<Vec<_>>(),"hash":digest.to_hex().to_string()}),
        )?;
        keys.push((wav, digest));
    }
    for (idx, prefix) in TESTS.iter().enumerate() {
        for i in 0..2 {
            let line = row(st, &format!("{prefix}_{}_1", side(i)))?;
            ensure!(roles[i]["tests"][idx]["id"] == line.id);
            let text = crate::catalog::Draft::new(line).text;
            let (prompt, digest) = &keys[i];
            let wav = dir.join(take_name(i, idx, digest, line, &text));
            if !wav.exists() {
                let temp = tempfile::tempdir_in(&dir)?;
                let raw = temp.path().join("raw.wav");
                let converted = temp.path().join("converted.wav");
                crate::night::synth(&st.config.root, &text, prompt, &raw)?;
                audio::convert(&raw, &converted, "anull")?;
                fs::hard_link(converted, &wav)?;
            }
            println!(
                "{} {} {}",
                ROLES[i],
                idx + 1,
                wav.file_name().unwrap().to_string_lossy()
            );
        }
    }
    Ok(())
}
fn take_name(i: usize, idx: usize, digest: &blake3::Hash, line: &Line, text: &str) -> String {
    let id = blake3::hash(format!("{digest}-{}-{text}", line.id).as_bytes()).to_hex();
    format!("{}-{}-{}.wav", SLUG[i], idx + 1, &id[..12])
}
fn stability(vectors: &[Vec<f32>]) -> Result<f64> {
    let mut scores = vec![];
    for (i, v) in vectors.iter().enumerate() {
        for prev in &vectors[..i] {
            scores.push(similarity::cosine(prev, v)? * 100.)
        }
    }
    ensure!(!scores.is_empty());
    Ok(median(scores))
}
fn report(st: &Studio) -> Result<()> {
    use crate::{asr, delivery};
    let root = &st.config.root;
    let dir = root.join(DIR);
    let roles = prepared(st)?;
    let demos: [Vec<Value>; 2] = serde_json::from_slice(&fs::read(dir.join("demos.json"))?)?;
    let mut results = vec![];
    for (series, model) in [("qwen", "Qwen3-TTS 0.6B")].into_iter().chain(SERIES) {
        if series != "qwen"
            && !(0..2).all(|i| {
                (1..=TESTS.len()).all(|n| {
                    dir.join("eleven")
                        .join(format!("{series}-{}-{n}.json", SLUG[i]))
                        .is_file()
                })
            })
        {
            continue;
        }
        for (i, p) in roles.iter().enumerate() {
            let key = crate::arg(p, "profile")?;
            let prompt = dir.join("qwen").join(format!("{}-prompt.wav", SLUG[i]));
            let digest = blake3::hash(&fs::read(&prompt)?);
            let mut takes = vec![];
            let mut vectors = vec![];
            let mut originals = vec![];
            let mut word_count = 0;
            let mut errors = 0;
            let mut voice = None;
            let mut cost = 0;
            let mut chars = 0;
            let mut metered = true;
            for idx in 0..TESTS.len() {
                let line = trial(st, series, i, idx, p)?;
                let text = crate::catalog::Draft::new(line).text;
                let (folder, name) = if series == "qwen" {
                    ("qwen", take_name(i, idx, &digest, line, &text))
                } else {
                    ("eleven", format!("{series}-{}-{}.wav", SLUG[i], idx + 1))
                };
                let wav = dir.join(folder).join(&name);
                if series != "qwen" {
                    let rec: Value =
                        serde_json::from_slice(&fs::read(wav.with_extension("json"))?)?;
                    let plan = &rec["plan"];
                    ensure!(
                        plan["model"] == model
                            && plan["line"] == line.id
                            && plan["hash"] == blake3::hash(text.as_bytes()).to_hex().as_str(),
                        "Данные пробы не совпадают"
                    );
                    let id = crate::arg(plan, "voice")?;
                    ensure!(voice.get_or_insert(id.to_owned()) == id);
                    let n = plan["chars"].as_u64().context("Нет длины")?;
                    chars += n;
                    metered &= rec["cost"].is_u64();
                    cost += rec["cost"].as_u64().unwrap_or(n);
                }
                let original = st.original(&line.id)?;
                let score = profiles::assess(st, key, &wav)?;
                let other = profiles::assess(st, crate::arg(&roles[1 - i], "profile")?, &wav)?;
                vectors.push(similarity::embedding(root, &wav)?.0);
                originals.push(similarity::embedding(root, &original)?.0);
                let pair = similarity::cosine(&vectors[idx], &originals[idx])?.max(0.) * 100.;
                let transcript = asr::transcribe(&root.join("gigaam"), &wav, &text)?;
                let words = asr::words(&text);
                let diffs = delivery::edits(&words, &asr::words(&transcript.text));
                word_count += words.len();
                errors += diffs;
                let ms = hound::WavReader::open(&wav)?.duration() / 48;
                takes.push(json!({"id":line.id,"label":line.label,"file":name,"text":text,"asr":transcript.text,"errors":diffs,
                "original":pair,"profile":score.percent,"other":other.percent,
                "ms":ms,"original_ms":line.samples/48,"baseline":profiles::assess(st,key,&original)?.percent}));
            }
            if takes.len() < 2 {
                continue;
            }
            let mid =
                |field: &str| median(takes.iter().map(|t| t[field].as_f64().unwrap()).collect());
            let exact = takes.iter().filter(|v| v["errors"] == 0).count();
            let wer = errors as f64 / word_count as f64 * 100.;
            let stable = stability(&vectors)?;
            let base_stable = stability(&originals)?;
            println!(
                "{series} {}: профиль {:.1}, оригинал {:.1}, стабильность {:.1} против {:.1}, точно {exact}/{}, WER {errors}/{word_count}, API {cost} / {chars}",
                ROLES[i],
                mid("profile"),
                mid("original"),
                stable,
                base_stable,
                takes.len()
            );
            results.push(json!({"name":ROLES[i],"key":key,"series":series,"model":model,"voice":voice,"cost":cost,"chars":chars,"metered":metered,"baseline":mid("baseline"),"active_ms":p["active_ms"],"stability":stable,"original_stability":base_stable,
            "profile":mid("profile"),"pair":mid("original"),"wer":wer,"exact":exact,"demos":demos[i],"takes":takes}));
        }
    }
    ensure!(results.len() >= 2);
    write_json(&dir.join("results.json"), &json!(results))
}
fn operator() -> crate::team::Author {
    crate::team::Author {
        id: "owner".into(),
        role: "owner".into(),
        name: "Кастинг".into(),
    }
}
pub(super) fn prepare_story(
    st: &Studio,
    slug: &str,
    actor: &str,
    rows: &[&Line],
    save: bool,
) -> Result<()> {
    ensure!((4..=24).contains(&rows.len()), "Нужно 4–24 эталона");
    ensure!(
        !actor.trim().is_empty()
            && actor == actor.trim()
            && actor.chars().count() <= 48
            && !actor.chars().any(char::is_control),
        "Проверь имя"
    );
    let dir = st.config.root.join(DIR);
    let manifest = dir.join(format!("{slug}-story.json"));
    let dest = dir.join(format!("{slug}-reference.wav"));
    let clips = rows
        .iter()
        .map(|r| sample(st, r))
        .collect::<Result<Vec<_>>>()?;
    let mut hashes = HashSet::new();
    let mut missions = std::collections::BTreeSet::new();
    let mut scores = vec![];
    let mut ms = 0;
    let mut frames = 0;
    let project = st.project.lock().unwrap();
    let view = st.speakers.lock().unwrap().view(&project);
    drop(project);
    for s in &clips {
        let line = s.line;
        let place = line.story.context("Нужна сюжетная миссия")?;
        ensure!(hashes.insert(&s.hash), "Повтор WAV {}", line.label);
        ensure!(s.ms >= 1000, "Слишком короткий образец {}", line.label);
        if let Some(label) = view.labels.get(&line.id) {
            ensure!(
                label.name.is_empty() || label.name == actor,
                "{} уже относится к {}",
                line.label,
                label.name
            );
        }
        missions.insert((place.chapter, place.number, place.group, place.inferred));
        ms += s.ms;
        frames += line.samples + 9600;
        let score = matching(s, &clips)? * 100.;
        scores.push(score);
        println!("{score:.1}  {}  {}", line.label, line.ru);
    }
    let low = scores.iter().copied().fold(100., f64::min);
    let mid = median(scores);
    let duration = frames / 48;
    println!(
        "{actor} · {} оригиналов · {ms} мс активного звука · {duration} мс всего · минимум {low:.1} · медиана {mid:.1} · {} миссий",
        clips.len(),
        missions.len()
    );
    if !save {
        return Ok(());
    }
    ensure!(
        low >= 45. && mid >= 55. && duration <= 180000,
        "Проверь слабые образцы и длину подборки"
    );
    fs::create_dir_all(&dir)?;
    ensure!(
        !dest.try_exists()?
            && !manifest.try_exists()?
            && !dir.join(format!("{slug}-eleven.json")).try_exists()?,
        "Роль уже существует"
    );
    let p = named_profile(st, actor, &clips)?;
    let key = format!("profile:{}", crate::arg(&p, "id")?);
    montage(st, &clips, &dest)?;
    let hash = blake3::hash(&fs::read(&dest)?).to_hex().to_string();
    write_json(
        &manifest,
        &json!({"slug":slug,"actor":actor,"profile":key,"name":p["name"],"samples":p["samples"],"calibration":p["calibration"],"active_ms":ms,"duration_ms":duration,"hash":hash,"missions":missions}),
    )?;
    println!("Профиль сохранён · калибровка {}", p["calibration"]);
    Ok(())
}

pub(super) fn upload_story(st: &Studio, slug: &str) -> Result<()> {
    let dir = st.config.root.join(DIR);
    let p: Value = serde_json::from_slice(&fs::read(dir.join(format!("{slug}-story.json")))?)?;
    let actor = crate::arg(&p, "actor")?;
    ensure!(
        p["slug"] == slug && p["name"] == format!("{actor} · Диалоги"),
        "Проверь роль"
    );
    let current = profiles::api(st, &json!({"action":"list"}))?;
    let key = crate::arg(&p, "profile")?
        .strip_prefix("profile:")
        .context("Неверная ссылка на профиль")?;
    ensure!(
        current
            .as_array()
            .context("Нет профилей")?
            .iter()
            .any(|v| v["id"] == key && v["name"] == p["name"] && v["samples"] == p["samples"]),
        "Профиль изменился"
    );
    ensure!(
        p["duration_ms"].as_u64().unwrap_or_default() >= 60000
            && p["active_ms"].as_u64().unwrap_or_default() >= 45000,
        "Для загрузки собери минуту чистых образцов"
    );
    upload(st, slug, actor, &p)
}
fn clone_voices(st: &Studio) -> Result<()> {
    ensure!(
        std::env::args().nth(3).as_deref() == Some("--confirm-rights-and-upload-both"),
        "Требуется подтверждение прав на обе записи и согласия на клонирование в ElevenLabs"
    );
    let roles = prepared(st)?;
    for (i, p) in roles.iter().enumerate() {
        upload(st, SLUG[i], ROLES[i], p)?;
    }
    Ok(())
}
fn upload(st: &Studio, slug: &str, actor: &str, p: &Value) -> Result<()> {
    use crate::cloud::actors;
    let dir = st.config.root.join(DIR);
    let account = actors::api(st, &operator(), &json!({"action":"list"}), None)?;
    let voices = account["voices"].as_array().context("Нет голосов")?;
    ensure!(account["more"] != true, "Сверь полный список голосов");
    let name = format!("VIctory · {actor} · 01");
    let receipt = dir.join(format!("{slug}-eleven.json"));
    let audio = fs::read(dir.join(format!("{slug}-reference.wav")))?;
    let hash = blake3::hash(&audio).to_hex().to_string();
    if let Some(expected) = p.get("hash") {
        ensure!(expected == &hash, "Изменён WAV подборки");
    }
    if receipt.is_file() {
        let saved: Value = serde_json::from_slice(&fs::read(&receipt)?)?;
        ensure!(
            saved["hash"] == hash
                && saved["profile"] == p["profile"]
                && voices.iter().any(|v| v["id"] == saved["id"]),
            "Проверь имеющийся голос {name} в ElevenLabs"
        );
        println!("{name}: уже создан");
        return Ok(());
    }
    ensure!(
        !voices.iter().any(|v| v["name"] == name),
        "Имя {name} уже занято. Проверь аккаунт"
    );
    let temp = tempfile::tempdir_in(&dir)?;
    let clips = p["samples"]
        .as_array()
        .context("Нет образцов")?
        .iter()
        .map(|s| {
            let clip = sample(st, st.catalog.get(crate::arg(s, "line")?)?)?;
            ensure!(s["hash"] == clip.hash, "Образец изменён");
            Ok(clip)
        })
        .collect::<Result<Vec<_>>>()?;
    let check = temp.path().join("check.wav");
    montage(st, &clips, &check)?;
    ensure!(fs::read(check)? == audio, "Изменён WAV подборки");
    // Keep complete sentences and the local full-length master. The provider
    // rejected a 128 s mono 48 kHz sample, but accepted a 102 s recording.
    let mut used = clips.len();
    let mut frames: u32 = clips.iter().map(|c| c.line.samples + 9600).sum();
    while frames > 100 * 48000 && used > 1 {
        used -= 1;
        frames -= clips[used].line.samples + 9600;
    }
    let audio = if used < clips.len() {
        ensure!(
            clips[..used].iter().map(|s| s.ms).sum::<usize>() >= 45000,
            "Мало активной речи"
        );
        let short = temp.path().join("upload.wav");
        montage(st, &clips[..used], &short)?;
        fs::read(short)?
    } else {
        audio
    };
    let sent_hash = blake3::hash(&audio).to_hex().to_string();
    let marker = dir.join(format!("{slug}-upload.pending"));
    fs::File::create_new(&marker)
        .context("Проверь предыдущую загрузку в ElevenLabs перед повтором")?;
    let result = actors::api(
        st,
        &operator(),
        &json!({"action":"clone","confirmed":true,"consent":true,"name":name}),
        Some(audio),
    );
    let result = match result {
        Err(e) if e.to_string().contains("missing_permissions") => {
            fs::remove_file(marker)?;
            return Err(e);
        }
        r => r?,
    };
    write_json(
        &receipt,
        &json!({"hash":hash,"sent_hash":sent_hash,"sent_samples":used,"sent_ms":frames/48,"profile":p["profile"],"name":name,"id":result["id"],"verification":result["verification"]}),
    )?;
    fs::remove_file(marker)?;
    println!(
        "{name}: создан, нужна верификация {}",
        result["verification"]
    );
    Ok(())
}
const OPENING: [[&str; 6]; 2] = [
    [
        "INT_PROLO_C_EXIT_L_1",
        "INT_PROLO_COPSPOT1_L_01_2",
        "INT_PROLO_CIV_NO_01_L_09",
        "INT_PROLO_ES_REACT1_L_02",
        "INT_PROLO_ES_REACT1_L_03",
        "INT_PROLO_VEH_CRASH_L_06",
    ],
    [
        "INT_CHASE_GOTOPOS7_S_J_1",
        "INT_CHASE_GOTOPOS9_S_J_1",
        "INT_CHASE_GOTOPOS9_S_J_2",
        "INT_CHASE_ATPOS8_S_J_3",
        "INT_CHASE_ATPOS2_S_J_1",
        "INT_CHASE_GOTCASH_S_J_3",
    ],
];
fn trial<'a>(st: &'a Studio, series: &str, i: usize, idx: usize, p: &Value) -> Result<&'a Line> {
    if series == "scene" {
        return row(st, OPENING[i][idx]);
    }
    let line = row(st, &format!("{}_{}_1", TESTS[idx], side(i)))?;
    ensure!(p["tests"][idx]["id"] == line.id);
    Ok(line)
}
const SERIES: [(&str, &str); 6] = [
    ("v3", "eleven_v3"),
    ("multi", "eleven_multilingual_v2"),
    ("v4", "eleven_v4"),
    ("stock", "eleven_v3"),
    ("flash", "eleven_flash_v2_5"),
    ("scene", "eleven_v4"),
];
fn eleven(st: &Studio) -> Result<()> {
    use crate::cloud;
    let limit = std::env::args()
        .nth(3)
        .and_then(|v| v.strip_prefix("--max-credits=")?.parse::<u32>().ok())
        .unwrap_or_default();
    let roles = prepared(st)?;
    let dir = st.config.root.join(DIR);
    let account = cloud::actors::api(st, &operator(), &json!({"action":"list"}), None)?;
    let voices = account["voices"].as_array().context("Нет голосов")?;
    let runs = dir.join("eleven");
    fs::create_dir_all(&runs)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(runs.join("run.lock"))?;
    lock.try_lock().context("Уже идёт синтез")?;
    let mut budget = 0;
    let mut tasks = vec![];
    for (series, model) in SERIES {
        for idx in 0..TESTS.len() {
            for i in 0..2 {
                let voice = if series == "stock" {
                    let id = ["FGY2WhTYpPnrIDTdsKH5", "N2lVS1w4EtoT3dr4eOWO"][i];
                    ensure!(
                        voices
                            .iter()
                            .any(|v| v["category"] == "premade" && v["id"] == id),
                        "Нет контрольного голоса"
                    );
                    id.to_owned()
                } else {
                    let saved: Value = serde_json::from_slice(&fs::read(
                        dir.join(format!("{}-eleven.json", SLUG[i])),
                    )?)?;
                    ensure!(
                        saved["profile"] == roles[i]["profile"]
                            && saved["verification"] == false
                            && voices
                                .iter()
                                .any(|v| v["category"] == "cloned" && v["id"] == saved["id"]),
                        "Проверь голос в аккаунте"
                    );
                    crate::arg(&saved, "id")?.to_owned()
                };
                let line = trial(st, series, i, idx, &roles[i])?;
                let text = crate::catalog::Draft::new(line).text;
                let chars = u32::try_from(text.chars().count())?;
                ensure!((1..=140).contains(&chars));
                let base = runs.join(format!("{}-{}-{}", series, SLUG[i], idx + 1));
                let plan = json!({"model":model,"voice":voice,"line":line.id,"chars":chars,"hash":blake3::hash(text.as_bytes()).to_hex().to_string()});
                let receipt = base.with_extension("json");
                let wav = base.with_extension("wav");
                if receipt.exists() {
                    let r: Value = serde_json::from_slice(&fs::read(&receipt)?)?;
                    ensure!(r["plan"] == plan && wav.is_file(), "Изменился план пробы");
                    budget += u32::try_from(r["cost"].as_u64().unwrap_or(chars as u64))?.max(chars);
                } else {
                    ensure!(
                        !wav.exists() && !base.with_extension("pending").exists(),
                        "Проверь предыдущую попытку {}",
                        base.display()
                    );
                    budget += chars;
                    tasks.push((base, text, plan, chars))
                }
            }
        }
    }
    println!(
        "Осталось запросов: {}, расчёт на весь прогон до {budget} кредитов",
        tasks.len()
    );
    if limit == 0 {
        return Ok(());
    }
    ensure!(limit <= 3000 && budget <= limit, "Недостаточный лимит");
    for (base, text, plan, chars) in tasks {
        let order=cloud::prepare(&operator(),"ElevenLabs",&json!({"confirmed":true,"cloud":{"model":plan["model"],"voice":plan["voice"],"format":"mp3"}}),&text)?.context("Нет провайдера")?;
        let marker = base.with_extension("pending");
        fs::File::create_new(&marker)?;
        let cost = order.render_inner(&text, &base.with_extension("wav"), true)?;
        write_json(
            &base.with_extension("json"),
            &json!({"plan":plan,"cost":cost}),
        )?;
        fs::remove_file(marker)?;
        println!(
            "{}: {chars} симв., API {cost:?}",
            base.file_name().unwrap().to_string_lossy()
        );
        budget = budget
            .checked_add(cost.unwrap_or(chars).saturating_sub(chars))
            .context("Некорректная стоимость")?;
        ensure!(budget <= limit, "Остановка по стоимости");
    }
    Ok(())
}
pub fn results(st: &Studio) -> Result<Value> {
    Ok(serde_json::from_slice(
        &fs::read(st.config.root.join(DIR).join("results.json"))
            .context("Сначала выполни --leads report")?,
    )?)
}
pub fn listen(st: &Studio, v: &Value) -> Result<Vec<u8>> {
    let key = crate::arg(v, "key")?;
    let series = crate::arg(v, "series")?;
    let idx = v["idx"]
        .as_u64()
        .filter(|n| *n < TESTS.len() as u64)
        .context("Нет такой реплики")? as usize;
    let data = results(st)?;
    let track = data
        .as_array()
        .context("Нет отчёта")?
        .iter()
        .find(|r| r["key"] == key && r["series"] == series)
        .context("Нет серии")?;
    let take = &track["takes"][idx];
    let folder = if series == "qwen" { "qwen" } else { "eleven" };
    let name = crate::arg(take, "file")?;
    ensure!(
        name.ends_with(".wav")
            && name[..name.len() - 4]
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    );
    let root = st.config.root.join(DIR).join(folder).canonicalize()?;
    let path = root.join(name).canonicalize()?;
    ensure!(path.starts_with(&root) && path.metadata()?.len() < 10 * 1024 * 1024);
    Ok(fs::read(path)?)
}
fn opening(st: &Studio) -> Result<()> {
    let profiles = prepared(st)?;
    for line in &st.catalog.rows {
        if line.status != "single"
            || line.samples < 100000
            || line.ru.is_empty()
            || !(line.label.starts_with("INT_PROLO_") && line.label.contains("_L_")
                || line.label.starts_with("INT_CHASE_") && line.label.contains("_J_"))
        {
            continue;
        }
        let wav = st.original(&line.id)?;
        let mut scores = [0.; 2];
        for i in 0..2 {
            scores[i] = profiles::assess(st, crate::arg(&profiles[i], "profile")?, &wav)?.percent
        }
        println!(
            "{} {:.1}/{:.1} {}",
            line.label,
            scores[0],
            scores[1],
            crate::catalog::Draft::new(line).text.chars().count()
        );
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn held_out_scenes_not_in_seeds() {
        let mut labels = HashSet::new();
        for seed in SEEDS.iter().flatten() {
            assert!(labels.insert(*seed))
        }
        for name in TESTS.into_iter().chain(OPENING.into_iter().flatten()) {
            assert!(labels.insert(name));
            assert!(SEEDS.iter().flatten().all(|s| group(name) != group(s)));
        }
        let mut names = HashSet::new();
        for (name, _) in SERIES {
            assert!(names.insert(name))
        }
    }
    #[test]
    fn pairwise_median_excludes_self() -> Result<()> {
        assert_eq!(median(vec![3., 1., 5., 2.]), 2.5);
        assert!(stability(&[vec![1., 0.]]).is_err());
        assert_eq!(stability(&[vec![1., 0.], vec![0., 1.], vec![1., 0.]])?, 0.);
        Ok(())
    }
}
