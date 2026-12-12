//! Replay the operator's complete Opus traces without a game, GPU or socket.
//! Keep the real catalogue read-only and verify durable misses in isolation.
use super::*;
use std::{collections::HashSet, fs, path::PathBuf};

/// Run against a disposable Studio copy with one trace outside current.json.
/// The marker deliberately prevents sending test events to an ordinary setup.
#[test]
#[ignore = "VICTORY_TEST_STUDIO_DIR with a .replay-id marker and isolated Studio"]
fn send_global_trace_to_isolated_studio() {
    let root = PathBuf::from(std::env::var_os("VICTORY_TEST_STUDIO_DIR").unwrap());
    let id = fs::read_to_string(root.join(".replay-id")).unwrap();
    let id = id.trim();
    assert!(id.len() == 24 && id.bytes().all(|b| b.is_ascii_hexdigit()));
    let trace = root.join("opuscatalog/trace").join(id);
    let live = root.join("live");
    assert!(live.join("studio.sync").is_file());
    let worker = files::preload(live.clone()).unwrap();
    {
        let edition = worker.book.read().unwrap();
        assert!(edition.index.lines > 0);
        assert!(!edition.active.0.iter().any(|line| line.id == id.as_bytes()));
    }
    let mut cursor = Cursor::default();
    for n in 0..fs::read_dir(&trace).unwrap().count() {
        let bytes = fs::read(trace.join(format!("{n}.opus"))).unwrap();
        MONO.fetch_add(1, Relaxed);
        let mut pcm = [0.25; 960];
        cursor.receive(&worker, &bytes, &mut pcm);
        assert_eq!(pcm, [0.25; 960]);
    }
    // Let the background worker deliver both the event and decoder counters.
    std::thread::sleep(std::time::Duration::from_secs(2));
    let last: serde_json::Value =
        serde_json::from_slice(&fs::read(live.join("last.json")).unwrap()).unwrap();
    assert_eq!(last["id"], id);
    assert_eq!(last["replaced"], false);
    let log = fs::read_to_string(live.join("missing.jsonl")).unwrap();
    assert_eq!(log.lines().filter(|l| l.contains(id)).count(), 1);
}

#[test]
#[ignore = "VICTORY_TEST_STUDIO_DIR with live/global-v1.bin and opuscatalog/trace"]
fn replay_global_traces() {
    let root = PathBuf::from(std::env::var_os("VICTORY_TEST_STUDIO_DIR").unwrap());
    let live = root.join("live");
    let data = fs::read(live.join(global::FILE)).unwrap();
    let ids: HashSet<_> = data[48..].chunks_exact(32).map(|row| {
        row[16..28].iter().map(|b| format!("{b:02x}")).collect::<String>()
    }).collect();
    let active = if live.join("current.json").is_file() {
        files::load(&live).unwrap().0
    } else {
        Vec::new()
    };
    let local: HashSet<_> = active.iter().map(|line| line.id).collect();
    let (global_only, misses) = bridge(Vec::new());
    let (combined, events) = bridge(active);
    for b in [&global_only, &combined] {
        b.book.write().unwrap().index = global::Index::load(&live).unwrap();
    }
    let tmp = tempfile::tempdir().unwrap();
    let mut cursor = Cursor::default();
    let mut mixed = Cursor::default();
    let mut recognised = Vec::new();
    let (mut outside, mut packets, mut traces) = (0, 0, 0);
    for trace in fs::read_dir(root.join("opuscatalog/trace")).unwrap() {
        let path = trace.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let id = path.file_name().unwrap().to_str().unwrap();
        let ascii: [u8; 24] = id.as_bytes().try_into().unwrap();
        let count = fs::read_dir(&path).unwrap().count();
        traces += 1;
        // Keep both cursors alive across lines to exercise adjacent starts.
        for n in 0..count {
            let bytes = fs::read(path.join(format!("{n}.opus"))).unwrap();
            let mut pcm = [0.25; 960];
            cursor.receive(&global_only, &bytes, &mut pcm);
            assert_eq!(pcm, [0.25; 960]);
            mixed.receive(&combined, &bytes, &mut pcm);
            if !local.contains(&ascii) {
                assert_eq!(pcm, [0.25; 960]);
            }
            packets += 1;
        }
        let expected = usize::from(ids.contains(id));
        let hits: Vec<_> = misses.try_iter().collect();
        assert_eq!(hits.len(), expected, "global {id}");
        for hit in hits {
            assert!(hit.id == ascii && !hit.replaced, "wrong miss for {id}");
            recognised.push(id.to_owned());
            files::event(tmp.path(), "last.json", hit, recognised.len() as u64).unwrap();
        }
        let hits: Vec<_> = events.try_iter().collect();
        assert!(hits.iter().all(|hit| hit.id == ascii), "wrong ID for {id}");
        assert!(hits.len() <= 1, "duplicate {id}");
        if !local.contains(&ascii) {
            assert_eq!(hits.len(), expected, "mixed {id}");
            assert!(hits.iter().all(|hit| !hit.replaced));
            outside += expected;
        }
    }
    assert!(!recognised.is_empty());
    let log = fs::read_to_string(tmp.path().join("missing.jsonl")).unwrap();
    let saved: Vec<_> = log.lines().map(|line| {
        serde_json::from_str::<serde_json::Value>(line).unwrap()["id"].as_str().unwrap().to_owned()
    }).collect();
    assert_eq!(saved, recognised);
    eprintln!("{packets} packets, {traces} traces, {} saved, {outside} outside live", saved.len());
}
