use super::*;
use measure::Metrics;
use voice_analysis::similarity;
#[derive(Clone, Default, Serialize)]
struct Grade {
    score: f64,
    profile: f64,
    original: f64,
    repeat: f64,
    emotion: f64,
    words: f64,
    duration: f64,
    contour: f64,
    delta_ms: f64,
}
impl Grade {
    fn avg(values: &[&Self]) -> Self {
        let mean =
            |f: fn(&Self) -> f64| values.iter().map(|g| f(g)).sum::<f64>() / values.len() as f64;
        Self {
            score: mean(|g| g.score),
            profile: mean(|g| g.profile),
            original: mean(|g| g.original),
            repeat: mean(|g| g.repeat),
            emotion: mean(|g| g.emotion),
            words: mean(|g| g.words),
            duration: mean(|g| g.duration),
            contour: mean(|g| g.contour),
            delta_ms: mean(|g| g.delta_ms),
        }
    }
    fn new(m: &Metrics, repeat: f64) -> Self {
        let (a, b) = (m.original_active, m.take_active);
        let duration = 100. * f64::from(a.min(b)) / f64::from(a.max(b).max(1));
        let contour = match (m.pitch, m.dynamics) {
            (Some(p), Some(d)) => (p + d) / 2.,
            (Some(x), None) | (None, Some(x)) => x,
            _ => 50.,
        };
        let score = 0.25 * m.profile
            + 0.15 * (m.original + repeat + m.emotion)
            + 0.10 * (contour + m.words + duration);
        Self {
            score,
            profile: m.profile,
            original: m.original,
            repeat,
            emotion: m.emotion,
            words: m.words,
            duration,
            contour,
            delta_ms: m.original_ms.abs_diff(m.take_ms).into(),
        }
    }
}
#[derive(Serialize)]
struct Pair {
    mode: String,
    stability: u8,
    similarity: u8,
    tag: String,
    grade: Grade,
    clips: Vec<Value>,
}
#[derive(Serialize)]
struct Summary {
    mode: String,
    stability: u8,
    similarity: u8,
    directed: bool,
    n: usize,
    wins: usize,
    grade: Grade,
}
fn ranking(lines: &[&Vec<Pair>]) -> Vec<Summary> {
    let mut res = vec![];
    if let Some(first) = lines.first() {
        for p in first.iter() {
            let grades: Vec<_> = lines
                .iter()
                .flat_map(|l| l.iter())
                .filter(|x| x.mode == p.mode)
                .map(|x| &x.grade)
                .collect();
            let wins = lines.iter().filter(|x| x[0].mode == p.mode).count();
            res.push(Summary {
                mode: p.mode.clone(),
                stability: p.stability,
                similarity: p.similarity,
                directed: !p.tag.is_empty(),
                n: grades.len(),
                wins,
                grade: Grade::avg(&grades),
            });
        }
    }
    res.sort_by(|x, y| y.grade.score.total_cmp(&x.grade.score));
    res
}
fn checked_copy(from: &Path, to: &Path) -> Result<()> {
    if to.try_exists()? {
        ensure!(
            fs::read(from)? == fs::read(to)?,
            "Изменён звук {}",
            to.display()
        );
    } else {
        let mut f = tempfile::NamedTempFile::new_in(to.parent().context("Нет папки")?)?;
        std::io::copy(&mut fs::File::open(from)?, &mut f)?;
        f.persist_noclobber(to)?;
    }
    Ok(())
}
pub(super) fn run(st: &Studio, dir: &Path) -> Result<()> {
    let jobs = batch::jobs(dir)?;
    ensure!(
        serde_json::from_slice::<Value>(&fs::read(dir.join("locked-plan.json"))?)? == json!(jobs),
        "Изменён план"
    );
    let mut cues: Vec<Cue> = serde_json::from_slice(&fs::read(dir.join("collection.json"))?)?;
    let audio = dir.join("listen");
    fs::create_dir_all(&audio)?;
    let mut grouped = BTreeMap::new();
    let mut hashes = HashSet::new();
    let mut credits = 0u64;
    let mut duplicates = 0;
    for t in &jobs {
        grouped
            .entry((&t.id, &t.mode))
            .or_insert_with(Vec::new)
            .push(t);
    }
    let mut lines = BTreeMap::new();
    for ((id, mode), pair) in grouped {
        ensure!(pair.len() == 2, "Проверь повторы");
        let t = pair[0];
        let mut takes = vec![];
        let mut vectors = vec![];
        for j in pair {
            ensure!(
                j.text == t.text
                    && j.tag == t.tag
                    && j.voice == t.voice
                    && j.tuning.stability == t.tuning.stability
                    && j.tuning.similarity == t.tuning.similarity,
                "Условия проб не совпадают"
            );
            let path = dir.join("metrics").join(format!("{}.json", j.key));
            let m: Metrics = serde_json::from_slice(
                &fs::read(&path).with_context(|| path.display().to_string())?,
            )?;
            let base = dir.join("takes").join(&j.key);
            let meta: Value = serde_json::from_slice(&fs::read(base.with_extension("json"))?)?;
            ensure!(
                !base.with_extension("pending").try_exists()?
                    && meta["job"] == json!(j)
                    && meta["cost"] == m.cost,
                "Проверь оплату"
            );
            let (v, _, hash) =
                similarity::cached_embedding(&st.config.root, &base.with_extension("wav"))?;
            ensure!(hash == m.hash, "Изменена запись");
            checked_copy(
                &base.with_extension("mp3"),
                &audio.join(format!("{}.mp3", j.key)),
            )?;
            hashes.insert(hash);
            vectors.push(v);
            credits += u64::from(m.cost);
            takes.push((j, m));
        }
        let repeat = 100. * similarity::cosine(&vectors[0], &vectors[1])?;
        if takes[0].1.hash == takes[1].1.hash {
            duplicates += 1;
        }
        let mut clips = vec![];
        let mut grades = vec![];
        for (j, m) in takes {
            let g = Grade::new(&m, repeat);
            clips.push(json!({"key":j.key,"seed":j.tuning.seed,"metrics":m,"grade":g}));
            grades.push(g);
        }
        lines.entry(id).or_insert_with(Vec::new).push(Pair {
            mode: mode.clone(),
            stability: t.tuning.stability,
            similarity: t.tuning.similarity,
            tag: t.tag.clone(),
            grade: Grade::avg(&[&grades[0], &grades[1]]),
            clips,
        });
    }
    for list in lines.values_mut() {
        ensure!(list.len() == 5, "Неполный набор");
        list.sort_by(|x, y| y.grade.score.total_cmp(&x.grade.score));
    }
    let mut roles = BTreeMap::new();
    for c in &mut cues {
        ensure!(
            c.id.len() == 24 && c.id.bytes().all(|b| b.is_ascii_hexdigit()),
            "Недопустимый ID"
        );
        if let Some(pairs) = lines.get(&c.id) {
            c.tag = pairs
                .iter()
                .find(|p| !p.tag.is_empty())
                .context("Нет режиссуры")?
                .tag
                .clone();
        }
        checked_copy(&st.original(&c.id)?, &audio.join(format!("{}.wav", c.id)))?;
        roles.entry(&c.role).or_insert_with(Vec::new).push(&*c);
    }
    let mut actors = vec![];
    for (role, items) in roles {
        let selected: Vec<_> = items.iter().filter_map(|c| lines.get(&c.id)).collect();
        let mut tags = BTreeMap::new();
        for c in &items {
            if let Some(p) = lines.get(&c.id) {
                tags.entry(&c.tag).or_insert_with(Vec::new).push(p);
            }
        }
        let by_tag: BTreeMap<_, _> = tags.iter().map(|(k, v)| (k, ranking(v))).collect();
        actors.push(json!({"role":role,"name":items[0].name,"originals":items.len(),"ranking":ranking(&selected),"tags":by_tag,"count":selected.len()}));
    }
    actors.sort_by_key(|a| std::cmp::Reverse(a["count"].as_u64()));
    let summary = json!({"actors":actors,"credits":credits,"unique":hashes.len(),"identical_pairs":duplicates,"trials":jobs.len(),"ranking":ranking(&lines.values().collect::<Vec<_>>())});
    save(&dir.join("results.json"), &summary)?;
    let data = json!({"summary":summary,"cues":cues,"lines":lines});
    save(&dir.join("report.json"), &data)?;
    let script = serde_json::to_string(&data)?.replace('<', "\\u003c");
    fs::write(
        dir.join("index.html"),
        include_str!("report.html").replacen("ACTING_JSON", &script, 1),
    )?;
    println!(
        "{} проб · {} разных записей · {} кредитов",
        jobs.len(),
        hashes.len(),
        credits
    );
    Ok(())
}
