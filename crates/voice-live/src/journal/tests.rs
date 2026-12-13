use super::*;

struct Fixture {
    temp: tempfile::TempDir,
    catalog: Catalog,
    heard: Mutex<Heard>,
    session: Mutex<relay::Session>,
}

impl Host for Fixture {
    fn root(&self) -> &Path {
        self.temp.path()
    }
    fn catalog(&self) -> &Catalog {
        &self.catalog
    }
    fn heard(&self) -> &Mutex<Heard> {
        &self.heard
    }
    fn session(&self) -> &Mutex<relay::Session> {
        &self.session
    }
    fn project(&self) -> &Mutex<Project> {
        unreachable!()
    }
    fn library(&self) -> &Mutex<library::Library> {
        unreachable!()
    }
    fn take_path(&self, _: &str, _: &str, _: bool) -> Result<PathBuf> {
        unreachable!()
    }
    fn update(&self, _: &str, _: impl FnOnce(&mut Entry) -> Result<()>) -> Result<()> {
        unreachable!()
    }
}

impl Fixture {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("voices.tsv");
        fs::create_dir(temp.path().join("live"))?;
        fs::write(
            &path,
            concat!(
                "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k\n",
                "single\tw\ts\tLABEL\tLucia\tВсё хорошо\tFine\ta\tb\tc\t1\t1\tOpus-mono\t48000\n"
            ),
        )?;
        Ok(Self {
            catalog: Catalog::load(&path)?,
            temp,
            heard: Mutex::default(),
            session: Mutex::default(),
        })
    }

    fn poll(&self, args: Value) -> Result<Value> {
        api(
            self,
            &Author {
                id: "guest".into(),
                name: "guest".into(),
                role: "reviewer".into(),
            },
            &args,
        )
    }
}

fn hit(id: &str, seq: usize, session_ms: u64) -> String {
    format!(
        "{}\n",
        json!({"pid":42,"session_ms":session_ms,"id":id,"seq":seq,"at_ms":seq})
    )
}

#[test]
fn frequency_selection_and_restart_preserve_session_counts() -> Result<()> {
    let st = Fixture::new()?;
    let dir = st.root().join("live");
    let a = "a".repeat(24);
    let b = "b".repeat(24);
    let c = "c".repeat(24);
    fs::write(dir.join("missing.1.jsonl"), hit(&a, 1, 1) + &hit(&a, 2, 1))?;
    fs::write(
        dir.join("missing.jsonl"),
        hit(&a, 2, 1) + &hit(&b, 3, 2) + &hit(&c, 4, 2),
    )?;
    let mut cursor = (0, 0);
    assert_eq!(discovery_batch(&st, &mut cursor)?.len(), 3);
    assert!(discovery_batch(&st, &mut cursor)?.is_empty());
    let mut q = json!({"op":"liveStatus","missing":true,"order":"frequency","limit":2});
    let first = st.poll(q.clone())?;
    assert_eq!(first["waiting"], 3);
    assert_eq!(first["missing"]["items"][0]["id"], a);
    assert_eq!(first["missing"]["items"][1]["id"], c);
    q["offset"] = json!(2);
    assert_eq!(st.poll(q.clone())?["missing"]["items"][0]["id"], b);
    q["offset"] = json!(0);
    q["order"] = json!("recent");
    assert_eq!(st.poll(q.clone())?["missing"]["items"][0]["id"], c);
    let pick = json!({"op":"missPick","id":a,"picked":true});
    assert!(st.poll(pick.clone()).is_err());
    let editor = Author {
        id: "user".into(),
        role: "editor".into(),
        name: "Тест".into(),
    };
    api(&st, &editor, &pick)?;
    *st.heard.lock().unwrap() = Heard::default();
    q["picked"] = json!(true);
    let p = st.poll(q.clone())?;
    assert_eq!(p["missing"]["selected"], 1);
    assert_eq!(p["missing"]["items"][0]["pickedBy"], "Тест");
    q["pid"] = json!(42);
    q["session_ms"] = json!(2);
    assert_eq!(st.poll(q.clone())?["missing"]["matched"], 0);
    api(
        &st,
        &editor,
        &json!({"op":"missPick","id":a,"picked":false}),
    )?;
    assert!(
        api(
            &st,
            &editor,
            &json!({"op":"missPick","id":"d".repeat(24),"picked":true})
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn bulk_picks_skip_hidden_published_and_existing_without_stealing_credit() -> Result<()> {
    let st = Fixture::new()?;
    let dir = st.root().join("live");
    let [a, b, c, d, absent] = ["a", "b", "c", "d", "e"].map(|s| s.repeat(24));
    fs::write(
        dir.join("missing.jsonl"),
        hit(&a, 1, 1) + &hit(&b, 2, 1) + &hit(&c, 3, 1) + &hit(&d, 4, 1),
    )?;
    fs::write(
        dir.join("picks.json"),
        json!({a.clone(): "Первый"}).to_string(),
    )?;
    set_hidden(&st, &c, true);
    let cache = st.heard.lock().unwrap().journal.clone();
    cache.lock().unwrap().active.insert(d.clone());
    let author = Author {
        id: "x".into(),
        name: "Второй".into(),
        role: "editor".into(),
    };
    let mut request = json!({"op":"missPick","picked":true,"ids":[a,b,b,c,d,absent]});
    assert!(st.poll(request.clone()).is_err());
    assert_eq!(api(&st, &author, &request)?, json!({"accepted":[b]}));
    let saved = fs::read(dir.join("picks.json"))?;
    assert_eq!(
        serde_json::from_slice::<Value>(&saved)?,
        json!({a.clone():"Первый",b:"Второй"})
    );
    assert_eq!(api(&st, &author, &request)?, json!({"accepted":[]}));
    let filtered =
        st.poll(json!({"op":"liveStatus","missing":true,"ids":[a,c,d,absent],"search":"nomatch"}))?;
    let selection = &filtered["missing"]["selection"];
    assert_eq!(filtered["missing"]["matched"], 0);
    assert_eq!(selection[&a]["pick"], false);
    assert_eq!(selection[&d]["pick"], false);
    assert!(selection[&c].is_null() && selection[&absent].is_null());
    for bad in [json!([]), json!([c, "bad"]), json!(vec![&d; 1001])] {
        request["ids"] = bad;
        assert!(api(&st, &author, &request).is_err());
    }
    assert_eq!(fs::read(dir.join("picks.json"))?, saved);
    Ok(())
}

#[test]
fn recognition_reserves_only_untranscribed_originals_and_releases_on_drop() -> Result<()> {
    let mut st = Fixture::new()?;
    let row = &mut st.catalog.rows[0];
    let id = row.id.clone();
    row.ambient = Some("fixture".into());
    row.ru.clear();
    row.en.clear();
    let other = "e".repeat(24);
    fs::write(
        st.root().join("live/missing.jsonl"),
        hit(&id, 1, 1) + &hit(&other, 2, 1),
    )?;
    let mut author = Author {
        id: "a".into(),
        name: "А".into(),
        role: "reviewer".into(),
    };
    let request = json!({"ids":[id,other,id]});
    assert!(Originals::reserve(&st, &author, &request).is_err());
    author.role = "editor".into();
    let status = || st.poll(json!({"op":"liveStatus","missing":true,"search":id}));
    let before = status()?;
    assert_eq!(before["missing"]["items"][0]["recognition"], "available");
    let batch = Originals::reserve(&st, &author, &request)?;
    assert_eq!(batch.ids(), std::slice::from_ref(&id));
    assert!(
        Originals::reserve(&st, &author, &json!({"id":id}))?
            .ids()
            .is_empty()
    );
    let pending = status()?;
    assert_ne!(before["missingRevision"], pending["missingRevision"]);
    assert_eq!(pending["missing"]["items"][0]["recognition"], "pending");
    drop(batch);
    assert_eq!(status()?["missing"]["items"][0]["recognition"], "available");
    set_hidden(&st, &id, true);
    assert!(Originals::reserve(&st, &author, &request)?.ids().is_empty());
    set_hidden(&st, &id, false);
    st.catalog.rows[0]
        .original_text
        .set("уже есть".into())
        .unwrap();
    assert!(Originals::reserve(&st, &author, &request)?.ids().is_empty());
    Ok(())
}

#[test]
fn appends_and_rotations_preserve_opening_gaps_with_or_without_studio() -> Result<()> {
    let st = Fixture::new()?;
    let dir = st.root().join("live");
    let archive = dir.join("missing-archive");
    fs::create_dir(&archive)?;
    let older = dir.join("missing.1.jsonl");
    let newest = dir.join("missing.jsonl");
    let first = &st.catalog.rows[0].id;
    let second = "1".repeat(24);
    let third = "2".repeat(24);
    let split = hit(&second, 2, 1);
    fs::write(&newest, hit(first, 1, 1) + &split[..3])?;
    let query = json!({"op":"liveStatus","missing":true});
    let log = &st.poll(query.clone())?["missing"];
    assert_eq!(log["total"], 1);
    assert_eq!(log["skipped"], 1);
    fs::OpenOptions::new()
        .append(true)
        .open(&newest)?
        .write_all(&split.as_bytes()[3..])?;
    assert_eq!(st.poll(query.clone())?["missing"]["skipped"], 0);
    fs::rename(&newest, &older)?;
    fs::write(&newest, split + &hit(&third, 3, 1))?;
    assert_eq!(unresolved_misses(&st)?.len(), 3);
    fs::rename(&older, archive.join("444-1000.jsonl"))?;
    fs::rename(&newest, &older)?;
    fs::write(&newest, hit(first, 4, 1))?;
    fs::rename(&older, archive.join("111-2000.jsonl"))?;
    fs::rename(&newest, &older)?;
    fs::write(&newest, hit(first, 1, 9))?;
    let log = &st.poll(query.clone())?["missing"];
    assert_eq!(log["total"], 5);
    assert_eq!(log["unique"], 3);
    assert_eq!(log["items"][0]["count"], 3);
    let ordered = unresolved_misses(&st)?
        .into_iter()
        .map(|h| h.id)
        .collect::<Vec<_>>();
    assert_eq!(ordered, [first.clone(), second, third]);
    *st.heard.lock().unwrap() = Heard::default();
    assert_eq!(st.poll(query)?["missing"], *log);
    Ok(())
}

#[test]
fn search_and_session_filter_precede_pagination_even_for_reused_pid() -> Result<()> {
    let st = Fixture::new()?;
    let dir = st.root().join("live");
    let id = &st.catalog.rows[0].id;
    let mut bytes = hit(id, 1, 1) + &hit(id, 1, 2);
    for seq in 2..=253 {
        bytes.push_str(&hit(&format!("{seq:024x}"), seq, 2));
    }
    fs::write(dir.join("missing.jsonl"), bytes)?;
    let mut cache = Cache::default();
    cache.refresh(&dir)?;
    let hidden = HashSet::new();
    let page = |query| cache.page(st.catalog(), &hidden, &query);
    let last = page(json!({"offset":250,"limit":50,"pid":42,"session_ms":2}))?;
    assert_eq!(last["matched"], 253);
    assert_eq!(last["items"].as_array().unwrap().len(), 3);
    assert_eq!(last["items"][2]["id"], *id);
    assert_eq!(last["items"][2]["count"], 1);
    assert_eq!(page(json!({"pid":42,"session_ms":1}))?["total"], 1);
    for search in ["Люсия", "ВСЕ хороШО", "LUCIA", "Label", id] {
        let log = page(json!({"search":search,"offset":500}))?;
        assert_eq!(log["offset"], 0);
        if search == "Люсия" {
            assert_eq!(log["matched"], 0);
        } else {
            assert_eq!(log["items"][0]["count"], 2);
        }
    }
    cache.active.insert(id.clone());
    let log = cache.page(
        st.catalog(),
        &hidden,
        &json!({"search":"label","unresolved":true}),
    )?;
    assert_eq!(log["matched"], 0);
    assert_eq!(log["remaining"], 252);
    Ok(())
}

#[test]
fn monitor_checks_header_only_and_plain_status_keeps_journal_cold() -> Result<()> {
    let st = Fixture::new()?;
    let dir = st.root().join("live");
    fs::write(dir.join("missing.jsonl"), hit(&st.catalog.rows[0].id, 1, 1))?;
    fs::write(dir.join("current.json"), "invalid")?;
    let mut binary = vec![0; 80];
    binary[..8].copy_from_slice(b"VSGLOB01");
    binary[8] = 1;
    binary[12] = 1;
    fs::write(dir.join("global-v1.bin"), &binary)?;
    fs::write(
        dir.join("global-v1.json"),
        json!({"version":1,"eligible":2,"covered":1,"anchors":1,"hash":"0".repeat(64)}).to_string(),
    )?;
    let plain = st.poll(json!({"op":"liveStatus"}))?;
    assert!(plain.get("globalIndex").is_none());
    assert!(plain.get("missingRevision").is_none());
    let monitor = json!({"op":"liveStatus","monitor":true});
    let summary = st.poll(monitor.clone())?;
    assert_eq!(summary["globalIndex"]["covered"], 1);
    assert_eq!(summary["session"]["global_lines"], Value::Null);
    assert!(
        st.heard
            .lock()
            .unwrap()
            .journal
            .lock()
            .unwrap()
            .journal
            .segments
            .is_empty()
    );
    fs::write(dir.join("global-v1.bin"), &binary[..48])?;
    assert_eq!(st.poll(monitor)?["globalIndex"]["error"], true);
    Ok(())
}

#[test]
fn heard_history_separates_interrupted_tail_and_serializes_writers() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("story-heard.txt");
    fs::write(&path, b"partial")?;
    std::thread::scope(|scope| {
        for i in 1..=8 {
            let path = &path;
            scope.spawn(move || append_heard(path, &format!("{i:024x}")).unwrap());
        }
    });
    let text = fs::read_to_string(path)?;
    assert!(text.starts_with("partial\n"));
    assert_eq!(
        text.lines()
            .skip(1)
            .filter(|id| hex(id, 24))
            .collect::<HashSet<_>>()
            .len(),
        8
    );
    Ok(())
}

#[test]
#[ignore = "local timing probe with synthetic data"]
fn journal_timings() -> Result<()> {
    let st = Fixture::new()?;
    let dir = st.root().join("live");
    let archive = dir.join("missing-archive");
    fs::create_dir(&archive)?;
    let mut table = br#"{"version":1,"entries":[]}"#.to_vec();
    table.resize(15 << 20, b' ');
    fs::write(dir.join("current.json"), table)?;
    for segment in 0..10 {
        let mut bytes = String::new();
        for seq in segment * 10_000..(segment + 1) * 10_000 {
            bytes.push_str(&hit(&format!("{:024x}", seq % 20_000), seq, 1));
        }
        let file = match segment {
            9 => dir.join("missing.jsonl"),
            8 => dir.join("missing.1.jsonl"),
            _ => archive.join(format!("23-{segment}.jsonl")),
        };
        fs::write(file, bytes)?;
    }
    for label in ["last", "marked"] {
        fs::write(
            dir.join(format!("{label}.json")),
            json!({"id":st.catalog.rows[0].id,"seq":1,"at_ms":1,"replaced":false}).to_string(),
        )?;
    }
    for monitor in [false, true] {
        let start = Instant::now();
        for _ in 0..1000 {
            st.poll(json!({"op":"liveStatus","monitor":monitor}))?;
        }
        eprintln!(
            "status monitor={monitor}: {:?}/poll",
            start.elapsed() / 1000
        );
    }
    let page = json!({"op":"liveStatus","missing":true,"limit":50});
    let start = Instant::now();
    let result = st.poll(page.clone())?;
    eprintln!("first page: {:?}", start.elapsed());
    assert_eq!(result["missing"]["total"], 100_000);
    assert_eq!(result["missing"]["unique"], 20_000);
    fs::OpenOptions::new()
        .append(true)
        .open(dir.join("missing.jsonl"))?
        .write_all(hit(&st.catalog.rows[0].id, 100_001, 1).as_bytes())?;
    let start = Instant::now();
    let result = st.poll(page)?;
    eprintln!("append + page: {:?}", start.elapsed());
    assert_eq!(result["missing"]["total"], 100_001);
    Ok(())
}
