use super::*;
use voice_providers::{ELEVEN, Settings, Tuning, eleven};
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Trial {
    pub key: String,
    pub id: String,
    pub role: String,
    pub profile: String,
    pub voice: String,
    pub text: String,
    pub tag: String,
    pub mode: String,
    pub tuning: Tuning,
}
impl Trial {
    fn prompt(&self) -> String {
        voice_providers::prompt(&self.text, &self.tag)
    }
}
fn read(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn choose(cues: &[Cue], role: &str, n: usize) -> Vec<Cue> {
    let mut list = vec![];
    let mut seen = HashSet::new();
    for _ in 0..n {
        let Some(c) = cues
            .iter()
            .filter(|c| c.role == role && !seen.contains(&c.id))
            .max_by_key(|c| {
                let repeats = list.iter().filter(|p: &&Cue| p.tag == c.tag).count() as i32;
                let source = (c.similarity.unwrap_or(83.) * 0.5) as i32;
                let mood = if c.tag == "calm" || c.tag == "angry" {
                    6
                } else {
                    0
                };
                let quality = (c.confidence * 15.) as i32 + source + mood
                    - c.text.chars().count().abs_diff(32) as i32 / 2;
                quality - repeats * 60
            })
        else {
            break;
        };
        seen.insert(c.id.clone());
        list.push(c.clone());
    }
    list
}
pub(super) fn plan(st: &Studio, dir: &Path, focus: &str) -> Result<()> {
    ensure!(
        !dir.join("takes").exists(),
        "Пробы уже начаты, план зафиксирован"
    );
    let cues: Vec<Cue> = serde_json::from_slice(&fs::read(dir.join("collection.json"))?)?;
    let list = eleven::list()?;
    ensure!(list["more"] != true, "Сверь аккаунт");
    let voices = list["voices"].as_array().context("Нет голосов")?;
    let mut ready = BTreeMap::new();
    for c in &cues {
        ensure!(valid_role(&c.role), "Неверная роль");
        if ready.contains_key(&c.role) {
            continue;
        }
        let p = st
            .config
            .root
            .join(format!("lead-cast/{}-eleven.json", c.role));
        if p.is_file() {
            ready.insert(c.role.clone(), read(&p)?);
        } else {
            ready.insert(c.role.clone(), Value::Null);
        }
    }
    let mut selected = vec![];
    for (role, r) in &ready {
        if r.is_null()
            || !voices
                .iter()
                .any(|v| v["id"] == r["id"] && v["category"] == "cloned")
            || eleven::check_receipt(r).is_err()
        {
            println!("{role} · пропуск, нет подтверждённого голоса");
            continue;
        }
        let mut lines = choose(&cues, role, if role == focus { 14 } else { 3 });
        selected.append(&mut lines);
    }
    selected.sort_by_key(|c| c.role != focus);
    let edit = dir.join("selection.json");
    if edit.is_file() {
        selected = serde_json::from_slice(&fs::read(&edit)?)?;
    } else {
        save(&edit, &selected)?;
    }
    let directions = dir.join("directions.json");
    if directions.is_file() {
        let edits = read(&directions)?;
        for cue in &mut selected {
            if let Some(tag) = edits[&cue.label].as_str() {
                cue.tag = tag.into();
            }
        }
    }
    let mut jobs = vec![];
    for seed in [10721u32, 92839] {
        for c in &selected {
            ensure!(
                cues.iter()
                    .any(|x| x.role == c.role && x.id == c.id && x.text == c.text),
                "Проверь подборку"
            );
            let r = &ready[&c.role];
            let profile = crate::arg(r, "profile")?.to_owned();
            let voice = crate::arg(r, "id")?.to_owned();
            for (mode, stability, similarity, direct) in [
                ("base", 50, 75, true),
                ("match", 50, 95, true),
                ("express", 30, 95, true),
                ("steady", 75, 95, true),
                ("plain", 50, 95, false),
            ] {
                let tag = if direct { c.tag.clone() } else { String::new() };
                let key = format!("{}-{}-{mode}-{seed}", c.role, c.id);
                let tuning = Tuning {
                    stability,
                    similarity,
                    seed: Some(seed),
                };
                jobs.push(Trial {
                    key,
                    id: c.id.clone(),
                    role: c.role.clone(),
                    voice: voice.clone(),
                    profile: profile.clone(),
                    text: c.text.clone(),
                    tag,
                    mode: mode.into(),
                    tuning,
                });
            }
        }
    }
    ensure!(!jobs.is_empty(), "Нет проб");
    println!(
        "Фраз {} · запросов {} · символов {}",
        selected.len(),
        jobs.len(),
        jobs.iter()
            .map(|j| j.prompt().chars().count())
            .sum::<usize>()
    );
    save(&dir.join("plan.json"), &jobs)
}

pub(super) fn jobs(dir: &Path) -> Result<Vec<Trial>> {
    let list: Vec<Trial> = serde_json::from_slice(&fs::read(dir.join("plan.json"))?)?;
    let mut seen = HashSet::new();
    for t in &list {
        ensure!(
            valid_role(&t.role)
                && t.id.len() == 24
                && t.id.bytes().all(|c| c.is_ascii_hexdigit())
                && t.key.len() < 120
                && t.key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                && !t.key.is_empty()
                && seen.insert(t.key.clone()),
            "Проверь ключи проб"
        );
    }
    Ok(list)
}
/// A separate plan for quiet radio delivery, with the same actor and translation.
pub(super) fn steady(src: &Path, dest: &Path) -> Result<()> {
    let mut list = jobs(src)?;
    ensure!(
        read(&src.join("locked-plan.json"))? == json!(list),
        "План изменён"
    );
    for job in &mut list {
        ensure!(job.mode == "police" && job.profile.starts_with("chase:"));
        job.tuning.stability = 75;
        job.tuning.seed = Some(92839);
        job.tag.clear();
    }
    fs::create_dir(dest)?;
    save(&dest.join("plan.json"), &list)
}
/// Fork a stopped run without repeating any request whose result is unknown.
/// Preserve the original plan, pending markers and receipts for reconciliation.
pub(super) fn resume(src: &Path, dest: &Path) -> Result<()> {
    let all = jobs(src)?;
    ensure!(
        read(&src.join("locked-plan.json"))? == json!(all),
        "План изменён"
    );
    let tmp = tempfile::tempdir_in(src.parent().context("Нет родителя")?)?;
    let to = tmp.path().join("takes");
    fs::create_dir(&to)?;
    let mut list = vec![];
    let mut skipped = vec![];
    let mut copied = 0;
    for job in all {
        ensure!(job.mode == "police");
        let base = src.join("takes").join(&job.key);
        if base.with_extension("pending").try_exists()? {
            skipped.push(job.key);
            continue;
        }
        let receipt = base.with_extension("json");
        let audio = base.with_extension("mp3");
        if receipt.try_exists()? {
            let meta = read(&receipt)?;
            ensure!(meta["job"] == json!(job) && meta["cost"].is_u64() && audio.is_file());
            fs::copy(receipt, to.join(&job.key).with_extension("json"))?;
            fs::copy(audio, to.join(&job.key).with_extension("mp3"))?;
            copied += 1;
        } else {
            ensure!(!audio.try_exists()?, "Аудио без квитанции")
        }
        list.push(job);
    }
    ensure!(!list.is_empty() && !skipped.is_empty());
    save(&tmp.path().join("plan.json"), &list)?;
    save(&tmp.path().join("locked-plan.json"), &list)?;
    save(&tmp.path().join("excluded.json"), &skipped)?;
    ensure!(!dest.try_exists()?, "Выбери новую подборку");
    fs::rename(tmp.path(), dest)?;
    println!(
        "Сохранено {copied} · не отправлялись {} · исключено до сверки {}",
        list.len() - copied,
        skipped.len()
    );
    Ok(())
}
pub(super) fn take(job: &Trial, folder: &Path) -> Result<u32> {
    let order = voice_providers::prepare(
        ELEVEN,
        Settings {
            voice: job.voice.clone(),
            model: "eleven_v4".into(),
            format: "mp3".into(),
            tuning: Some(job.tuning),
        },
        &job.text,
        &job.tag,
    )?;
    let base = folder.join(&job.key);
    let marker = base.with_extension("pending");
    fs::File::create_new(&marker).context("Проверь предыдущую оплату перед повтором")?;
    let response = match order.render(&job.text, true) {
        Err(e) if e.is::<voice_providers::QuotaExceeded>() => {
            // Only a definitive rejection can release this payment guard.
            fs::remove_file(&marker)?;
            return Err(e);
        }
        other => other?,
    };
    fs::write(base.with_extension("mp3"), &response.bytes)?;
    save(
        &base.with_extension("json"),
        &json!({"job":job,"cost":response.cost,"model":"eleven_v4"}),
    )?;
    let cost = response
        .cost
        .context("Нет character-cost, проверь списание")?;
    fs::remove_file(marker)?;
    Ok(cost)
}
pub(super) fn render(st: &Studio, dir: &Path, cap: u32, n: usize, workers: usize) -> Result<()> {
    run_batch(st, dir, cap, n, workers, false)
}
pub(super) fn run_batch(
    st: &Studio,
    dir: &Path,
    cap: u32,
    n: usize,
    workers: usize,
    premade: bool,
) -> Result<()> {
    ensure!(
        (1..=4).contains(&workers) && n > 0 && cap > 0,
        "Нужен положительный бюджет, число запросов и 1–4 потока"
    );
    let all = jobs(dir)?;
    let folder = dir.join("takes");
    fs::create_dir_all(&folder)?;
    let lock = dir.join("locked-plan.json");
    if lock.is_file() {
        ensure!(read(&lock)? == json!(all), "План изменён");
    } else {
        ensure!(fs::read_dir(&folder)?.next().is_none(), "Уже есть пробы");
        save(&lock, &all)?;
    }
    let mut spent = 0u32;
    let mut pending = Vec::new();
    for job in &all {
        let base = folder.join(&job.key);
        ensure!(
            !base.with_extension("pending").try_exists()?,
            "Неопределённый статус {}",
            job.key
        );
        if base.with_extension("json").try_exists()? {
            let meta = read(&base.with_extension("json"))?;
            ensure!(
                meta["job"] == json!(job) && base.with_extension("mp3").is_file(),
                "Проверь квитанцию"
            );
            spent = spent
                .checked_add(serde_json::from_value(meta["cost"].clone())?)
                .context("Бюджет")?;
        } else {
            ensure!(
                !base.with_extension("mp3").try_exists()?,
                "Проверь звук без квитанции"
            );
            pending.push(job);
        }
    }
    let account = eleven::list()?;
    let voices = account["voices"].as_array().context("Нет голосов")?;
    let mut checked = HashSet::new();
    for job in pending.iter().take(n) {
        if !premade && job.mode == "street" {
            let row = st.catalog.get(&job.id)?;
            let number = job
                .role
                .strip_prefix("street-")
                .context("Номер прохожего")?;
            let receipt = read(
                &st.config
                    .root
                    .join("chase/jobs")
                    .join(&job.role)
                    .join("voice.json"),
            )?;
            ensure!(
                number.len() == 4
                    && number.bytes().all(|c| c.is_ascii_digit())
                    && job.profile == format!("street:{number}")
                    && row.status == "single"
                    && row.ambient.is_some()
                    && receipt["source"] == row.selector
                    && receipt["id"] == job.voice
                    && receipt["profile"] == job.profile
                    && voices
                        .iter()
                        .any(|v| v["category"] == "cloned" && v["id"] == job.voice),
                "Проверь привязку прохожего"
            );
            if checked.insert(&job.voice) {
                eleven::check_receipt(&receipt)?;
            }
            continue;
        }
        if !premade && job.profile.starts_with("stock:") {
            ensure!(
                story::allowed(st.catalog.get(&job.id)?, job)
                    && job.key == format!("{}-{}-{}", job.role, job.id, job.mode)
                    && !st
                        .config
                        .root
                        .join(format!("lead-cast/{}-eleven.json", job.role))
                        .try_exists()?
                    && voices
                        .iter()
                        .any(|v| story::stock(v, &job.profile[6..]) && v["id"] == job.voice),
                "Проверь готовый голос {}",
                job.role
            );
            continue;
        }
        if premade {
            let row = st.catalog.get(&job.id)?;
            if police::chase(row) && job.profile == format!("chase:{}", job.role) {
                let receipt = read(
                    &st.config
                        .root
                        .join("chase/jobs")
                        .join(&job.role)
                        .join("voice.json"),
                )?;
                let source = if crate::chase::dispatch(&row.selector) {
                    row.selector.split('/').next().unwrap()
                } else {
                    &row.selector
                };
                ensure!(
                    job.mode == "police"
                        && row.status == "single"
                        && row.hint == job.role
                        && receipt["source"] == source
                        && receipt["profile"] == job.profile
                        && receipt["id"] == job.voice
                        && voices
                            .iter()
                            .any(|v| v["category"] == "cloned" && v["id"] == job.voice),
                    "Проверь голос патруля {}",
                    job.role
                );
                if checked.insert(&job.voice) {
                    eleven::check_receipt(&receipt)?;
                }
                continue;
            }
            ensure!(
                police::confirmed(row)
                    && row.status == "single"
                    && job.mode == "police"
                    && voices
                        .iter()
                        .any(|v| v["category"] == "premade" && v["id"] == job.voice),
                "Проверь реплику или готовый голос {}",
                job.key
            );
            continue;
        }
        let r = read(
            &st.config
                .root
                .join(format!("lead-cast/{}-eleven.json", job.role)),
        )?;
        ensure!(
            r["id"] == job.voice
                && r["profile"] == job.profile
                && voices
                    .iter()
                    .any(|v| v["category"] == "cloned" && v["id"] == job.voice),
            "Проверь профиль {}",
            job.role
        );
        if checked.insert(&job.voice) {
            eleven::check_receipt(&r)?;
        }
    }
    println!("Осталось {} · потрачено {spent}/{cap}", pending.len());
    let mut done = 0;
    for batch in pending[..pending.len().min(n)].chunks(workers) {
        let reserve: usize = batch.iter().map(|j| j.prompt().len() + 8).sum();
        ensure!(
            reserve <= cap.saturating_sub(spent) as usize,
            "Остановлено до лимита, потрачено {spent}"
        );
        let results = std::thread::scope(|s| {
            let handles: Vec<_> = batch
                .iter()
                .map(|job| s.spawn(|| take(job, &folder)))
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<Vec<_>>()
        });
        for (job, res) in batch.iter().zip(results) {
            let cost = res.with_context(|| job.key.clone())?;
            spent = spent.checked_add(cost).context("Бюджет")?;
            ensure!(
                cost as usize <= job.prompt().len() + 8,
                "Изменился тариф, проверь расход"
            );
            done += 1;
        }
        println!("Готово {done} · всего {spent}/{cap}");
    }
    Ok(())
}
