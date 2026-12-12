//! Synthetic collisions and an optional replay of the operator's own mono
//! packets. The replay uses the real XApu command ABI, no GPU or title.
use super::*;
use std::sync::mpsc;

mod global_real;
mod physical;

#[test]
#[ignore = "VICTORY_TEST_STUDIO_DIR with Voice Studio receive_isolated_engine_miss running"]
fn send_isolated_engine_miss() {
    let dir = std::path::PathBuf::from(std::env::var_os("VICTORY_TEST_STUDIO_DIR").unwrap());
    let tmp = tempfile::tempdir().unwrap();
    std::fs::copy(dir.join("live/studio.sync"), tmp.path().join("studio.sync")).unwrap();
    let packets = [3u8, 4, 5].map(|n| serde_json::json!({
        "hash": blake3::hash(&[n;32]).to_string(), "frames":120
    }));
    let table = serde_json::json!({"version":1,"entries":[{
        "id":"a".repeat(24),"skip":30,"samples":300,"packets":packets
    }]});
    std::fs::write(tmp.path().join("current.json"), table.to_string()).unwrap();
    let b = files::preload(tmp.path().to_owned()).unwrap();
    let mut cursor = Cursor::default();
    for n in [3, 4, 5] {
        let _ = send(&mut cursor, &b, n);
    }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while dir.join("live/studio.sync").exists() {
        assert!(std::time::Instant::now() < until, "test studio did not receive miss");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(tmp.path().join("missing.jsonl").is_file());
}

#[test]
fn studio_probe_is_once_and_only_forwards_after_ack() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::time::Duration;
    let tmp = tempfile::tempdir().unwrap();
    let mut offline = relay::Relay::start(tmp.path());
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let token = "b".repeat(32);
    std::fs::write(
        tmp.path().join("studio.sync"),
        serde_json::json!({"port":server.local_addr().unwrap().port(),"token":token}).to_string(),
    )
    .unwrap();
    offline.send(b"no late connection\n");
    let mut client = relay::Relay::start(tmp.path());
    let record = b"{\"seq\":9}\n";
    client.send(record);
    let (stream, _) = server.accept().unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut stream = BufReader::new(stream);
    let mut data = String::new();
    stream.read_line(&mut data).unwrap();
    assert_eq!(data, format!("VOICE1 {token} {}\n", std::process::id()));
    stream.get_mut().write_all(b"OK\n").unwrap();
    data.clear();
    stream.read_line(&mut data).unwrap();
    assert_eq!(data.as_bytes(), record);
    drop(stream);
    for _ in 0..64 {
        client.send(record);
    }
    server.set_nonblocking(true).unwrap();
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(server.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}

fn line(id: u8, sequence: &[u8], value: i16) -> Line {
    Line {
        scene: false,
        stats: Stats::default(),
        id: [id; 24],
        skip: 30,
        packets: sequence
            .iter()
            .map(|n| Packet {
                hash: *blake3::hash(&[*n; 32]).as_bytes(),
                frames: 120,
            })
            .collect(),
        samples: Some(vec![value; sequence.len() * 120 - 60]),
    }
}

fn bridge(mut lines: Vec<Line>) -> (Bridge, mpsc::Receiver<Hit>) {
    lines.sort_by(|a, b| a.packets.cmp(&b.packets));
    let (events, rx) = mpsc::sync_channel(64);
    (
        Bridge {
            book: RwLock::new(Edition { active: Arc::new(Book::new(lines)), ..Edition::default() }),
            events,
        },
        rx,
    )
}

fn send(cursor: &mut Cursor, bridge: &Bridge, n: u8) -> [f32; 120] {
    let mut pcm = [0.; 120];
    cursor.receive(bridge, &[n; 32], &mut pcm);
    pcm
}

#[test]
fn scene_resumes_on_unique_packets_and_leaves_ambiguous_audio_alone() {
    let mut scene = line(1, &[3, 4, 5, 6, 7, 8], 0);
    scene.scene = true;
    scene.samples = Some((0..660).collect());
    let (b, rx) = bridge(vec![scene, line(2, &[9, 6, 10], -1)]);
    let mut c = Cursor::default();
    assert_eq!(send(&mut c, &b, 6), [0.; 120]);
    let mut dual = [1.; 240];
    c.receive_channels(&b, &[5; 32], &mut dual, 2);
    for (i, pair) in dual.chunks_exact(2).enumerate() {
        assert_eq!(pair, [(210 + i) as f32 / 32768.; 2]);
    }
    c.reset();
    assert_eq!(send(&mut c, &b, 7)[0], 450. / 32768.);
    assert_eq!(rx.try_iter().count(), 1);
    let dir = tempfile::tempdir().unwrap();
    files::report(dir.path(), &b.book.read().unwrap()).unwrap();
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("playback.jsonl")).unwrap()).unwrap();
    assert_eq!(report["routes"][0]["dub_frames"], 240);
    assert_eq!(report["routes"][0]["starts"], 2);
}

#[test]
fn ambiguity_seek_reset_and_interleaving() {
    let (b, rx) = bridge(vec![
        line(1, &[1, 2, 3, 4], 16384),
        line(2, &[1, 2, 4, 5], -16384),
    ]);
    let mut a = Cursor::default();
    let mut c = Cursor::default();
    for n in [1, 2] {
        assert_eq!(send(&mut a, &b, n), [0.; 120]);
        assert_eq!(send(&mut c, &b, n), [0.; 120]);
    }
    assert!(rx.try_recv().is_err());
    let mix = send(&mut c, &b, 4);
    assert_eq!((mix[0], mix[48], mix[96]), (0., -0.25, -0.5));
    assert_eq!(send(&mut a, &b, 3)[96..], [0.5; 24]);
    assert_eq!(rx.try_recv().unwrap().id, [2; 24]);
    assert_eq!(rx.try_recv().unwrap().id, [1; 24]);
    assert_eq!(send(&mut a, &b, 7), [0.; 120]);
    assert_eq!(send(&mut a, &b, 4), [0.; 120]);
    c.reset();
    assert_eq!(send(&mut c, &b, 5), [0.; 120]);
}

#[test]
fn publication_applies_only_to_next_line_and_preserves_tail() {
    let (b, rx) = bridge(vec![line(1, &[1, 2, 3], 8192)]);
    let mut c = Cursor::default();
    send(&mut c, &b, 1);
    b.book.write().unwrap().active = Arc::new(Book::new(vec![line(1, &[1, 2, 3], -8192)]));
    assert_eq!(send(&mut c, &b, 2)[96..], [0.25; 24]);
    let tail = send(&mut c, &b, 3);
    assert_eq!(tail[..90], [0.25; 90]);
    assert_eq!(tail[90..], [0.; 30]);
    send(&mut c, &b, 1);
    assert_eq!(send(&mut c, &b, 2)[96..], [-0.25; 24]);
    assert_eq!(rx.try_iter().count(), 2);
}

#[test]
fn invalid_pcm_and_paths_cannot_be_published() {
    let dir = tempfile::tempdir().unwrap();
    let packets = vec![serde_json::json!({"frames":120,"hash":"1".repeat(64)}); 2];
    let mut value = serde_json::json!({"version":1,"entries":[{"id":"a".repeat(24),"skip":30,"samples":205,"packets":packets}]});
    let path = dir.path().join("current.json");
    std::fs::write(&path, value.to_string()).unwrap();
    assert!(files::load(dir.path()).is_ok());
    for name in ["../other".to_string(), "0".repeat(64)] {
        value["entries"][0]["take"] = name.into();
        std::fs::write(&path, value.to_string()).unwrap();
        assert!(files::load(dir.path()).is_err());
        assert!(files::preload(dir.path().to_owned()).is_err());
    }
}

#[test]
fn missing_log_only_tracks_unreplaced_playback_and_rotates() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let path = dir.join("missing.jsonl");
    let old = dir.join("missing.1.jsonl");
    let mut hit = Hit {
        id: [b'a'; 24],
        replaced: true,
    };
    files::event(dir, "last.json", hit, 1).unwrap();
    hit.replaced = false;
    files::event(dir, "marked.json", hit, 2).unwrap();
    assert!(!path.exists());
    files::event(dir, "last.json", hit, 3).unwrap();
    let last: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("last.json")).unwrap()).unwrap();
    let first = fs::read_to_string(&path).unwrap();
    assert!(first.ends_with('\n'));
    let row: serde_json::Value = serde_json::from_str(&first).unwrap();
    assert_eq!(
        row,
        serde_json::json!({
            "id": "a".repeat(24), "seq": 3, "at_ms": last["at_ms"], "pid": std::process::id(),
            "session_ms": files::session_ms()
        })
    );
    files::event(dir, "last.json", hit, 4).unwrap();
    let two = fs::read_to_string(&path).unwrap();
    assert!(two.starts_with(&first));
    assert_eq!(two.lines().count(), 2);
    // Pad the final JSON line with legal trailing whitespace to the exact cap.
    for seq in 5..=6 {
        let mut segment = fs::read(&path).unwrap();
        assert_eq!(segment.pop(), Some(b'\n'));
        segment.resize(files::MISSING_BYTES as usize - 1, b' ');
        segment.push(b'\n');
        fs::write(&path, segment).unwrap();
        files::event(dir, "last.json", hit, seq).unwrap();
        assert_eq!(old.metadata().unwrap().len(), files::MISSING_BYTES);
        let previous = fs::read_to_string(&old).unwrap();
        let tail: serde_json::Value =
            serde_json::from_str(previous.lines().next_back().unwrap()).unwrap();
        assert_eq!(tail["seq"], seq - 1);
        let current: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(current["seq"], seq);
    }
    let mut archived = fs::read_dir(dir.join("missing-archive")).unwrap();
    let archive = archived.next().unwrap().unwrap().path();
    assert!(archived.next().is_none());
    assert_eq!(archive.metadata().unwrap().len(), files::MISSING_BYTES);
    assert!(fs::read_to_string(archive).unwrap().starts_with(&first));
}

#[test]
#[ignore = "VICTORY_VOICE_TRACE points to opuscatalog with trace/ from opus-index --trace, run alone"]
fn replay_local_packets() {
    use super::super::{
        tests::{activate, connect, id, run},
        *,
    };
    use std::{fs, path::PathBuf};
    let root = PathBuf::from(std::env::var_os("VICTORY_VOICE_TRACE").unwrap());
    let tmp = tempfile::Builder::new()
        .prefix("replay")
        .tempdir_in(&root)
        .unwrap();
    let entries: Vec<serde_json::Value> = fs::read_dir(root.join("trace"))
        .unwrap()
        .map(|item| {
            let name = item.unwrap().file_name().into_string().unwrap();
            serde_json::from_slice(&fs::read(root.join(format!("{name}.json"))).unwrap()).unwrap()
        })
        .collect();
    assert!(!entries.is_empty());
    let manifest = serde_json::json!({"version":1,"entries":entries});
    fs::write(tmp.path().join("current.json"), manifest.to_string()).unwrap();
    let mut book = files::load(tmp.path()).unwrap();
    for line in &mut book.0 {
        let n = entries
            .iter()
            .find(|e| e["id"].as_str().unwrap().as_bytes() == line.id)
            .unwrap()["samples"]
            .as_u64()
            .unwrap() as usize;
        line.samples = Some((0..n).map(|i| (i % 10000) as i16 + 5000).collect());
    }
    let (b, rx) = bridge(book.0);
    assert!(LIVE.set(Some(Arc::new(b))).is_ok());
    let mut count = 0;
    for (kind, chunk) in [(DECODE_OPUS, 0), (DECODE_CONVERT_OPUS, 480)] {
        let (handle, _) = connect(kind, chunk, 0);
        for entry in &entries {
            let name = entry["id"].as_str().unwrap();
            let start = activate(0, 1, 1.);
            assert_eq!(run(handle, (&raw const start).cast()).error as u64, 0);
            let mut found = false;
            let mut offset = 0usize;
            for (i, p) in entry["packets"].as_array().unwrap().iter().enumerate() {
                let packet =
                    fs::read(root.join("trace").join(name).join(format!("{i}.opus"))).unwrap();
                let mut out = [0f32; 5760];
                let frames = p["frames"].as_u64().unwrap() as usize;
                let first = if i == 0 {
                    entry["skip"].as_u64().unwrap() as usize
                } else {
                    0
                };
                let command = Process {
                    id: id(PROCESS, 0),
                    pitch_ramp: 0.,
                    target_pitch: 1.,
                    first_frame: first as u32,
                    frame_count: (frames - first) as u32,
                    input: packet.as_ptr(),
                    input_length: packet.len() as u32,
                    output: out.as_mut_ptr().cast(),
                    output_length: 23040,
                };
                let r = run(handle, (&raw const command).cast());
                assert_eq!(r.error as u64, 0, "{name} packet {i}");
                let starting = !found;
                if let Ok(hit) = rx.try_recv() {
                    assert!(!found);
                    assert_eq!(hit.id, name.as_bytes());
                    assert!(hit.replaced);
                    found = true;
                }
                if kind == DECODE_OPUS {
                    assert_eq!(r.frames as usize, frames - first);
                    if found {
                        let n = entry["samples"].as_u64().unwrap() as usize;
                        for (j, &sample) in out[..(frames - first).min(n.saturating_sub(offset))]
                            .iter()
                            .enumerate()
                            .skip(if starting { 96 } else { 0 })
                        {
                            assert_eq!(
                                sample,
                                ((offset + j) % 10000 + 5000) as f32 / 32768.,
                                "{name} packet {i}, frame {j}"
                            );
                        }
                    }
                } else if found && i == 3 {
                    assert_eq!(r.frames as usize, 480);
                    assert_eq!(out[0], (3 * 480 + 5000) as f32 / 32768.);
                }
                offset += frames - first;
                count += 1;
            }
            assert!(found, "{name}");
            assert_eq!(run(handle, &id(DEACTIVATE, 0)).error as u64, 0);
        }
        assert_eq!(XApuDisconnect(handle), S_OK);
    }
    eprintln!(
        "{} lines, {count} commands across both XApu paths",
        entries.len()
    );
}

#[test]
#[ignore = "Run alone. Fresh VICTORY_VOICE_DIR, VICTORY_VOICE_TRACE, VICTORY_VOICE_LINE and VICTORY_VOICE_WAV"]
fn preview_local_take() {
    use opus_pure::OpusDecoder;
    use std::{env, fs, io::Write, path::PathBuf, time::Duration};
    let dest = PathBuf::from(env::var_os("VICTORY_VOICE_DIR").unwrap());
    victory_core::ensure_outside_repo(&dest).unwrap();
    fs::create_dir(&dest).unwrap();
    fs::create_dir(dest.join("takes")).unwrap();
    let root = PathBuf::from(env::var_os("VICTORY_VOICE_TRACE").unwrap());
    let name = env::var("VICTORY_VOICE_LINE").unwrap();
    assert!(name.len() == 24 && name.bytes().all(|c| c.is_ascii_hexdigit()));
    let mut entry: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join(format!("{name}.json"))).unwrap()).unwrap();
    let mut wav = fs::read(env::var_os("VICTORY_VOICE_WAV").unwrap()).unwrap();
    let key = blake3::hash(&wav).to_string();
    fs::write(dest.join("takes").join(format!("{key}.wav")), &wav).unwrap();
    entry["take"] = key.into();
    let manifest = serde_json::json!({"version":1,"entries":[entry]});
    let current = dest.join("current.json");
    fs::write(&current, manifest.to_string()).unwrap();
    let mut original = wav.clone();
    let expected = wav.clone();
    let bridge = files::start().unwrap();
    for _ in 0..100 {
        if !bridge.book.read().unwrap().active.0.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut decoder = OpusDecoder::new(48000, 1).unwrap();
    let mut cursor = Cursor::default();
    let mut pos = 0;
    let skip = entry["skip"].as_u64().unwrap() as usize;
    let count = entry["samples"].as_u64().unwrap() as usize;
    for i in 0..entry["packets"].as_array().unwrap().len() {
        let bytes = fs::read(root.join("trace").join(&name).join(format!("{i}.opus"))).unwrap();
        let mut pcm = [0.; 5760];
        let n = decoder.decode(&bytes, 5760, &mut pcm).unwrap();
        let dry = pcm;
        cursor.receive(&bridge, &bytes, &mut pcm[..n]);
        for j in 0..n {
            if (skip..skip + count).contains(&pos) {
                let at = 44 + (pos - skip) * 2;
                let encode = |v: f32| ((v * 32768.).round() as i16).to_le_bytes();
                wav[at..at + 2].copy_from_slice(&encode(pcm[j]));
                original[at..at + 2].copy_from_slice(&encode(dry[j]));
                if pos < 960 {
                    assert_eq!(pcm[j], dry[j]);
                }
                if pos >= 960 + 96 {
                    assert_eq!(&wav[at..at + 2], &expected[at..at + 2]);
                }
            }
            pos += 1;
        }
    }
    assert!(pos >= skip + count);
    assert_ne!(original, wav);
    for _ in 0..100 {
        if dest.join("last.json").exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let last: serde_json::Value =
        serde_json::from_slice(&fs::read(dest.join("last.json")).unwrap()).unwrap();
    assert_eq!(last["id"], name);
    assert_eq!(last["replaced"], true);
    for (name, data) in [("original.wav", original), ("preview.wav", wav)] {
        fs::File::create_new(dest.join(name))
            .unwrap()
            .write_all(&data)
            .unwrap();
    }
    fs::write(&current, r#"{"version":1,"entries":[]}"#).unwrap();
    for _ in 0..100 {
        if bridge.book.read().unwrap().active.0.is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("worker did not remove the previous edition");
}
/// Run against the local cutscene exports and a published table. Replay all
/// channels, including music and narration which must never match.
#[test]
#[ignore = "VICTORY_VOICE_DIR must contain the local opening edition"]
fn replay_local_cutscene_channels() {
    fn walk(path: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(path).unwrap() {
            let item = entry.unwrap();
            let kind = item.file_type().unwrap();
            if kind.is_dir() {
                walk(&item.path(), files);
            } else if kind.is_file() && item.path().extension().is_some_and(|ext| ext == "opus") {
                files.push(item.path());
            }
        }
    }

    let dir = std::path::PathBuf::from(std::env::var_os("VICTORY_VOICE_DIR").unwrap());
    let base = dir.parent().unwrap().join("opening");
    let active: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(base.join("active.json")).unwrap()).unwrap();
    let mut expected = std::collections::BTreeMap::new();
    for row in &active {
        let channel = row["label"]
            .as_str()
            .unwrap()
            .split('/')
            .nth(1)
            .unwrap()
            .to_string();
        expected.insert(
            row["id"].as_str().unwrap().to_owned(),
            (
                channel,
                row["first"].as_u64().unwrap(),
                row["last"].as_u64().unwrap(),
            ),
        );
    }
    assert!(!expected.is_empty());
    let book = files::load(&dir).unwrap();
    let (b, rx) = bridge(book.0);
    let mut exports = Vec::new();
    walk(&base.join("source"), &mut exports);
    let mut total = 0;
    for path in &exports {
        let channel = path.file_stem().unwrap().to_str().unwrap();
        let data = std::fs::read(path).unwrap();
        let mut bytes = &data[..];
        let mut packet = Vec::new();
        let mut cursor = Cursor::default();
        let mut number = 0u64;
        while !bytes.is_empty() {
            assert_eq!(&bytes[..4], b"OggS");
            let (header, mut body) = bytes.split_at(27 + usize::from(bytes[26]));
            for &size in &header[27..] {
                let (chunk, tail) = body.split_at(usize::from(size));
                body = tail;
                packet.extend_from_slice(chunk);
                if size == 255 {
                    continue;
                }
                if !packet.starts_with(b"OpusHead") && !packet.starts_with(b"OpusTags") {
                    let mut pcm = [0f32; 960];
                    cursor.receive(&b, &packet, &mut pcm);
                    if let Ok(hit) = rx.try_recv() {
                        assert!(hit.replaced);
                        let id = std::str::from_utf8(&hit.id).unwrap();
                        let (name, first, last) = expected.remove(id).unwrap_or_else(|| {
                            panic!("Unexpected match {id} in {channel} at {number}")
                        });
                        assert_eq!(name, channel);
                        assert!((first..last).contains(&number));
                    }
                    number += 1;
                    total += 1;
                }
                packet.clear();
            }
            bytes = body;
        }
    }
    println!(
        "{} channels, {} packets, {} / {} hits",
        exports.len(),
        total,
        active.len() - expected.len(),
        active.len()
    );
    assert!(expected.is_empty(), "Missing: {expected:?}");
}

mod detection;
