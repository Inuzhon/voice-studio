use super::*;
use std::{fs, path::Path};

fn hash(n: u8) -> u64 {
    u64::from_le_bytes(blake3::hash(&[n; 32]).as_bytes()[..8].try_into().unwrap())
}

fn table(dir: &Path, lines: u32, mut rows: Vec<(u64, u64, [u8; 12], u32)>) {
    rows.sort_unstable();
    let mut bytes = vec![0; 48];
    bytes[..8].copy_from_slice(b"VSGLOB01");
    bytes[8..12].copy_from_slice(&lines.to_le_bytes());
    bytes[12..16].copy_from_slice(&(rows.len() as u32).to_le_bytes());
    for (a, b, raw, position) in rows {
        bytes.extend(a.to_le_bytes());
        bytes.extend(b.to_le_bytes());
        bytes.extend(raw);
        bytes.extend(position.to_le_bytes());
    }
    let checksum = blake3::hash(&bytes[48..]);
    bytes[16..48].copy_from_slice(checksum.as_bytes());
    fs::write(dir.join(global::FILE), bytes).unwrap();
}

fn fixture(dir: &Path) {
    table(dir, 2, vec![
        (hash(1), hash(2), [0xaa; 12], 1),
        (hash(3), hash(4), [0xaa; 12], 4),
        (hash(5), hash(6), [0xbb; 12], 7),
    ]);
}

fn observe(c: &mut Cursor, b: &Bridge, n: u8) {
    let mut pcm = [0.25; 960];
    c.receive(b, &[n; 32], &mut pcm);
    assert_eq!(pcm, [0.25; 960]);
}

#[test]
fn global_only_replay_seek_and_interleaving() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let (b, rx) = bridge(vec![]);
    b.book.write().unwrap().index = global::Index::load(dir.path()).unwrap();
    let mut c = Cursor::default();
    let mut d = Cursor::default();
    observe(&mut c, &b, 1);
    observe(&mut d, &b, 5);
    assert!(rx.try_recv().is_err());
    observe(&mut c, &b, 2);
    let first = rx.try_recv().unwrap();
    assert_eq!(first.id, [b'a'; 24]);
    assert!(!first.replaced);
    let mut dual = [0.25; 1920];
    d.receive_channels(&b, &[6; 32], &mut dual, 2);
    assert_eq!(dual, [0.25; 1920]);
    assert_eq!(rx.try_recv().unwrap().id, [b'b'; 24]);
    c.receive(&b, &[0; 2], &mut [0.; 960]);
    for n in [3, 4] {
        observe(&mut c, &b, n);
    }
    assert!(rx.try_recv().is_err(), "second anchor cannot repeat a start");
    for n in [1, 2, 0, 3, 4, 5, 6] {
        observe(&mut c, &b, n);
    }
    assert_eq!(rx.try_recv().unwrap().id, [b'a'; 24]);
    assert_eq!(rx.try_recv().unwrap().id, [b'b'; 24]);
    assert!(rx.try_recv().is_err());
}

#[test]
fn discontinuities_do_not_make_pairs() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let (b, rx) = bridge(vec![]);
    b.book.write().unwrap().index = global::Index::load(dir.path()).unwrap();
    let mut c = Cursor::default();
    for case in 0..5 {
        observe(&mut c, &b, 1);
        match case {
            0 => c.reset(),
            1 => c.receive(&b, &[1; 15], &mut [0.; 960]),
            2 => c.receive(&b, &[1; 32], &mut [0.; 480]),
            3 => c.receive(&b, &[], &mut [0.; 960]),
            _ => {
                let _guard = b.book.write().unwrap();
                observe(&mut c, &b, 8);
            }
        }
        observe(&mut c, &b, 2);
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn registered_takes_take_precedence_and_report_coverage() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    for replaced in [true, false] {
        let mut live = line(b'a', &[1, 2, 7, 3, 4], 0);
        for packet in &mut live.packets {
            packet.frames = 960;
        }
        live.samples = replaced.then(|| vec![8192; 4800]);
        let (b, rx) = bridge(vec![live]);
        b.book.write().unwrap().index = global::Index::load(dir.path()).unwrap();
        let mut c = Cursor::default();
        for n in [1, 2, 7, 3, 4] {
            let mut pcm = [0.; 960];
            c.receive(&b, &[n; 32], &mut pcm);
            assert_eq!(pcm[959], if n != 1 && replaced { 0.25 } else { 0. });
        }
        let hit = rx.try_recv().unwrap();
        assert_eq!(hit.id, [b'a'; 24]);
        assert_eq!(hit.replaced, replaced);
        assert!(rx.try_recv().is_err());
        files::report(dir.path(), &b.book.read().unwrap()).unwrap();
        for n in [3, 4] {
            observe(&mut c, &b, n);
        }
        assert!(rx.try_recv().is_err());
    }
    let rows = fs::read_to_string(dir.path().join("playback.jsonl")).unwrap();
    for row in rows.lines() {
        let json: serde_json::Value = serde_json::from_str(row).unwrap();
        assert_eq!(json["global_lines"], 2);
        assert_eq!(json["global_pairs"], 3);
    }
}

#[test]
fn global_integrity_and_pair_constraints() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let path = dir.join(global::FILE);
    fixture(dir);
    let mut bytes = fs::read(&path).unwrap();
    bytes[49] ^= 1;
    fs::write(&path, &bytes).unwrap();
    assert!(global::Index::load(dir).is_err());
    fs::write(&path, &bytes[..47]).unwrap();
    assert!(global::Index::load(dir).is_err());
    for (count, pairs) in [
        (1, vec![(1, 2, [0; 12], 0)]),
        (1, vec![(1, 1, [0; 12], 3)]),
        (2, vec![(1, 2, [0; 12], 1), (1, 2, [1; 12], 1)]),
        (2, vec![(1, 2, [0; 12], 1), (1, 3, [0; 12], 2)]),
        (1, (1..=5).map(|p| (0, u64::from(p), [0; 12], p)).collect()),
    ] {
        table(dir, count, pairs);
        assert!(global::Index::load(dir).is_err());
    }
}

// Keep the previous lookup path in this test only. Both variants use the
// same BLAKE3, sorted live table, scene map, mixer and event channel.
fn legacy(c: &mut Cursor, bridge: &Bridge, bytes: &[u8], pcm: &mut [f32]) {
    let packet = Packet { hash: *blake3::hash(bytes).as_bytes(), frames: pcm.len() };
    if c.book.is_some() {
        if c.advance(bridge, packet, bytes.len(), pcm) {
            return;
        }
        c.reset();
    }
    let Ok(edition) = bridge.book.try_read() else { return };
    let book = &edition.active;
    if book.0.is_empty() {
        return;
    }
    if let Some(p) = book.1.get(&packet).filter(|_| bytes.len() >= 16) {
        c.candidates = p.line..p.line + 1;
        c.index = p.index;
        c.offset = p.offset;
    } else {
        c.candidates = 0..book.0.len();
    }
    c.book = Some(Arc::clone(book));
    drop(edition);
    if !c.advance(bridge, packet, bytes.len(), pcm) {
        c.reset();
    }
}

fn payload(n: u64) -> [u8; 128] {
    let mut bytes = [0x78; 128];
    bytes[1..9].copy_from_slice(&n.to_le_bytes());
    bytes
}

fn fingerprint(n: u64) -> [u8; 32] {
    *blake3::hash(&payload(n)).as_bytes()
}

fn anchor(n: u64) -> u64 {
    u64::from_le_bytes(fingerprint(n)[..8].try_into().unwrap())
}

/// cargo test --release --locked -p victory-hle --lib bench_voice_pairs -- --ignored --nocapture
#[test]
#[ignore = "Interleaved release microbenchmark, no game or network"]
fn bench_voice_pairs() {
    use std::{hint::black_box, time::Instant};
    const LINES: u32 = 120_119;
    let dir = tempfile::tempdir().unwrap();
    let mut rows = Vec::new();
    for i in 0..LINES {
        let mut id = [0u8; 12];
        id[..4].copy_from_slice(&i.to_le_bytes());
        for pos in [1u32, 3, 5, 7] {
            let n = 8 * u64::from(i) + u64::from(pos);
            rows.push((anchor(n - 1), anchor(n), id, pos));
        }
    }
    table(dir.path(), LINES, rows);
    let start = Instant::now();
    let index = global::Index::load(dir.path()).unwrap();
    let load_time = start.elapsed();
    let mut lines = Vec::new();
    for i in 0..898u64 {
        let scene = i < 80;
        let len = if scene { 1000 } else { 12 };
        let base = 1_000_000 + i * 1000;
        lines.push(Line {
            scene,
            stats: Stats::default(),
            id: [b'f'; 24],
            skip: 30,
            packets: (base..base + len).map(|n| Packet { hash: fingerprint(n), frames: 960 }).collect(),
            samples: Some(vec![8192; len as usize * 960]),
        });
    }
    let (b, rx) = bridge(lines);
    b.book.write().unwrap().index = index;
    let mut packets = Vec::new();
    // 16 streams interleaved. Each stream has a live start, a scene
    // seek, one unregistered line with four anchors and unrelated audio.
    for frame in 0..1024 {
        for stream in 0..16 {
            let n = match frame {
                0..=11 => 1_080_000 + stream * 1000 + frame,
                256..=263 => 1_000_000 + stream * 1000 + frame,
                512..=519 => stream * 8 + frame - 512,
                _ => 2_000_000 + stream * 1024 + frame,
            };
            packets.push(payload(n));
        }
    }
    let run = |new: bool| {
        let mut pcm = [0.; 960];
        let mut cursors: [Cursor; 16] = Default::default();
        let start = Instant::now();
        for (i, bytes) in packets.iter().enumerate() {
            let c = &mut cursors[i % 16];
            if new {
                c.receive(&b, black_box(bytes), &mut pcm);
            } else {
                legacy(c, &b, black_box(bytes), &mut pcm);
            }
            black_box(&pcm);
        }
        let ns = start.elapsed().as_nanos() as f64 / packets.len() as f64;
        let (mut live, mut missing) = (0, 0);
        for hit in rx.try_iter() {
            if hit.replaced { live += 1 } else { missing += 1 }
        }
        assert!(live == 16 || live == 32);
        assert_eq!(missing, if new { 16 } else { 0 });
        ns
    };
    run(false);
    run(true);
    let mut results = [vec![], vec![]];
    for round in 0..41 {
        for n in [round % 2, 1 - round % 2] {
            results[n].push(run(n == 1));
        }
    }
    eprintln!("898 live, 80000 scene anchors, {LINES} global, {} pairs, index load {load_time:?}", LINES * 4);
    for (name, mut times) in ["legacy", "global"].into_iter().zip(results) {
        times.sort_unstable_by(f64::total_cmp);
        eprintln!("{name} median {:.1}, p95 {:.1} ns/packet (41 x {} packets)", times[20], times[38], packets.len());
    }
}
