//! Whole editor transactions against a throwaway catalogue. No installation,
//! model, network, global environment changes or real profile required.
use crate::{
    audio,
    catalog::{self, Config, Take},
    editor::{self, Fragment, Montage, RecipeExt},
    studio::{Job, Studio},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::Cursor,
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use voice_core::archive::Tools;

const BASE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PART: &str = "cccccccccccccccccccccccccccccccc";
const ABSENT: &str = "dddddddddddddddddddddddddddddddd";
const LEN: usize = 24000;

#[test]
fn cli_and_server_do_not_compete_for_the_queue() -> Result<()> {
    let f = Fixture::new()?;
    let config = &f.studio.config;
    let cli = Studio::for_cli(Config {
        root: config.root.clone(),
        index: config.index.clone(),
        tools: Tools {
            cli: config.tools.cli.clone(),
            game: config.tools.game.clone(),
            inspector: config.tools.inspector.clone(),
        },
    })?;
    assert!(cli.score().is_err());
    assert!(cli.jobs.lock().unwrap().is_empty());
    assert!(f.studio.jobs.lock().unwrap().is_empty());
    Ok(())
}

fn wav(path: &Path, samples: &[i16]) -> Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    let mut writer = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for &s in samples {
        writer.write_sample(s)?;
    }
    writer.finalize()?;
    Ok(())
}

fn fragment() -> Value {
    json!({"base":BASE, "engine":"ZONOS3-Mini", "text":"Ровно три слова",
        "style":"спокойно","reference":"base","start":7000,"end":10000})
}

#[test]
fn owner_can_trash_and_restore_unused_take() -> Result<()> {
    let f = Fixture::new()?;
    let st = &f.studio;
    let access = crate::team::Access::new(&st.config.root, false, 7642)?;
    let owner = crate::team::Author {
        id: "owner".into(),
        role: "owner".into(),
        name: "Режиссёр".into(),
    };
    let editor = crate::team::Author {
        id: "other".into(),
        role: "editor".into(),
        name: "Монтажёр".into(),
    };
    let call = |actor: &crate::team::Author, op: &str, take: &str| {
        let value = json!({"op":op,"id":f.line,"take":take,"filter":"trash"});
        crate::api(st, &value, None, &access, actor)
    };
    assert!(call(&editor, "trashTake", OTHER).is_err());
    assert!(call(&owner, "trashTake", BASE).is_err());
    call(&owner, "trashTake", OTHER)?;
    assert!(call(&owner, "trashTake", OTHER).is_err());
    let data = call(&owner, "line", "")?;
    assert_eq!(data["entry"]["selected"], BASE);
    assert_eq!(data["entry"]["takes"].as_array().unwrap().len(), 1);
    assert_eq!(data["trash"][0]["id"], OTHER);
    assert_eq!(call(&owner, "list", "")?["count"], 1);
    assert_eq!(call(&editor, "line", "")?["trash"], json!([]));
    assert!(call(&editor, "restoreTake", OTHER).is_err());
    assert_eq!(
        catalog::load_project(&st.config.root)?[&f.line].trash[0].id,
        OTHER
    );
    f.check_sources()?;
    call(&owner, "restoreTake", OTHER)?;
    assert_eq!(call(&owner, "list", "")?["count"], 0);
    let project = catalog::load_project(&st.config.root)?;
    let entry = &project[&f.line];
    assert_eq!(entry.takes.len(), 2);
    assert_eq!(entry.selected.as_deref(), Some(BASE));
    assert!(entry.trash.is_empty());
    assert_eq!(entry.history.last().unwrap().kind, "restoreTake");
    f.check_sources()?;
    Ok(())
}
struct Fixture {
    studio: Arc<Studio>,
    line: String,
    base: Vec<i16>,
    other: Vec<i16>,
    part: Vec<i16>,
    _temp: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let index = root.join("voices.tsv");
        fs::write(
            &index,
            concat!(
                "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k\n",
                "single\tTEST_01\t00000001\tTEST_A\tA\tТест\tTest\taudio.rpf\tbank\ta.awc\t0x0000000000000001/0x0000000000000002\t1\tOpus-mono\t24000\n",
                "single\tTEST_02\t00000002\tTEST_B\tB\tТест два\tTest two\taudio.rpf\tbank\tb.awc\t0x0000000000000001/0x0000000000000003\t1\tOpus-mono\t24000\n",
            ),
        )?;
        let studio = Studio::new(Config {
            index,
            root: root.to_owned(),
            tools: Tools {
                cli: root.join("unused-cli.exe"),
                game: root.join("absent-game"),
                inspector: root.join("unused-victory.exe"),
            },
        })?;
        let line = studio.catalog.default.clone();
        let dir = studio.folder(&line)?;
        let mut base: Vec<i16> = (0..LEN).map(|i| (i % 991) as i16 + 500).collect();
        base[13000..16000].fill(0);
        let other: Vec<i16> = (0..LEN).map(|i| -4000 - (i % 587) as i16).collect();
        let part: Vec<i16> = (0..5000).map(|i| 8000 + 2 * (i % 131) as i16).collect();
        wav(&dir.join("original.wav"), &base)?;
        let mut takes = vec![];
        for (id, pcm) in [(BASE, &base), (OTHER, &other)] {
            wav(&studio.take_path(&line, id, false)?, pcm)?;
            let take: Take = serde_json::from_value(json!({
                "id":id, "source":"WAV", "draft":{"text":"Черновой текст","actor":"Мария"},
                "metrics":audio::measure(pcm), "created":1, "raw_ms":500,
                "ratio":1., "gain":0., "offset":0
            }))?;
            takes.push(take);
        }
        studio.update(&line, |entry| {
            entry.takes = takes;
            entry.selected = Some(BASE.into());
            Ok(())
        })?;
        let folder = dir.join("parts").join(PART);
        wav(&folder.join("part.wav"), &part)?;
        fs::write(
            folder.join("part.json"),
            serde_json::to_vec(&json!({
                "id":PART,"request":fragment(),"created":3,"seconds":part.len() as f64/48000.,"transcript":null
            }))?,
        )?;
        Ok(Self {
            studio,
            line,
            base,
            other,
            part,
            _temp: temp,
        })
    }

    fn check_sources(&self) -> Result<()> {
        let st = &self.studio;
        assert_eq!(audio::read(&st.original(&self.line)?)?, self.base);
        assert_eq!(
            audio::read(&st.take_path(&self.line, BASE, false)?)?,
            self.base
        );
        assert_eq!(
            audio::read(&st.take_path(&self.line, OTHER, false)?)?,
            self.other
        );
        assert_eq!(
            audio::read(&editor::part_path(st, &self.line, PART)?)?,
            self.part
        );
        Ok(())
    }

    fn playback(&self, recipe: &Value) -> Result<(Montage, Vec<u8>)> {
        let packet = editor::preview(&self.studio, &self.line, &json!({"recipe":recipe}))?;
        let end = 4 + u32::from_le_bytes(packet[..4].try_into()?) as usize;
        let meta: Montage = serde_json::from_slice(&packet[4..end])?;
        let bytes = packet[end..].to_vec();
        assert_eq!(meta.digest, blake3::hash(&bytes).to_hex().to_string());
        Ok((meta, bytes))
    }

    fn publish(&self, recipe: &Value, digest: &str) -> Result<Job> {
        let key = self.studio.queue_montage(
            &self.line,
            &json!({
                "recipe":recipe,"text":"  Готовая фраза  ","digest":digest
            }),
        )?;
        let started = Instant::now();
        loop {
            let job = self
                .studio
                .jobs
                .lock()
                .unwrap()
                .iter()
                .find(|job| job.key == key)
                .cloned()
                .context("Задание пропало из очереди")?;
            if matches!(job.state.as_str(), "done" | "failed") {
                return Ok(job);
            }
            ensure!(
                started.elapsed() < Duration::from_secs(10),
                "Зависло задание {}",
                job.state
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn expect_failed_publish(&self, recipe: &Value, digest: &str) -> Result<()> {
        let st = &self.studio;
        let line = &self.line;
        let files = || -> Result<_> {
            let mut paths = fs::read_dir(st.folder(line)?)?
                .map(|entry| entry.map(|file| file.path()))
                .collect::<Result<Vec<_>, _>>()?;
            paths.sort();
            Ok(paths)
        };
        let before = files()?;
        let job = self.publish(recipe, digest)?;
        assert_eq!(job.state, "failed", "{}", job.message);
        assert!(job.path.is_none());
        assert_eq!(files()?, before, "Остались файлы отменённого монтажа");
        assert_eq!(st.project.lock().unwrap()[line].takes.len(), 2);
        assert_eq!(catalog::load_project(&st.config.root)?[line].takes.len(), 2);
        Ok(())
    }
}

fn layered() -> Value {
    json!({"base":BASE, "steps":[
        {"edit":{"mode":"replace","start":2000,"end":5000,"src_start":7000,"src_end":10000,"fade":48},
         "donor":format!("take:{OTHER}"),"note":"Из другого дубля"},
        {"edit":{"mode":"replace","start":7000,"end":10000,"src_start":1000,"src_end":4000,"fade":48},
         "donor":format!("part:{PART}")},
        {"edit":{"mode":"adjust","start":7700,"end":8100,"gain":-6.020599913279624,"fade":48}},
        {"edit":{"mode":"move","start":3000,"end":4000,"offset":10500,"fade":48}},
        {"edit":{"mode":"mute","start":17000,"end":18000,"fade":48}}
    ]})
}

#[test]
fn preview_and_queued_take_have_identical_bytes_and_preserve_sources() -> Result<()> {
    let f = Fixture::new()?;
    let st = &f.studio;
    let line = &f.line;
    let recipe = layered();
    let (meta, bytes) = f.playback(&recipe)?;
    assert_eq!(meta.reports.len(), 5);
    assert_eq!(meta.recipe.steps[0].note, "Из другого дубля");
    assert!(meta.recipe.steps[1].note.is_empty());
    assert_eq!(
        (meta.reports[3].dst_start, meta.reports[3].dst_end),
        (13500, 14500)
    );
    let mut wav = hound::WavReader::new(Cursor::new(&bytes))?;
    assert_eq!(
        (
            wav.spec().channels,
            wav.spec().sample_rate,
            wav.spec().bits_per_sample
        ),
        (1, 48000, 16)
    );
    let pcm: Vec<i16> = wav.samples().collect::<Result<_, _>>()?;
    assert_eq!(pcm.len(), LEN);
    assert_eq!(pcm[2400], f.other[7400]);
    assert_eq!(pcm[3500], 0);
    assert_eq!(pcm[14000], f.other[8500]); // Move the result of edit #1, not the initial track.
    assert_eq!(pcm[7400], f.part[1400]);
    assert_eq!(pcm[7900], f.part[1900] / 2); // Edit #3 operates on the inserted part.
    assert_eq!(pcm[17500], 0);
    for region in [0..2000, 5000..7000, 10000..13500, 14500..17000, 18000..LEN] {
        assert_eq!(pcm[region.clone()], f.base[region]);
    }
    assert_eq!(st.project.lock().unwrap()[line].takes.len(), 2);
    let job = f.publish(&recipe, &meta.digest)?;
    assert_eq!(job.state, "done", "{}", job.message);
    for raw in [false, true] {
        assert_eq!(fs::read(st.take_path(line, &job.key, raw)?)?, bytes);
    }
    let project = catalog::load_project(&st.config.root)?;
    assert_eq!(project[line].takes.len(), 3);
    assert_eq!(project[line].selected.as_deref(), Some(BASE));
    let new = &project[line].takes[2];
    assert_eq!(new.id, job.key);
    assert_eq!(new.draft.text, "Готовая фраза");
    assert_eq!(new.draft.actor, "Мария");
    assert_eq!(new.metrics.samples, LEN);
    let saved = new.montage.as_ref().unwrap();
    assert_eq!(saved.digest, meta.digest);
    assert_eq!(saved.recipe.steps.len(), 5);
    assert_eq!(f.playback(&serde_json::to_value(&saved.recipe)?)?.1, bytes);
    let existing = st.take_path(line, BASE, false)?;
    assert!(meta.recipe.render(st, line, &existing).is_err());
    f.check_sources()
}

#[test]
fn wrong_digest_or_changed_edit_never_publishes() -> Result<()> {
    let f = Fixture::new()?;
    let recipe = layered();
    let (meta, _) = f.playback(&recipe)?;
    let mut typo = meta.digest.clone();
    typo.replace_range(..1, if typo.starts_with('0') { "1" } else { "0" });
    let mut changed = recipe.clone();
    changed["steps"][4]["edit"]["end"] = json!(18500);
    f.expect_failed_publish(&recipe, &typo)?;
    f.expect_failed_publish(&changed, &meta.digest)?;
    f.check_sources()
}

#[test]
fn donor_changed_since_preview_and_silent_mix_leave_no_take() -> Result<()> {
    let mut f = Fixture::new()?;
    let recipe = layered();
    let (meta, _) = f.playback(&recipe)?;
    f.part[1400] += 1;
    wav(&editor::part_path(&f.studio, &f.line, PART)?, &f.part)?;
    assert_ne!(f.playback(&recipe)?.0.digest, meta.digest);
    f.expect_failed_publish(&recipe, &meta.digest)?;

    let mute = json!({"base":BASE, "steps":[{"edit":{"mode":"mute","start":0,"end":LEN}}]});
    let (silent, _) = f.playback(&mute)?;
    f.expect_failed_publish(&mute, &silent.digest)?;
    f.check_sources()
}

#[test]
fn malformed_recipes_and_foreign_ids_fail_before_publication() -> Result<()> {
    let f = Fixture::new()?;
    let st = &f.studio;
    let line = &f.line;
    let valid = layered();
    let one = valid["steps"][0].clone();
    for broken in [
        json!({"base":BASE,"steps":[]}),
        json!({"base":BASE,"steps":vec![one.clone();65]}),
        json!({"base":"../unsafe","steps":[one]}),
        json!({"base":ABSENT,"steps":[one]}),
        json!({"base":BASE,"steps":[{"edit":{"mode":"mute","start":10,"end":10}}]}),
        json!({"base":BASE,"steps":[{"edit":{"mode":"adjust","start":10,"end":LEN+1}}]}),
        json!({"base":BASE,"steps":[{"edit":{"mode":"unknown","start":1,"end":40}}]}),
        json!({"base":BASE,"steps":[{"edit":{"mode":"mute","start":1,"end":40},"donor":format!("take:{OTHER}")}]}),
    ] {
        assert!(f.playback(&broken).is_err(), "{broken}");
    }
    // A real file with a valid-looking ID but no project entry is not an allowed donor.
    wav(&st.take_path(line, ABSENT, false)?, &f.other)?;
    for donor in [
        "".to_string(),
        "part:../outside".into(),
        "take:../outside".into(),
        format!("part:{ABSENT}"),
        format!("take:{ABSENT}"),
        format!("invalid:{OTHER}"),
    ] {
        let mut broken = valid.clone();
        broken["steps"][0]["donor"] = json!(donor);
        assert!(f.playback(&broken).is_err());
    }
    assert!(editor::part_path(st, &st.catalog.rows[1].id, PART).is_err());
    assert!(editor::part_path(st, "not-a-line", PART).is_err());
    for (text, digest) in [
        ("Текст", "0".repeat(63)),
        ("Текст", "x".repeat(64)),
        ("  ", "0".repeat(64)),
    ] {
        assert!(
            st.queue_montage(line, &json!({"recipe":valid,"text":text,"digest":digest}))
                .is_err()
        );
    }
    assert!(st.jobs.lock().unwrap().is_empty());
    f.check_sources()
}

#[test]
fn contextual_fragment_boundaries_are_word_indices() -> Result<()> {
    let f = Fixture::new()?;
    let mut data = fragment();
    data["context"] = json!([1, 3]);
    serde_json::from_value::<Fragment>(data.clone())?.check(&f.studio, &f.line)?;
    for (key, value) in [
        ("context", json!([2, 2])),
        ("context", json!([0, 4])),
        ("text", json!("  ")),
        ("engine", json!("undefined")),
        ("reference", json!("../other")),
        ("base", json!(ABSENT)),
        ("start", json!(10000)),
        ("end", json!(LEN + 1)),
        ("style", json!("я".repeat(501))),
    ] {
        let mut bad = data.clone();
        bad[key] = value;
        assert!(
            f.studio
                .queue_fragment(&f.line, &json!({"fragment":bad}))
                .is_err(),
            "{key}"
        );
    }
    assert!(f.studio.jobs.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn idle_worker_does_not_keep_studio_alive() -> Result<()> {
    let f = Fixture::new()?;
    let weak = Arc::downgrade(&f.studio);
    drop(f.studio);
    assert!(
        weak.upgrade().is_none(),
        "Заблокированный получатель канала удерживает Studio"
    );
    Ok(())
}
#[test]
fn separate_edit_sessions_do_not_replace_approved_audio() -> Result<()> {
    let f = Fixture::new()?;
    let st = &f.studio;
    let call = |args: &Value| editor::draft(st, &f.line, args);
    let load = json!({"base":BASE});
    assert_eq!(call(&load)?, Value::Null);
    let mut payload = json!({"base":BASE,"data":{"steps":layered()["steps"],"index":2,"selection":[123,2000],"text":"Черновой текст"}});
    call(&payload)?;
    let snapshot = call(&load)?;
    assert_eq!(snapshot["index"], 2);
    assert_eq!(snapshot["steps"][0]["note"], "Из другого дубля");
    assert_eq!(call(&json!({"base":OTHER}))?, Value::Null);
    payload["data"]["selection"] = json!([999, 5]);
    assert!(call(&payload).is_err());
    assert_eq!(call(&load)?, snapshot);
    let project = catalog::load_project(&st.config.root)?;
    assert_eq!(project[&f.line].selected.as_deref(), Some(BASE));
    f.check_sources()
}
#[test]
fn wav_drop_generates_only_a_fragment() -> Result<()> {
    let f = Fixture::new()?;
    let st = &f.studio;
    let input = fs::read(st.take_path(&f.line, OTHER, false)?)?;
    assert!(
        st.import_part(
            &f.line,
            &json!({"fragment":fragment()}),
            b"invalid".to_vec()
        )
        .is_err()
    );
    let key = st.import_part(&f.line, &json!({"fragment":fragment()}), input)?;
    let start = Instant::now();
    loop {
        let j = st
            .jobs
            .lock()
            .unwrap()
            .iter()
            .find(|j| j.key == key)
            .unwrap()
            .clone();
        if j.state == "done" {
            break;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(8) && j.state != "failed",
            "{}",
            j.message
        );
        thread::sleep(Duration::from_millis(10));
    }
    let file = editor::part_path(st, &f.line, &key)?;
    assert_eq!(audio::read(&file)?, f.other);
    assert_eq!(st.project.lock().unwrap()[&f.line].takes.len(), 2);
    f.check_sources()
}
#[test]
fn team_identity_draft_isolation_and_optimistic_review() -> Result<()> {
    use crate::team;
    let f = Fixture::new()?;
    let st = &f.studio;
    let team = team::Access::new(&st.config.root, true, 7642)?;
    let local = "127.0.0.1:7650".parse()?;
    let remote = "192.0.2.1:4567".parse()?;
    let token = team.page_token(local, "127.0.0.1:7642")?;
    let owner = team.authenticate(token, token)?;
    assert!(owner.owner());
    assert_eq!(team.page_token(remote, "127.0.0.1:7642")?, "");
    assert_eq!(team.page_token(local, "192.0.2.1:7642")?, "");
    assert!(team.page_token(remote, "external.invalid:7642").is_err());
    assert!(team.authenticate("", token).is_err());
    assert!(team.authenticate("", "").is_err());
    let invite = |name: &str, role: &str| {
        team.manage(&owner, &json!({"action":"invite","name":name,"role":role}))
    };
    let editor_inv = invite("Дина", "editor")?;
    let review_inv = invite("Стас", "reviewer")?;
    let key = editor_inv["key"].as_str().unwrap();
    let a = team.authenticate("", key)?;
    let b = team.authenticate("", review_inv["key"].as_str().unwrap())?;
    assert!(!fs::read_to_string(st.config.root.join("team.json"))?.contains(key));
    assert!(
        team.manage(
            &a,
            &json!({"action":"invite","name":"wrong","role":"editor"})
        )
        .is_err()
    );
    assert!(invite("ДИНА", "reviewer").is_err());
    for op in ["folder", "choose", "stop", "build", "cancel", "members"] {
        assert!(team::allow(&a, &json!({"op":op})).is_err());
    }
    assert!(team::allow(&a, &json!({"op":"profiles","action":"save"})).is_err());
    assert!(team::allow(&b, &json!({"op":"save"})).is_err());
    let base = team::revision(&st.project.lock().unwrap()[&f.line].draft);
    let request = |s: &str| json!({"op":"save","id":f.line,"base":base,"draft":{"text":s},"author":"Чужое имя"});
    let first = team::write(st, &a, &request("Первый"), true)?;
    let second = team::write(st, &owner, &request("Второй"), true)?;
    assert_eq!(second["conflict"], true);
    assert_eq!(second["draft"]["text"], "Первый");
    let comment = json!({"op":"review","id":f.line,"kind":"comment","note":"Хорошо","target":BASE});
    team::write(st, &b, &comment, true)?;
    let proposed = json!({"op":"review","id":f.line,"kind":"suggest","text":"Предложение"});
    team::write(st, &b, &proposed, true)?;
    let feed = team::feed(st, &json!({"pending":true}))?;
    assert_eq!(feed.as_array().unwrap().len(), 2);
    let mut approve = json!({"op":"review","id":f.line,"kind":"accept","target":feed[0]["event"]["id"],"base":base});
    assert!(team::write(st, &a, &approve, true).is_err());
    approve["base"] = first["revision"].clone();
    assert!(team::write(st, &b, &approve, true).is_err());
    team::write(st, &a, &approve, true)?;
    assert!(team::write(st, &a, &approve, true).is_err());
    let p = catalog::load_project(&st.config.root)?;
    let e = &p[&f.line];
    assert_eq!(e.draft.text, "Предложение");
    assert_eq!(e.selected.as_deref(), Some(BASE));
    assert_eq!(e.history[0].author.name, "Дина");
    assert_eq!(e.history[1].draft.as_ref().unwrap().text, "Второй");
    let update = json!({"op":"save","id":f.line,"base":team::revision(&e.draft),"draft":{"text":"Предложение","notes":"Оставить пометку"}});
    let current = team::write(st, &a, &update, true)?;
    let mut resolve = json!({"op":"review","id":f.line,"kind":"accept","target":feed[1]["event"]["id"],"base":current["revision"],"fields":[]});
    assert!(team::write(st, &owner, &resolve, true).is_err());
    resolve["fields"] = json!(["text"]);
    team::write(st, &owner, &resolve, true)?;
    let p = catalog::load_project(&st.config.root)?;
    assert_eq!(p[&f.line].draft.text, "Второй");
    assert_eq!(p[&f.line].draft.notes, "Оставить пометку");
    let scratch = json!({"base":BASE,"data":{"steps":[],"index":0,"selection":[123,2000],"text":"Только мой черновик"}});
    editor::draft_for(st, &f.line, &scratch, &a.id)?;
    assert!(editor::draft(st, &f.line, &json!({"base":BASE}))?.is_null());
    let reloaded = team::Access::new(&st.config.root, true, 7642)?;
    assert!(reloaded.authenticate("", key)?.editor());
    reloaded.manage(&owner, &json!({"action":"revoke","member":a.id}))?;
    assert!(reloaded.authenticate("", key).is_err());
    let newkey = reloaded.manage(
        &owner,
        &json!({"action":"invite","name":"Дина","role":"reviewer"}),
    )?;
    assert!(reloaded.authenticate("", key).is_err());
    let returned = reloaded.authenticate("", newkey["key"].as_str().unwrap())?;
    assert_eq!(returned.id, a.id);
    assert!(!returned.editor());
    assert!(
        team::Access::new(&st.config.root, false, 7642)?
            .authenticate("", review_inv["key"].as_str().unwrap())
            .is_err()
    );
    Ok(())
}
#[test]
fn team_roundtrip_over_http() -> Result<()> {
    use crate::team;
    use std::io::{Read, Write};
    let f = Fixture::new()?;
    let st = &f.studio;
    let server = tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow::anyhow!("{e}"))?;
    let addr = server.server_addr().to_ip().unwrap();
    let access = team::Access::new(&st.config.root, true, addr.port())?;
    let network = format!("192.0.2.1:{}", addr.port());
    let owner = access.page_token(addr, &addr.to_string())?;
    let request = |host: &str, origin: &str, key: &str, v: Value| -> Result<Value> {
        let mut sock = std::net::TcpStream::connect(addr)?;
        sock.set_read_timeout(Some(Duration::from_secs(8)))?;
        let body = serde_json::to_string(&v)?;
        write!(
            sock,
            "POST /api HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nOrigin: http://{origin}\r\nContent-Type: application/json\r\nX-Session: {key}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )?;
        let r = server.recv_timeout(Duration::from_secs(4))?.unwrap();
        crate::serve(r, st, &access);
        let mut response = String::new();
        sock.read_to_string(&mut response)?;
        Ok(serde_json::from_str(
            response.split_once("\r\n\r\n").unwrap().1,
        )?)
    };
    let local = |v: Value| request(&addr.to_string(), &addr.to_string(), owner, v);
    let editor = local(json!({"op":"members","action":"invite","name":"Антон","role":"editor"}))?;
    let reviewer =
        local(json!({"op":"members","action":"invite","name":"Ника","role":"reviewer"}))?;
    let send =
        |member: &Value, v: Value| request(&network, &network, member["key"].as_str().unwrap(), v);
    let op = json!({"op":"info"});
    assert!(request(&network, &network, owner, op.clone())?["error"].is_string());
    assert!(
        request(
            &network,
            "example.invalid",
            editor["key"].as_str().unwrap(),
            op.clone()
        )?["error"]
            .is_string()
    );
    let guest = send(&reviewer, op.clone())?;
    assert_eq!(guest["team"]["me"]["name"], "Ника");
    assert!(guest["root"].is_null());
    let draft = json!({"op":"line","id":f.line});
    let base = send(&editor, draft.clone())?["revision"].clone();
    let change =
        json!({"op":"save","id":f.line,"base":base,"draft":{"text":"Обновлённая реплика"}});
    assert!(send(&reviewer, change.clone())?["error"].is_string());
    assert_eq!(send(&editor, change)?["conflict"], false);
    let suggestion = json!({"op":"review","id":f.line,"kind":"suggest","text":"Новый вариант","author":"Режиссёр"});
    send(&reviewer, suggestion)?;
    let feed = local(json!({"op":"feed","id":f.line}))?;
    assert_eq!(feed[0]["event"]["author"]["name"], "Ника");
    assert_eq!(feed[1]["event"]["author"]["name"], "Антон");
    let accept = json!({"op":"review","kind":"accept","target":feed[0]["event"]["id"],"id":f.line,"base":local(draft.clone())?["revision"]});
    assert!(send(&reviewer, accept.clone())?["error"].is_string());
    assert_eq!(local(accept)?, true);
    assert_eq!(
        send(&reviewer, draft)?["entry"]["draft"]["text"],
        "Новый вариант"
    );
    local(json!({"op":"members","action":"revoke","member":guest["team"]["me"]["id"]}))?;
    assert!(send(&reviewer, op)?["error"].is_string());
    Ok(())
}
