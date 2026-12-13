use super::*;
use voice_providers::{self as provider, ELEVEN, Settings, Tuning};

pub type Voices = BTreeMap<String, String>;
pub fn voices(studio: &Path) -> Result<Voices> {
    let mut ids = Voices::new();
    for g in ["center", "heli"] {
        let r: Value = parse(&studio.join(format!("chase/jobs/{g}/voice.json")))?;
        ensure!(r["profile"] == format!("chase:{g}"));
        let id = r["id"].as_str().context("Нет голоса")?;
        ensure!(key(id));
        ids.insert(g.to_owned(), id.to_owned());
    }
    ensure!(ids["center"] != ids["heli"]);
    Ok(ids)
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Job {
    pub key: String,
    pub group: String,
    pub text: String,
    pub tone: String,
    pub kind: String,
    pub seed: u32,
    pub voice_hash: String,
}
impl Job {
    pub fn new(voices: &Voices, group: &str, text: &str, tone: &str, kind: &str) -> Self {
        let voice_hash = digest(voices[group].as_bytes());
        let seed = match tone {
            "calm" => 92839,
            "urgent" => 17621,
            _ => 10721,
        } + if kind == "whole" { 31 } else { 0 };
        let key =
            digest(format!("v4-50-95/{voice_hash}/{group}/{kind}/{tone}/{seed}/{text}").as_bytes());
        Self {
            key,
            group: group.into(),
            text: text.into(),
            tone: tone.into(),
            kind: kind.into(),
            seed,
            voice_hash,
        }
    }
    pub fn units(&self) -> u32 {
        provider::prompt(&self.text, &self.tone).chars().count() as u32
    }
    pub fn whole(v: &Voices, r: &Line) -> Self {
        Self::new(v, &r.group, &r.ru, &r.tone, "whole")
    }
    pub fn fragment(v: &Voices, r: &Line, index: usize, tone: &str) -> Self {
        let t = r.parts[index]
            .trim_end_matches([',', ';', ':', '—', '–', '-'])
            .trim_end();
        let text = if t.ends_with(['.', '!', '?', '…']) {
            t.to_owned()
        } else {
            format!("{t}.")
        };
        Self::new(v, &r.group, &text, tone, "part")
    }
}
pub fn plan(lines: &[Line], v: &Voices) -> Result<Vec<Job>> {
    let mut jobs = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |j: Job| {
        if seen.insert(j.key.clone()) {
            jobs.push(j)
        }
    };
    for r in lines {
        add(Job::whole(v, r));
        for tone in TONES {
            for i in 0..r.parts.len() {
                add(Job::fragment(v, r, i, tone));
            }
        }
    }
    Ok(jobs)
}
#[derive(Serialize, Deserialize)]
pub struct Receipt {
    pub job: Job,
    pub cost: u32,
    pub hash: String,
}
pub fn ledger(run: &Path) -> Result<HashMap<String, Receipt>> {
    let mut map = HashMap::new();
    let folder = sub(run, "takes")?;
    for p in fs::read_dir(&folder)? {
        let p = p?.path();
        if p.extension().is_some_and(|s| s == "json") {
            let receipt: Receipt = parse(&p)?;
            ensure!(
                p.file_stem().and_then(|s| s.to_str()) == Some(&receipt.job.key)
                    && receipt.job.key.len() == 64
                    && key(&receipt.job.key)
            );
            ensure!(map.insert(receipt.job.key.clone(), receipt).is_none());
        }
    }
    Ok(map)
}
pub fn describe(run: &Path, jobs: &[Job]) -> Result<()> {
    let map = ledger(run)?;
    let total = map.values().map(|r| u64::from(r.cost)).sum::<u64>();
    for kind in ["whole", "part"] {
        let pending = jobs
            .iter()
            .filter(|j| j.kind == kind && !map.contains_key(&j.key))
            .collect::<Vec<_>>();
        let count = jobs.iter().filter(|j| j.kind == kind).count();
        let units = pending.iter().map(|j| j.units()).sum::<u32>();
        let spent = map
            .values()
            .filter(|r| r.job.kind == kind)
            .map(|r| r.cost as u64)
            .sum::<u64>();
        println!(
            "{kind} · всего {count} · осталось {} · знаков {units} · ожидается {:.0} кредитов · потрачено {spent}",
            pending.len(),
            0.440126 * f64::from(units)
        );
    }
    println!("Оплачено {total} за {} запросов", map.len());
    Ok(())
}
fn generate(folder: &Path, j: &Job, v: &Voices) -> Result<u32> {
    let order = provider::prepare(
        ELEVEN,
        Settings {
            voice: v[&j.group].clone(),
            model: "eleven_v4".into(),
            format: "mp3".into(),
            tuning: Some(Tuning {
                stability: 50,
                similarity: 95,
                seed: Some(j.seed),
            }),
        },
        &j.text,
        &j.tone,
    )?;
    let p = folder.join(&j.key);
    let pin = p.with_extension("pending");
    ensure!(!p.with_extension("json").try_exists()? && !p.with_extension("mp3").try_exists()?);
    put(&pin, &serde_json::to_vec(j)?)?;
    let result = match order.render(&j.text, true) {
        Err(err) if err.is::<provider::QuotaExceeded>() => {
            fs::remove_file(pin)?;
            return Err(err);
        }
        other => other?,
    };
    put(&p.with_extension("mp3"), &result.bytes)?;
    let cost = result.cost.context("Нет подтверждения расходов")?;
    put(
        &p.with_extension("json"),
        &serde_json::to_vec(&Receipt {
            job: j.clone(),
            cost,
            hash: digest(&result.bytes),
        })?,
    )?;
    fs::remove_file(pin)?;
    Ok(cost)
}
pub fn render(
    run: &Path,
    studio: &Path,
    jobs: &[Job],
    v: &Voices,
    cap: u32,
    limit: usize,
    workers: usize,
) -> Result<()> {
    ensure!(
        (1..=4).contains(&workers) && (1..=5000).contains(&limit) && (1..=100_000).contains(&cap)
    );
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(run.join("paid.lock"))?;
    lock.try_lock().context("Уже работает запись")?;
    let folder = sub(run, "takes")?;
    let map = ledger(run)?;
    for item in fs::read_dir(&folder)? {
        let p = item?.path();
        ensure!(
            !p.extension().is_some_and(|s| s == "pending"),
            "Есть незавершённое списание, нужна сверка"
        );
        if p.extension().is_some_and(|s| s == "mp3") {
            ensure!(
                map.contains_key(p.file_stem().and_then(|s| s.to_str()).unwrap_or_default()),
                "Звук без квитанции"
            );
        }
    }
    let mut spent = map.values().map(|r| u64::from(r.cost)).sum::<u64>();
    let pending = jobs
        .iter()
        .filter(|j| !map.contains_key(&j.key))
        .take(limit)
        .collect::<Vec<_>>();
    describe(run, jobs)?;
    if pending.is_empty() {
        return Ok(());
    }
    for g in ["center", "heli"] {
        let receipt: Value = parse(&studio.join(format!("chase/jobs/{g}/voice.json")))?;
        ensure!(receipt["id"] == v[g]);
        provider::eleven::check_receipt(&receipt)?;
    }
    ensure!(fs2::available_space(run)? > 1_500_000_000);
    let mut sent = 0;
    for group in pending.chunks(workers) {
        if run.join("stop").is_file() {
            break;
        }
        let reserve = group.iter().map(|j| u64::from(j.units()) + 2).sum::<u64>();
        if spent + reserve > u64::from(cap) {
            println!("Достигнут лимит с резервом на следующий пакет");
            break;
        }
        let results = std::thread::scope(|s| {
            let tasks = group
                .iter()
                .map(|j| s.spawn(|| generate(&folder, j, v)))
                .collect::<Vec<_>>();
            tasks
                .into_iter()
                .map(|h| h.join().expect("Синтез"))
                .collect::<Vec<_>>()
        });
        let mut failure = None;
        for result in results {
            match result {
                Ok(n) => {
                    spent += u64::from(n);
                    sent += 1;
                }
                Err(e) => failure = Some(e),
            }
        }
        println!("{sent}/{} · кредиты {spent}/{cap}", pending.len());
        if let Some(e) = failure {
            return Err(e);
        }
        ensure!(spent <= u64::from(cap), "Превышена оценка запроса");
    }
    Ok(())
}
