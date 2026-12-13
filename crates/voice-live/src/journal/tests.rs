use super::*;

struct Fixture {
    temp: tempfile::TempDir,
    root: PathBuf,
    catalog: Catalog,
    heard: Mutex<Heard>,
    session: Mutex<relay::Session>,
}

impl Host for Fixture {
    fn root(&self) -> &Path {
        &self.root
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
        let root = temp.path().join("voice-studio");
        fs::create_dir_all(root.join("live"))?;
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
            root,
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
fn all_builds_share_events_hidden_picks_frequency_and_discovery() -> Result<()> {
    let st = Fixture::new()?;
    let a = &st.catalog.rows[0].id;
    let b = "b".repeat(24);
    let c = "c".repeat(24);
    let d = "d".repeat(24);
    let live = st.root().join("live");
    let pause = st.temp.path().join("voice-pause-trials/0000000000000001");
    let retake = st.temp.path().join("voice-retake-trials/0000000000000002");
    let stream = st.root().join("acting/ensemble-release/stream");
    let other = st.root().join("acting/story-release-01/stream");
    let pack = st.root().join("acting/trial/pack");
    for dir in [&pause, &retake, &stream, &pack] {
        fs::create_dir_all(dir)?;
    }
    let repeated = hit(a, 1, 1);
    fs::create_dir(live.join("missing-archive"))?;
    fs::write(live.join("missing-archive/42-10.jsonl"), &repeated)?;
    fs::write(live.join("missing.1.jsonl"), hit(&b, 2, 1))?;
    fs::write(live.join("missing.jsonl"), hit(&b, 3, 1) + &repeated)?;
    fs::write(
        pause.join("missing.jsonl"),
        hit(a, 1, 1) + &hit(a, 4, 1) + &hit(&b, 5, 1),
    )?;
    fs::write(retake.join("missing.jsonl"), hit(a, 1, 1) + &hit(a, 1, 2))?;
    fs::write(stream.join("missing.jsonl"), hit(&c, 1, 2) + &hit(&b, 6, 2))?;
    fs::write(pack.join("missing.jsonl"), hit(&c, 1, 2))?;
    for bad in [
        st.temp.path().join("voice-retake-trials/not-a-hash"),
        st.root().join("acting/archive/backup"),
    ] {
        fs::create_dir_all(&bad)?;
        fs::write(bad.join("missing.jsonl"), hit(&d, 10, 4))?;
    }
    let mut cursor = (0, 0);
    assert_eq!(
        discovery_batch(&st, &mut cursor)?
            .into_iter()
            .collect::<HashSet<_>>(),
        HashSet::from([b.clone(), c.clone()])
    );
    let query = json!({"op":"liveStatus","missing":true,"order":"frequency"});
    let first = st.poll(query.clone())?;
    let log = &first["missing"];
    assert_eq!(log["total"], 8);
    assert_eq!(log["unique"], 3);
    assert_eq!(log["builds"].as_array().unwrap().len(), 5);
    assert_eq!(log["items"][0]["id"], b);
    assert_eq!(log["items"][0]["count"], 4);
    assert_eq!(log["items"][1]["count"], 3);
    assert_eq!(log["items"][1]["builds"].as_array().unwrap().len(), 3);
    assert_eq!(log["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(log["sessions"][0]["total"], 3);
    assert_eq!(log["sessions"][1]["total"], 5);
    assert_eq!(first, st.poll(query.clone())?);
    let mut filter = query.clone();
    filter["build"] = json!("retake:0000000000000002");
    assert_eq!(st.poll(filter.clone())?["missing"]["total"], 2);
    filter["pid"] = json!(42);
    filter["session_ms"] = json!(2);
    assert_eq!(st.poll(filter.clone())?["missing"]["total"], 1);
    filter["build"] = json!("../live");
    assert_eq!(st.poll(filter)?["missing"]["buildMissing"], true);
    fs::create_dir_all(&other)?;
    let fresh = other.join("missing.jsonl");
    let split = hit(&d, 10, 3);
    fs::write(&fresh, &split[..4])?;
    assert_eq!(st.poll(query.clone())?["missing"]["skipped"], 1);
    fs::OpenOptions::new()
        .append(true)
        .open(&fresh)?
        .write_all(&split.as_bytes()[4..])?;
    assert_eq!(discovery_batch(&st, &mut cursor)?, std::slice::from_ref(&d));
    assert!(discovery_batch(&st, &mut cursor)?.is_empty());
    let next = st.poll(query.clone())?;
    assert_ne!(first["missingRevision"], next["missingRevision"]);
    assert_eq!(next["missing"]["skipped"], 0);
    assert_eq!(next["waiting"], 4);
    let editor = Author {
        id: "user".into(),
        name: "Тест".into(),
        role: "editor".into(),
    };
    api(&st, &editor, &json!({"op":"missPick","picked":true,"id":d}))?;
    assert!(live.join("picks.json").is_file());
    assert!(!other.join("picks.json").exists());
    set_hidden(&st, &d, true);
    set_hidden(&st, a, true);
    let hidden = st.poll(query.clone())?;
    assert_eq!(hidden["waiting"], 2);
    assert_eq!(hidden["missing"]["total"], 5);
    assert_eq!(hidden["missing"]["selected"], 0);
    assert_eq!(hidden["missing"]["sessions"].as_array().unwrap().len(), 2);
    set_hidden(&st, &d, false);
    assert_eq!(st.poll(query.clone())?["missing"]["selected"], 1);
    fs::write(&fresh, b"")?;
    assert_eq!(st.poll(query.clone())?["waiting"], 2);
    fs::remove_file(stream.join("missing.jsonl"))?;
    assert_eq!(st.poll(query.clone())?["missing"]["total"], 4);
    set_hidden(&st, a, false);
    let rebuilt = st.poll(query.clone())?;
    *st.heard.lock().unwrap() = Heard::default();
    assert_eq!(st.poll(query)?["missing"], rebuilt["missing"]);
    Ok(())
}

#[test]
fn replaces_growing_file_without_losing_other_builds_and_recovers_bad_segment() -> Result<()> {
    let st = Fixture::new()?;
    let source = st.root().join("acting/release");
    fs::create_dir_all(&source)?;
    let live = st.root().join("live/missing.jsonl");
    let a = "a".repeat(24);
    let b = "b".repeat(24);
    let c = "c".repeat(24);
    fs::write(&live, hit(&a, 1, 1))?;
    let q = json!({"op":"liveStatus","missing":true});
    assert_eq!(st.poll(q.clone())?["missing"]["total"], 1);
    fs::create_dir(source.join("stream"))?;
    let file = source.join("stream/missing.jsonl");
    assert_eq!(st.poll(q.clone())?["missing"]["total"], 1);
    fs::write(&file, hit(&b, 2, 1))?;
    assert_eq!(st.poll(q.clone())?["missing"]["total"], 2);
    fs::write(&file, hit(&c, 3, 1) + &hit(&c, 4, 1))?;
    let newest = st.poll(q.clone())?;
    assert_eq!(newest["missing"]["total"], 3);
    assert_eq!(newest["missing"]["items"][0]["id"], c);
    assert_eq!(newest["missing"]["items"][0]["count"], 2);
    fs::OpenOptions::new()
        .write(true)
        .open(&file)?
        .set_len((2 << 20) + 1)?;
    let partial = st.poll(q.clone())?;
    assert_eq!(partial["missing"]["builds"][1]["failed"], true);
    assert_eq!(partial["missing"]["total"], 3);
    fs::write(&file, hit(&a, 1, 1))?;
    let recovered = st.poll(q)?;
    assert_eq!(recovered["missing"]["builds"][1]["failed"], false);
    assert_eq!(recovered["missing"]["total"], 1);
    Ok(())
}

fn story_release(st: &Fixture) -> Result<(PathBuf, Route, String)> {
    let id = &st.catalog.rows[0].id;
    let dir = st.root().join("acting/story-release-01/stream");
    fs::create_dir_all(dir.parent().unwrap())?;
    let data = voice_core::audio::encoded(&vec![100; 960])?;
    let wav = st.root().join("take.wav");
    fs::write(&wav, &data)?;
    let route = Route {
        id: id.clone(),
        samples: 960,
        skip: 0,
        take: Some(blake3::hash(&data).to_string()),
        packets: vec![Packet {
            hash: "a".repeat(64),
            frames: 960,
        }],
        scene: false,
        standalone: false,
    };
    let mut export = stream::Export::new(Some(&dir))?;
    export.append(&route, Some(&wav))?;
    let report = export.finish()?;
    fs::write(dir.join("global-v1.bin"), b"fixture")?;
    Ok((dir, route, report.index.unwrap()))
}

#[test]
fn check_new_release_against_all_history_or_one_session_before_play() -> Result<()> {
    let st = Fixture::new()?;
    let (_dir, mut route, _) = story_release(&st)?;
    let id = &st.catalog.rows[0].id;
    let live_only = "a".repeat(24);
    let neither = "b".repeat(24);
    let live = st.root().join("live");
    let pause = st.temp.path().join("voice-pause-trials/0000000000000001");
    fs::create_dir_all(&pause)?;
    route.id = live_only.clone();
    fs::write(
        live.join("current.json"),
        serde_json::to_vec(&json!({"version":1,"entries":[route]}))?,
    )?;
    fs::write(
        live.join("missing.jsonl"),
        hit(id, 1, 1) + &hit(&live_only, 2, 1),
    )?;
    fs::write(
        pause.join("missing.jsonl"),
        hit(id, 1, 1) + &hit(&neither, 3, 2),
    )?;
    let mut q = json!({"op":"liveStatus","missing":true,"unresolved":true,
        "checkBuild":"stream:story-release-01","ids":[id,live_only,neither]});
    let result = st.poll(q.clone())?;
    let log = &result["missing"];
    assert_eq!(log["total"], 3);
    assert_eq!(log["remaining"], 2);
    assert_eq!(log["buildPublished"], 1);
    assert_eq!(log["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(log["items"][0]["id"], neither);
    assert_eq!(log["items"][1]["id"], live_only);
    assert_eq!(log["items"][1]["inLive"], true);
    assert_eq!(log["selection"][&live_only]["pick"], false);
    assert_eq!(log["selection"][id]["pick"], false);
    assert_eq!(log["selection"][&neither]["pick"], true);
    q["pid"] = json!(42);
    q["session_ms"] = json!(1);
    let by_session = st.poll(q.clone())?;
    assert_eq!(by_session["missing"]["remaining"], 1);
    assert_eq!(by_session["missing"]["items"][0]["id"], live_only);
    q["build"] = json!("pause:0000000000000001");
    let in_pause = st.poll(q.clone())?;
    assert_eq!(in_pause["missing"]["total"], 1);
    assert_eq!(in_pause["missing"]["remaining"], 0);
    assert_eq!(in_pause["waiting"], 2);
    q["checkBuild"] = json!("live");
    let original = st.poll(q.clone())?;
    assert_eq!(original["missing"]["remaining"], 1);
    assert_eq!(original["missing"]["items"][0]["id"], *id);
    assert_eq!(original["missing"]["buildError"], false);
    q["checkBuild"] = json!("../unknown");
    assert_eq!(st.poll(q)?["missing"]["buildError"], true);
    Ok(())
}

#[test]
fn selected_build_uses_its_own_published_ids_without_editing_live() -> Result<()> {
    let st = Fixture::new()?;
    let id = &st.catalog.rows[0].id;
    let (dir, mut route, index) = story_release(&st)?;
    let before = st.poll(json!({"op":"liveStatus","missing":true}))?;
    assert_eq!(
        before["missing"]["builds"][0]["id"],
        "stream:story-release-01"
    );
    assert_eq!(before["missing"]["builds"][0]["total"], 0);
    fs::write(dir.join("missing.jsonl"), hit(id, 1, 1))?;
    let base = json!({"op":"liveStatus","missing":true,"unresolved":true,"ids":[id]});
    assert_eq!(st.poll(base.clone())?["missing"]["remaining"], 1);
    let mut q = base.clone();
    q["build"] = json!("stream:story-release-01");
    let log = st.poll(q.clone())?;
    assert_eq!(log["missing"]["remaining"], 0);
    assert_eq!(log["missing"]["buildPublished"], 1);
    assert_eq!(log["missing"]["selection"][id]["pick"], false);
    assert_eq!(log["waiting"], 1);
    q["unresolved"] = json!(false);
    assert_eq!(st.poll(q.clone())?["missing"]["items"][0]["inBuild"], true);
    fs::write(dir.join(format!("indices/{index}.bin")), b"corrupt")?;
    let invalid = st.poll(q.clone())?;
    assert_eq!(invalid["missing"]["buildError"], true);
    assert_eq!(invalid["missing"]["remaining"], 1);
    let path = dir.join("current.json");
    fs::write(
        &path,
        serde_json::to_vec(&json!({"version":1,"entries":[&route]}))?,
    )?;
    assert_eq!(st.poll(q.clone())?["missing"]["remaining"], 0);
    route.take = None;
    fs::write(
        &path,
        serde_json::to_vec(&json!({"version":1,"entries":[&route]}))?,
    )?;
    assert_eq!(st.poll(q)?["missing"]["remaining"], 1);
    assert!(!st.root().join("live/current.json").exists());
    Ok(())
}

#[test]
#[ignore = "read-only check of the configured local miss journals"]
fn configured_misses_summary() -> Result<()> {
    let paths = voice_core::paths::Paths::load()?;
    configure_engine(&paths.inspector)?;
    let root = paths.bench.join("voice-studio");
    let live = root.join("live");
    ensure!(live.is_dir(), "Не найден локальный каталог live");
    let hidden: HashSet<_> = voice_project::catalog::load_project(&root)?
        .into_iter()
        .filter_map(|(id, r)| r.hidden.then_some(id))
        .collect();
    let mut c = Cache::default();
    let start = Instant::now();
    c.refresh(&live)?;
    let cold = start.elapsed();
    let start = Instant::now();
    c.refresh(&live)?;
    let warm = start.elapsed();
    let sessions = |counts: &voice_project::misses::Counts| {
        counts
            .sessions
            .values()
            .filter(|s| s.visible(&hidden).next().is_some())
            .count()
    };
    eprintln!(
        "Первое чтение {cold:?}, повтор {warm:?}. Скрыто в проекте {}",
        hidden.len()
    );
    for (name, build) in &c.journal.builds {
        let totals = &build.counts.all;
        if totals.rows.is_empty()
            && !build.failed
            && build.skipped() == 0
            && !build.dir.join("global-v1.bin").is_file()
        {
            continue;
        }
        let edition = if name == "live" {
            None
        } else {
            c.releases.read(name, build)?
        };
        let waiting = totals
            .visible(&hidden)
            .filter(|(id, _)| {
                !c.active.contains(*id) && !edition.is_some_and(|ids| ids.contains(*id))
            })
            .count();
        eprintln!(
            "{name} · {} событий · {} реплик · {} без подмены · {} сеансов · {} дублей в сборке · {} повреждённых · ошибка чтения {}",
            totals.session_stats(&hidden).0,
            totals.visible(&hidden).count(),
            waiting,
            sessions(&build.counts),
            if name == "live" {
                c.active.len()
            } else {
                edition.map_or(0, HashSet::len)
            },
            build.skipped(),
            build.failed
        );
        if let Some(table) = edition {
            let remaining = c
                .journal
                .merged
                .all
                .visible(&hidden)
                .filter(|(id, _)| !table.contains(*id))
                .count();
            eprintln!("  Вся история · {remaining} без подмены в {name}");
        }
    }
    let total = &c.journal.merged.all;
    eprintln!(
        "Все сборки · {} событий · {} реплик · {} без подмены live · {} сеансов",
        total.session_stats(&hidden).0,
        total.visible(&hidden).count(),
        total
            .visible(&hidden)
            .filter(|(id, _)| !c.active.contains(*id))
            .count(),
        sessions(&c.journal.merged)
    );
    Ok(())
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
    let mut page = |query| cache.page(st.catalog(), &hidden, &query);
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
            .builds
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
