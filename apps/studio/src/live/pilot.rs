use super::*;

fn eligible(row: &Value) -> bool {
    if row["accept"] == true {
        return true;
    }
    let Some(ratio) = row["ratio"].as_f64() else {
        return false;
    };
    let label = row["label"].as_str().unwrap_or_default();
    if row["errors"] == 0
        && (0.4..=1.38).contains(&ratio)
        && matches!(
            label,
            "INT_PROLO_CINE_COP_PICKUP1_4"
                | "INT_PROLO_IG26_BOOK_ANTAG_2"
                | "INT_PROLO_DYE_REACT_L_5"
        )
    {
        return true;
    }
    if !(0.44..=1.38).contains(&ratio) {
        return false;
    }
    // Only the reviewed transliterations, with the remaining words unchanged.
    let (from, to) = match label {
        "INT_CHASE_SWITCH_J_1" => ("кэl", "кэл"),
        "INT_CHASE_GOTOPOS5_J_1" | "INT_CHASE_CMBFOCUS_START_J_1" => ("doni", "донни"),
        "INT_CHASE_ESC_SHTOUT_RSP_J_01" => ("dony", "донни"),
        "INT_CHASE_GOTOPOS1_J_1" => ("дони", "донни"),
        "INT_PROLO_INT_LEADOUT_STRE_1" => ("lu", "лу"),
        "INT_PROLO_INT_LEADOUT_STRE_2" | "INT_PROLO_IG26_BOOK_GREET_5" => ("mm hmm", "угу"),
        "INT_PROLO_LI_INTERVIEW_1" => ("lucia caminos", "лусия каминос"),
        "INT_PROLO_C_EXIT_L_ALT_1" => ("wilson", "уилсон"),
        "INT_PROLO_STEF_CALL_OUT_L_1" => ("lucia", "лусия"),
        "INT_PROLO_COMMON03_NEG_1" => ("dias", "диаз"),
        "INT_PROLO_COMMON03_POS_1" => ("rеins", "рейнс"),
        "INT_PROLO_COMMON09_POS_1" => ("charli", "чарли"),
        "INT_PROLO_COMMON11_POS_1" => ("denis", "дениз"),
        _ => return false,
    };
    let transcript = row["asr"].as_str().unwrap_or_default();
    transcript.contains(from)
        && crate::asr::words(&transcript.replacen(from, to, 1))
            == crate::asr::words(row["text"].as_str().unwrap_or_default())
}

fn choose(folder: &Path) -> Result<Vec<Value>> {
    let checks: Vec<Value> =
        serde_json::from_slice(&bounded(&folder.join("checks.json"), TABLE_BYTES)?)?;
    let mut list = vec![];
    for mut item in checks {
        let id = arg(&item, "id")?;
        ensure!(hex(id, 24));
        let take = folder.join("retakes").join(format!("{id}.check"));
        let adapted = !eligible(&item);
        if adapted {
            if !take.try_exists()? {
                continue;
            }
            let second: Value = serde_json::from_slice(&bounded(&take, 65536)?)?;
            ensure!(
                item["id"] == second["id"]
                    && item["label"] == second["label"]
                    && item["role"] == second["role"]
            );
            if !eligible(&second) {
                continue;
            }
            item = second;
        }
        item["adapted"] = json!(adapted);
        list.push(item);
    }
    ensure!(!list.is_empty(), "Нет проверенных дублей");
    Ok(list)
}

fn immutable(path: &Path, bytes: &[u8]) -> Result<()> {
    if path.try_exists()? {
        ensure!(
            bounded(path, bytes.len() as u64)? == bytes,
            "Сохранённый файл отличается: {}",
            path.display()
        );
        Ok(())
    } else {
        atomic(path, bytes, false)
    }
}

pub fn run(st: &Studio, mode: &str, activate: bool) -> Result<()> {
    let dir = st.config.root.join("live");
    let folder = st.config.root.join("prologue");
    for path in [&dir, &folder, &dir.join("takes")] {
        if path.try_exists()? {
            ensure!(
                path.canonicalize()?
                    == path
                        .parent()
                        .unwrap()
                        .canonicalize()?
                        .join(path.file_name().unwrap()),
                "Недопустимая ссылка"
            );
        }
    }
    let table = dir.join("current.json");
    let before = folder.join("before-live.json");
    let pilot = folder.join("pilot-live.json");
    let (prev, rev) = Table::load(&dir)?;
    let old = if rev.is_empty() {
        serde_json::to_vec(&prev)?
    } else {
        bounded(&table, TABLE_BYTES)?
    };
    if mode == "restore" {
        ensure!(
            old == bounded(&pilot, TABLE_BYTES)?,
            "После публикации таблица изменилась"
        );
        let backup = bounded(&before, TABLE_BYTES)?;
        let saved = serde_json::from_slice::<Table>(&backup)?;
        saved.check()?;
        println!("В резервной копии {} маршрутов", saved.entries.len());
        return switch(&dir, &rev, &backup, activate);
    }
    let mut entries = prev
        .entries
        .into_iter()
        .map(|r| (r.id.clone(), r))
        .collect::<BTreeMap<_, _>>();
    let mut list = choose(&folder)?;
    let solo = library::published_solo(st)?;
    let mut ids = HashSet::new();
    let mut samples = 0u64;
    for item in &mut list {
        let id = arg(item, "id")?.to_owned();
        ensure!(ids.insert(id.clone()) && item["label"] == st.catalog.get(&id)?.label);
        let mut route = index(st, &id)?;
        let hash = arg(item, "hash")?;
        ensure!(hex(hash, 64));
        let source = folder.join("ready").join(format!("{hash}.wav"));
        let bytes = wav(&source, route.samples)?;
        ensure!(
            blake3::hash(&bounded(&source, 2 * MAX_SAMPLES as u64 + 1048576)?).to_string() == hash
        );
        let digest = blake3::hash(&bytes).to_string();
        let path = dir.join("takes").join(format!("{digest}.wav"));
        let active = entries.get(&id).and_then(|r| r.take.as_ref());
        if mode == "verify"
            && let Some(edition) = solo.get(&id)
            && let Some(live) = active.filter(|h| edition["live"] == **h)
        {
            let file = dir.join("takes").join(format!("{live}.wav"));
            ensure!(blake3::hash(&wav(&file, route.samples)?).to_string() == *live);
            samples += route.samples as u64;
            item["adapted"] = json!(false);
            continue;
        }
        ensure!(
            active.is_none_or(|x| x == &digest),
            "Уже есть другой дубль {id}"
        );
        if mode == "verify" {
            ensure!(
                active == Some(&digest) && bounded(&path, bytes.len() as u64)? == bytes,
                "Не опубликован {id}"
            );
        } else if mode == "publish" && activate {
            immutable(&path, &bytes)?;
        }
        samples += route.samples as u64;
        item["live"] = json!(digest);
        route.take = Some(digest);
        entries.insert(id, route);
    }
    let next = Table {
        version: 1,
        entries: entries.into_values().collect(),
    };
    next.check()?;
    let bytes = serde_json::to_vec(&next)?;
    ensure!(bytes.len() as u64 <= TABLE_BYTES);
    println!(
        "{} реплик, {} адаптаций, {:.1} с, {} маршрутов",
        list.len(),
        list.iter().filter(|x| x["adapted"] == true).count(),
        samples as f64 / 48000.,
        next.entries.len()
    );
    if mode == "verify" {
        ensure!(old == bytes);
        return Ok(());
    }
    ensure!(mode == "publish");
    if activate {
        if old != bytes || !before.try_exists()? {
            immutable(&before, &old)?
        }
        immutable(&pilot, &bytes)?;
        atomic(
            &folder.join("pilot.json"),
            &serde_json::to_vec_pretty(&list)?,
            true,
        )?;
    }
    switch(&dir, &rev, &bytes, activate)
}

fn switch(dir: &Path, rev: &str, data: &[u8], activate: bool) -> Result<()> {
    if activate {
        ensure!(Table::load(dir)?.1 == rev, "Таблица изменилась");
        atomic(&dir.join("current.json"), data, true)?;
        println!("Таблица обновлена");
    } else {
        println!("Предпросмотр. Для изменения таблицы добавь --activate")
    }
    Ok(())
}

pub fn report(st: &Studio) -> Result<Value> {
    let mut list: Vec<Value> = serde_json::from_slice(&bounded(
        &st.config.root.join("prologue/pilot.json"),
        TABLE_BYTES,
    )?)?;
    let (current, _) = Table::load(&st.config.root.join("live"))?;
    let active = current
        .entries
        .into_iter()
        .filter_map(|r| Some((r.id, r.take?)))
        .collect::<BTreeMap<_, _>>();
    let solo = library::published_solo(st)?;
    for row in &mut list {
        let id = arg(row, "id")?;
        if let Some(edition) = solo.get(id)
            && active.get(id).is_some_and(|h| edition["live"] == *h)
        {
            for key in ["live", "role", "tag", "text", "ratio"] {
                row[key] = edition[key].clone();
            }
            row["adapted"] = json!(false);
            for k in ["asr", "profile", "errors", "output", "words", "peak", "rms"] {
                row[k] = Value::Null;
            }
        }
        row["active"] = json!(
            active
                .get(arg(row, "id")?)
                .is_some_and(|h| h == &row["live"])
        );
    }
    Ok(Value::Array(list))
}

pub fn listen(st: &Studio, id: &str) -> Result<Vec<u8>> {
    let list = report(st)?;
    let item = list
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .context("Нет дубля пролога")?;
    let hash = arg(item, "live")?;
    ensure!(hex(hash, 64));
    let audio = bounded(
        &st.config
            .root
            .join("live/takes")
            .join(format!("{hash}.wav")),
        MAX_SAMPLES as u64 * 2 + 44,
    )?;
    ensure!(blake3::hash(&audio).to_string() == hash);
    Ok(audio)
}

#[test]
fn reviewed_names_do_not_hide_missing_words() {
    let mut row = json!({"label":"INT_PROLO_C_EXIT_L_ALT_1","ratio":1.1,"text":"Уилсон! Где ты?","asr":"wilson где ты"});
    assert!(eligible(&row));
    row["asr"] = json!("wilson ты");
    assert!(!eligible(&row));
}
