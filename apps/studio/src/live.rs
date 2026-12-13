//! Adapter for the shared live library and the Studio-only prologue workflows.
pub(crate) mod opening;
pub(crate) mod pilot;
use crate::{
    arg,
    catalog::{Catalog, Entry, Project},
    studio::Studio,
    team::Author,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
pub(crate) use voice_live::{Heard, api, library, observe, relay};
use voice_live::{
    Host, MAX_SAMPLES, Miss, Packet, Route, TABLE_BYTES, Table, atomic, bounded, hex, index, wav,
};

impl Host for Studio {
    fn root(&self) -> &Path {
        &self.config.root
    }
    fn catalog(&self) -> &Catalog {
        &self.catalog
    }
    fn project(&self) -> &Mutex<Project> {
        &self.project
    }
    fn session(&self) -> &Mutex<relay::Session> {
        &self.session
    }
    fn library(&self) -> &Mutex<library::Library> {
        &self.library
    }
    fn heard(&self) -> &Mutex<Heard> {
        &self.heard
    }
    fn take_path(&self, line: &str, take: &str, raw: bool) -> Result<PathBuf> {
        Studio::take_path(self, line, take, raw)
    }
    fn update(&self, line: &str, change: impl FnOnce(&mut Entry) -> Result<()>) -> Result<()> {
        Studio::update(self, line, change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{audio, catalog::Config};
    use anyhow::bail;
    use std::{
        io::{Read, Write},
        time::{Duration, Instant},
    };
    use voice_core::archive::Tools;
    use voice_live::{index_path, observe_snapshot};

    fn write_wav(path: &Path, rate: u32, n: usize) -> Result<()> {
        fs::create_dir_all(path.parent().unwrap())?;
        let mut f = hound::WavWriter::create(
            path,
            hound::WavSpec {
                channels: 1,
                sample_rate: rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for i in 0..n {
            f.write_sample((i as i16) - 400)?;
        }
        f.finalize()?;
        Ok(())
    }

    fn route(id: &str) -> Value {
        json!({"id":id,"samples":960,"skip":312,"packets":[
            {"hash":"a".repeat(64),"frames":960},{"hash":"b".repeat(64),"frames":960}]})
    }

    fn test_studio(root: &Path) -> Result<std::sync::Arc<Studio>> {
        let tsv = root.join("voices.tsv");
        fs::write(
            &tsv,
            concat!(
                "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k\n",
                "single\tTEST_01\t00000001\tTEST_A\tA\tТест\tTest\taudio.rpf\tbank\ta.awc\t0x0000000000000001/0x0000000000000002\t1\tOpus-mono\t960\n",
                "single\tTEST_02\t00000002\tTEST_B\tB\tТест два\tTest two\taudio.rpf\tbank\tb.awc\t0x0000000000000001/0x0000000000000003\t1\tOpus-mono\t960\n"
            ),
        )?;
        Studio::new(Config {
            root: root.to_owned(),
            index: tsv,
            tools: Tools {
                cli: root.join("unused.exe"),
                game: root.join("no-game"),
                inspector: root.join("absent.exe"),
            },
        })
    }

    #[test]
    fn voice_filters_follow_assignments_and_live_replacements() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let st = test_studio(temp.path())?;
        let access = crate::team::Access::new(temp.path(), false, 0)?;
        let author = crate::team::Author {
            id: "owner".into(),
            name: "Тест".into(),
            role: "owner".into(),
        };
        let list = |v: Value| crate::api(&st, &v, None, &access, &author);
        let id = &st.catalog.rows[0].id;
        st.update(id, |e| {
            e.draft.actor = "Пассажир".into();
            Ok(())
        })?;
        let query = json!({"op":"list","voice":"Пассажир","voiceKind":"assigned","undubbed":true});
        assert_eq!(list(query.clone())?["count"], 1);
        st.library
            .lock()
            .unwrap()
            .lines
            .insert(id.clone(), "take".into());
        assert_eq!(list(query.clone())?["count"], 0);
        assert_eq!(
            list(json!({"op":"list","voiceKind":"unknown","filter":"unpublished"}))?["count"],
            1
        );
        st.library.lock().unwrap().lines.clear();
        st.update(id, |e| {
            e.draft.actor = "Гид".into();
            Ok(())
        })?;
        assert_eq!(list(query)?["count"], 0);
        assert_eq!(
            list(json!({"op":"gallery","id":id}))?["speaker"]["name"],
            "Гид"
        );
        let reviewer = crate::team::Author {
            id: "other".into(),
            name: "Тест".into(),
            role: "reviewer".into(),
        };
        for action in ["voiceReference", "identify"] {
            assert!(crate::team::allow(&reviewer, &json!({"op":action})).is_err());
        }
        Ok(())
    }

    #[test]
    fn published_take_is_editable_without_overwriting_draft_approval_or_trash() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let st = test_studio(root)?;
        let id = &st.catalog.rows[0].id;
        st.update(id, |e| {
            e.draft.text = "Правка".into();
            Ok(())
        })?;
        let src = root.join("sample.wav");
        write_wav(&src, 48000, 960)?;
        let data = fs::read(src)?;
        let hash = blake3::hash(&data).to_string();
        let dir = root.join("live");
        atomic(&dir.join(format!("takes/{hash}.wav")), &data, false)?;
        let mut r = route(id);
        r["take"] = json!(hash);
        atomic(
            &dir.join("current.json"),
            &serde_json::to_vec(&json!({"version":1,"entries":[r]}))?,
            false,
        )?;
        library::refresh(st.as_ref());
        library::refresh(st.as_ref());
        let take = st.library.lock().unwrap().lines[id].clone();
        assert_eq!(fs::read(st.take_path(id, &take, false)?)?, data);
        st.update(id, |e| {
            assert_eq!(e.draft.text, "Правка");
            assert_eq!(e.takes.len(), 1);
            assert!(e.selected.is_none());
            e.trash.push(e.takes.remove(0));
            Ok(())
        })?;
        library::refresh(st.as_ref());
        assert!(st.project.lock().unwrap()[id].takes.is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "VICTORY_TEST_STUDIO_DIR must name a fresh directory, paired with the HLE test"]
    fn receive_isolated_engine_miss() -> Result<()> {
        let dir = PathBuf::from(std::env::var_os("VICTORY_TEST_STUDIO_DIR").context("test dir")?);
        fs::create_dir(&dir)?;
        let st = test_studio(&dir)?;
        let _endpoint = relay::start(&st)?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(60) {
            let session = json!(*st.session.lock().unwrap());
            if session["misses"] == 1 {
                assert_eq!(session["last_miss"], "a".repeat(24));
                assert!(session["at_ms"].as_u64().unwrap() > 0);
                assert!(!dir.join("live/missing.jsonl").exists());
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        bail!("No live miss from HLE")
    }

    #[test]
    fn receiver_accepts_real_framing_and_preserves_a_miss_after_disconnect() -> Result<()> {
        use std::net::TcpStream;
        let tmp = tempfile::tempdir()?;
        let st = test_studio(tmp.path())?;
        let endpoint = relay::start(&st)?;
        let file = tmp.path().join("live/studio.sync");
        let spec: Value = serde_json::from_slice(&fs::read(&file)?)?;
        let mut client = TcpStream::connect(("127.0.0.1", spec["port"].as_u64().unwrap() as u16))?;
        client.set_read_timeout(Some(Duration::from_secs(2)))?;
        writeln!(client, "VOICE1 {} 42", spec["token"].as_str().unwrap())?;
        let mut ok = [0; 3];
        client.read_exact(&mut ok)?;
        assert_eq!(&ok, b"OK\n");
        assert_eq!(json!(*st.session.lock().unwrap())["connected"], true);
        let id = &st.catalog.rows[0].id;
        writeln!(client, "{}", json!({"id":id,"seq":1,"pid":42,"at_ms":123}))?;
        drop(client);
        for _ in 0..100 {
            if json!(*st.session.lock().unwrap())["connected"] == false {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let state = json!(*st.session.lock().unwrap());
        assert_eq!(state["misses"], 1);
        assert_eq!(state["last_miss"], *id);
        assert_eq!(state["connected"], false);
        st.update(id, |entry| {
            entry.hidden = true;
            Ok(())
        })?;
        let reader = Author {
            id: "guest".into(),
            name: "Гость".into(),
            role: "reviewer".into(),
        };
        let session = &api(&*st, &reader, &json!({"op":"liveStatus"}))?["session"];
        assert!(session["last_miss"].is_null() && session.get("label").is_none());
        assert_eq!(session["misses"], 1); // The decoder's raw counter is unchanged.
        drop(endpoint);
        assert!(!file.exists());
        Ok(())
    }

    #[test]
    fn hiding_a_line_filters_the_live_queue_and_restoring_keeps_history() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let st = test_studio(root)?;
        let access = crate::team::Access::new(root, false, 0)?;
        let editor = Author {
            id: "editor".into(),
            name: "Редактор".into(),
            role: "editor".into(),
        };
        let call = |v: Value| crate::api(&st, &v, None, &access, &editor);
        let id = &st.catalog.rows[0].id;
        let other = &st.catalog.rows[1].id;
        let dir = root.join("live");
        let hit = |id: &str, pid: u32, seq: u64| {
            format!("{}\n", json!({"id":id,"pid":pid,"seq":seq,"at_ms":seq}))
        };
        let file = dir.join("missing.jsonl");
        atomic(
            &file,
            (hit(other, 1, 1) + &hit(id, 1, 2) + &hit(id, 2, 3)).as_bytes(),
            false,
        )?;
        for name in ["last.json", "marked.json"] {
            atomic(
                &dir.join(name),
                &serde_json::to_vec(&json!({"id":id,"seq":1,"at_ms":3,"replaced":false}))?,
                false,
            )?;
        }
        let pick = json!({"op":"missPick","id":id,"picked":true});
        call(pick.clone())?;
        let query = json!({"op":"liveStatus","missing":true,"order":"frequency","limit":1});
        let before = call(query.clone())?;
        assert_eq!(before["missing"]["items"][0]["id"], *id);
        call(json!({"op":"hide","id":id,"hidden":true}))?;
        let after = call(json!({"op":"liveStatus","monitor":true}))?;
        assert_ne!(before["missingRevision"], after["missingRevision"]);
        assert_eq!(after["waiting"], 1);
        assert!(after["last"].is_null() && after["marked"].is_null());
        assert_eq!(after["eventError"], false);
        assert!(call(pick).is_err());
        let log = &call(query.clone())?["missing"];
        assert_eq!(log["items"][0]["id"], *other);
        assert_eq!(
            log["sessions"],
            json!([{"pid":1,"session_ms":0,"total":1,"at_ms":1,"builds":["live"]}])
        );
        for field in ["matched", "remaining", "total", "unique"] {
            assert_eq!(log[field], 1, "{field}");
        }
        assert_eq!(log["selected"], 0);
        assert_eq!(
            call(json!({"op":"liveStatus","missing":true,"picked":true}))?["missing"]["matched"],
            0
        );
        assert_eq!(
            call(json!({"op":"liveStatus","missing":true,"pid":2,"search":id}))?["missing"]["total"],
            0
        );
        assert_eq!(voice_live::unresolved_misses(st.as_ref())?.len(), 1);
        // A new playback, another poll and a cold start must not bring the line back.
        fs::OpenOptions::new()
            .append(true)
            .open(&file)?
            .write_all(hit(id, 2, 4).as_bytes())?;
        voice_live::discovery_batch(st.as_ref(), &mut (0, 0))?;
        assert_eq!(call(query.clone())?["waiting"], 1);
        let reopened = Studio::for_cli(Config {
            root: root.into(),
            index: st.config.index.clone(),
            tools: Tools {
                cli: root.join("unused"),
                game: root.join("unused"),
                inspector: root.join("unused"),
            },
        })?;
        assert_eq!(api(&*reopened, &editor, &query)?["missing"], *log);
        call(json!({"op":"hide","id":id,"hidden":false}))?;
        let restored = call(query)?;
        assert_ne!(after["missingRevision"], restored["missingRevision"]);
        assert_eq!(restored["waiting"], 2);
        assert_eq!(restored["missing"]["selected"], 1);
        assert_eq!(restored["missing"]["items"][0]["pickedBy"], "Редактор");
        assert_eq!(restored["missing"]["items"][0]["count"], 3);
        assert_eq!(restored["marked"]["id"], *id);
        Ok(())
    }

    #[test]
    fn journal_groups_rotated_segments_and_resolves_cutscenes_without_cards() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let st = test_studio(root)?;
        let reviewer = Author {
            id: "member".into(),
            name: "Гость".into(),
            role: "reviewer".into(),
        };
        let query = json!({"op":"liveStatus","missing":true});
        crate::team::allow(&reviewer, &query)?;
        assert_eq!(
            api(st.as_ref(), &reviewer, &query)?["missing"]["items"],
            json!([])
        );
        let dir = root.join("live");
        let id = &st.catalog.rows[0].id;
        let scene = "1".repeat(24);
        let absent = "2".repeat(24);
        let hit = |id: &str, pid: u32, seq: u64, at_ms: u64| {
            json!({"id":id,"pid":pid,"seq":seq,"at_ms":at_ms}).to_string()
        };
        let one = hit(id, 1, 1, 100);
        let two = hit(&scene, 1, 2, 200);
        atomic(
            &dir.join("missing.1.jsonl"),
            format!("{one}\n{two}\n").as_bytes(),
            false,
        )?;
        atomic(
            &dir.join("missing.jsonl"),
            format!(
                "{two}\n{}\n{}\n{}\n{{",
                hit(id, 2, 1, 100),
                hit(id, 2, 2, 300),
                hit(&absent, 3, 1, 50)
            )
            .as_bytes(),
            false,
        )?;
        let active = root.join("opening/active.json");
        atomic(
            &active,
            &serde_json::to_vec(&json!([
                {"id":scene,"text":"~b~Привет!~s~","label":"Начало"},
                {"id":id,"text":"Подмена","label":"Другая строка"}
            ]))?,
            false,
        )?;
        let plain = api(st.as_ref(), &reviewer, &json!({"op":"liveStatus"}))?;
        assert!(plain.get("missing").is_none());
        let result = api(st.as_ref(), &reviewer, &query)?;
        let log = &result["missing"];
        assert_eq!(log["total"], 5);
        assert_eq!(log["skipped"], 1);
        assert_eq!(log["unique"], 3);
        assert_eq!(
            log["items"][0],
            json!({"id":id,"at_ms":300,"count":3,"text":"Тест","source":"catalog","label":"TEST_A","group":"catalog","speaker":"A","en":"Test","playable":true,"pickedBy":null,
                "builds":[{"id":"live","count":3,"at_ms":300}],"inLive":false,"inBuild":false})
        );
        assert_eq!(
            log["items"][1],
            json!({"id":scene,"at_ms":200,"count":1,"text":"Привет!","source":"opening","label":"Начало","group":"scene","speaker":null,"en":null,"playable":false,"pickedBy":null,
                "builds":[{"id":"live","count":1,"at_ms":200}],"inLive":false,"inBuild":false})
        );
        assert_eq!(log["items"][2]["source"], "unknown");
        assert_eq!(log["remaining"], 3);
        let mut published = route(id);
        published["take"] = json!("d".repeat(64));
        atomic(
            &dir.join("current.json"),
            &serde_json::to_vec(&json!({"version":1,"entries":[published]}))?,
            false,
        )?;
        let updated = api(st.as_ref(), &reviewer, &query)?;
        assert_eq!(updated["missing"]["remaining"], 2);
        assert_eq!(updated["missing"]["resolved"], json!([id]));
        assert_eq!(updated["missing"]["items"][2]["id"], *id);
        st.update(id, |entry| {
            entry.hidden = true;
            Ok(())
        })?;
        let hidden = api(st.as_ref(), &reviewer, &query)?;
        assert_eq!(hidden["waiting"], 2);
        assert_eq!(hidden["publishedTotal"], 1);
        assert_eq!(hidden["missing"]["resolved"], json!([]));
        assert_eq!(hidden["missing"]["unique"], 2);
        st.update(id, |entry| {
            entry.hidden = false;
            Ok(())
        })?;
        atomic(
            &dir.join("current.json"),
            br#"{"version":1,"entries":[]}"#,
            true,
        )?;
        atomic(&active, b"[", true)?;
        let degraded = api(st.as_ref(), &reviewer, &query)?;
        assert_eq!(degraded["missing"]["sceneError"], true);
        assert_eq!(degraded["missing"]["items"][0]["source"], "catalog");
        assert_eq!(degraded["missing"]["items"][1]["source"], "unknown");
        Ok(())
    }

    #[test]
    fn owner_tracks_publishes_and_restores_without_overwriting_sources() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let st = test_studio(root)?;
        let id = &st.catalog.rows[0].id;
        let other = &st.catalog.rows[1].id;
        let owner = Author {
            id: "owner".into(),
            name: "Тест".into(),
            role: "owner".into(),
        };
        let live = root.join("live");
        let current = live.join("current.json");
        let status = json!({"op":"liveStatus","id":id});
        let watch = json!({"op":"live","action":"watch","id":id,"revision":""});
        for role in ["reviewer", "editor"] {
            let member = Author {
                id: "friend".into(),
                name: "Участник".into(),
                role: role.into(),
            };
            crate::team::allow(&member, &status)?;
            assert!(crate::team::allow(&member, &watch).is_err());
            assert!(api(st.as_ref(), &member, &watch).is_err());
            assert_eq!(api(st.as_ref(), &member, &status)?["tracked"], 0);
        }
        assert!(!live.exists());
        let take = "c".repeat(32);
        let input = st.take_path(id, &take, false)?;
        let valid = route(id);
        atomic(
            &index_path(st.as_ref(), id)?,
            &serde_json::to_vec(&valid)?,
            false,
        )?;
        let state = api(st.as_ref(), &owner, &watch)?;
        assert_eq!(state["watching"], true);
        let rev = &state["revision"];
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&current)?)?["entries"][0]["take"],
            Value::Null
        );
        assert!(
            api(st.as_ref(), &owner, &watch).is_err(),
            "Устаревшая версия"
        );
        let publish = json!({"op":"live","action":"publish","id":id,"take":take,"revision":rev});
        assert!(api(st.as_ref(), &owner, &publish).is_err());
        st.update(id,|entry|{
            entry.selected=Some(take.clone());
            entry.takes.push(serde_json::from_value(json!({
                "id":take,"source":"WAV","draft":{"text":"Тест"},"metrics":audio::measure(&[123;960]),
                "created":1,"raw_ms":20,"ratio":1.0,"gain":0.0,"offset":0
            }))?);
            Ok(())
        })?;
        write_wav(&input, 48000, 959)?;
        assert!(api(st.as_ref(), &owner, &publish).is_err());
        assert_eq!(&api(st.as_ref(), &owner, &status)?["revision"], rev);
        write_wav(&input, 48000, 960)?;
        let original = fs::read(&input)?;
        let hash = blake3::hash(&original).to_string();
        let published = api(st.as_ref(), &owner, &publish)?;
        assert_eq!(published["active"], hash);
        let copy = live.join("takes").join(format!("{hash}.wav"));
        assert_eq!(fs::read(&copy)?, original);
        let collect =
            json!({"op":"live","action":"collect","id":id,"revision":published["revision"]});
        let path = index_path(st.as_ref(), other)?;
        atomic(&path, &serde_json::to_vec(&valid)?, false)?;
        let snapshot = fs::read(&current)?;
        assert!(
            api(st.as_ref(), &owner, &collect).is_err(),
            "Подложный ID в индексе"
        );
        assert_eq!(fs::read(&current)?, snapshot);
        atomic(&path, &serde_json::to_vec(&route(other))?, true)?;
        let all = api(st.as_ref(), &owner, &collect)?;
        assert_eq!(all["tracked"], 2);
        assert_eq!(all["published"], 1);
        assert_eq!(all["active"], hash);
        atomic(
            &live.join("last.json"),
            &serde_json::to_vec(&json!({"id":id,"seq":1,"at_ms":500,"replaced":true}))?,
            false,
        )?;
        atomic(
            &live.join("marked.json"),
            &serde_json::to_vec(&json!({"id":other,"seq":2,"at_ms":800,"replaced":false}))?,
            false,
        )?;
        let events = api(st.as_ref(), &owner, &json!({"op":"liveStatus"}))?;
        assert_eq!(events["last"]["label"], "TEST_A");
        assert_eq!(events["marked"]["id"], *other);
        let history = root.join("story-heard.txt");
        for name in ["last.json", "marked.json", "last.json"] {
            observe_snapshot(st.as_ref(), &live.join(name), &history)?;
        }
        assert_eq!(st.heard.lock().unwrap().order, [0, 1]);
        assert_eq!(fs::read_to_string(history)?, format!("{id}\n{other}\n"));
        assert!(events.get("revision").is_none());
        let undo = json!({"op":"live","action":"remove","id":id,"revision":all["revision"]});
        let restored = api(st.as_ref(), &owner, &undo)?;
        assert_eq!(restored["published"], 0);
        assert_eq!(restored["tracked"], 2);
        assert_eq!(restored["selected"], take);
        assert_eq!(fs::read(&copy)?, original);
        assert_eq!(fs::read(&input)?, original);
        Ok(())
    }
}
