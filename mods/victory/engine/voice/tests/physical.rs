//! An independent replay of local multichannel AWC pages through XApu.
//! Seek between pages and check the actual samples inside each speech cue.
use super::*;
use crate::modules::apu::{
    tests::{activate, connect, id, run},
    *,
};
use std::{fs, path::PathBuf};

fn pages(awc: &[u8], channel: usize, mut visit: impl FnMut(usize, usize, &[u8])) {
    let word = |p| u32::from_le_bytes(awc[p..p + 4].try_into().unwrap()) as usize;
    assert_eq!(word(4) >> 16, 0xff25);
    let n = word(8);
    let desc = 16 + 2 * n + 4 * (n + 1) + 4 * n;
    let format = word(desc) & 0x0fff_ffff;
    let data = word(desc + 8) & 0x0fff_ffff;
    let size = word(format + 4);
    assert_eq!(word(format + 8), n - 1);
    assert!(channel < n - 1);
    for block in 0..word(format) {
        let base = data + block * size;
        let count = |c| word(base + c * 24 + 4);
        let preceding: usize = (0..channel).map(count).sum();
        let total: usize = (0..n - 1).map(count).sum();
        let headers = (n - 1) * 24;
        let begin = base + (headers + total * 4).next_multiple_of(2048);
        for i in preceding..preceding + count(channel) {
            let first = word(base + headers + 4 * i) / 960;
            let pos = begin + i * 2048;
            let mut page = &awc[pos..pos + 2048];
            let mut j = 0;
            while page.len() >= 2 {
                let len = u16::from_le_bytes([page[0], page[1]]) as usize;
                if len == 0 {
                    break;
                }
                visit(first, j, &page[2..2 + len]);
                page = &page[2 + len..];
                j += 1;
            }
        }
    }
}

#[test]
#[ignore = "VICTORY_VOICE_DIR and local opening AWC files, run alone"]
fn replay_physical_dialogue() {
    let Some(dir) = std::env::var_os("VICTORY_VOICE_DIR").map(PathBuf::from) else {
        return;
    };
    // An opt-in integration run uses a fresh directory, since the real
    // publisher writes both playback and last-hit files next to its input.
    let fixture = std::env::var_os("VICTORY_VOICE_TEST_SOURCE").map(PathBuf::from);
    let root = fixture
        .clone()
        .unwrap_or_else(|| dir.parent().unwrap().join("opening"));
    let source = root.join("source");
    let rx = if fixture.is_some() {
        victory_core::ensure_outside_repo(&dir).unwrap();
        let live = root.parent().unwrap().join("live");
        fs::create_dir(&dir).expect("use a fresh VICTORY_VOICE_DIR for worker replay");
        fs::copy(live.join("current.json"), dir.join("current.json")).unwrap();
        if std::env::var("VICTORY_VOICE_TEST_RELAY").as_deref() == Ok("1") {
            // Explicit opt-in: send decoder counters to the local Studio but
            // keep all replay journals and hotkeys isolated from the game.
            fs::copy(live.join("studio.sync"), dir.join("studio.sync")).unwrap();
        }
        let table: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("current.json")).unwrap()).unwrap();
        fs::create_dir(dir.join("takes")).unwrap();
        for entry in table["entries"].as_array().unwrap() {
            if let Some(key) = entry["take"].as_str() {
                assert!(key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()));
                let path = format!("takes/{key}.wav");
                fs::copy(live.join(&path), dir.join(&path)).unwrap();
            }
        }
        None
    } else {
        let (b, rx) = bridge(files::load(&dir).unwrap().0);
        assert!(LIVE.set(Some(Arc::new(b))).is_ok());
        Some(rx)
    };
    let start_time = std::time::Instant::now();
    if rx.is_none() {
        prepare_voice().unwrap();
        let active = LIVE.get().unwrap().as_ref().unwrap();
        let count = active.book.read().unwrap().active.1.len();
        assert!(count > 0);
        println!(
            "catalogue ready before XApuConnect after {:?}, {count} anchors",
            start_time.elapsed()
        );
    }
    let (handle, _) = connect(DECODE_OPUS, 0, 0);
    let lines = fs::read_to_string(root.join("lines.txt")).unwrap();
    let mut failures = 0;
    let mut commands = 0u64;
    let dual = std::env::var_os("VICTORY_VOICE_TEST_DUAL").is_some();
    for (bank, folder, scene, stems) in [
        (
            "intro",
            "intro",
            "fbk_stry000_intro",
            ["0E951D14", "1DEBFBBB", "07748ECF"],
        ),
        (
            "cafe",
            "prolo",
            "int_prolo_int",
            ["063F9176", "00258545", "1726B340"],
        ),
        (
            "interview",
            "",
            "int_prolo_mcs2_interview_one",
            ["1104A83F", "15087017", "12972B36"],
        ),
        (
            "fail",
            "",
            "int_prolo_mcs6_robbery_fail",
            ["119DEC49", "066215D1", "113C2B88"],
        ),
        (
            "back",
            "",
            "int_prolo_mcs4_interview",
            ["0205FF14", "03F10318", "0B3A51A8"],
        ),
        (
            "ext",
            "",
            "int_prolo_ext",
            ["11CFF5EA", "1213766B", "04309AB0"],
        ),
    ] {
        let folder = if folder.is_empty() { scene } else { folder };
        let awc = fs::read(source.join(folder).join(format!("{scene}.awc"))).unwrap();
        let last = if matches!(bank, "intro" | "cafe" | "interview") {
            5
        } else {
            2
        };
        for (stream, channel) in [0, 1, last].into_iter().zip(stems) {
            let channels = if dual { 2 } else { 1 };
            let wav = fs::read(root.join(format!("prepared/{channel}.wav"))).unwrap();
            assert_eq!(&wav[36..40], b"data");
            let reference: Vec<_> = wav[44..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes(*b))
                .collect();
            let mut actual = vec![0i16; reference.len()];
            let mut next = 0;
            let mut starts = 0;
            let start = activate(0, channels, 1.);
            assert_eq!(run(handle, (&raw const start).cast()).error as u64, 0);
            pages(&awc, stream, |first, j, packet| {
                if j == 0 {
                    let mut reset = id(RESET, 0);
                    reset.options = RESET_DECODER;
                    assert_eq!(run(handle, &reset).error as u64, 0);
                    starts += 1;
                }
                let mut output = [0f32; 1920];
                let skip = if first + j == 0 { 312 } else { 0 };
                let command = Process {
                    id: id(PROCESS, 0),
                    pitch_ramp: 0.,
                    target_pitch: 1.,
                    first_frame: skip,
                    frame_count: 960 - skip,
                    input: packet.as_ptr(),
                    input_length: packet.len() as u32,
                    output: output.as_mut_ptr().cast(),
                    output_length: 3840 * channels,
                };
                let result = run(handle, (&raw const command).cast());
                commands += 1;
                assert_eq!(result.error as u64, 0);
                assert_eq!(result.frames as usize, 960 - skip as usize);
                if first + j < next {
                    return;
                }
                assert_eq!(first + j, next);
                let offset = (next * 960).saturating_sub(312).min(actual.len());
                for (dst, pair) in actual[offset..].iter_mut().zip(
                    output
                        .chunks_exact(channels as usize)
                        .take(result.frames as usize),
                ) {
                    if dual {
                        assert_eq!(pair[0], pair[1]);
                    }
                    *dst = (pair[0] * 32768.).round() as i16;
                }
                next += 1;
            });
            assert_eq!(run(handle, &id(DEACTIVATE, 0)).error as u64, 0);
            let mut ok = 0;
            let mut total = 0;
            let mut worst = 1f64;
            for line in lines.lines().filter(|l| l.starts_with(&format!("{bank} "))) {
                let mut times = line
                    .split_whitespace()
                    .skip(1)
                    .map(|p| p.parse::<usize>().unwrap() * 48);
                let range = times.next().unwrap()..times.next().unwrap();
                let mut good = 0f64;
                let mut energy = 0f64;
                for (&a, &b) in reference[range.clone()].iter().zip(&actual[range.clone()]) {
                    let power = f64::from(a).powi(2);
                    energy += power;
                    if a == b {
                        good += power;
                    }
                }
                if stream != 0 && energy == 0. {
                    continue;
                }
                assert!(energy > 0.);
                let share = good / energy;
                worst = worst.min(share);
                if good == energy {
                    ok += 1;
                } else if total - ok < 25 {
                    let mismatches: Vec<_> = (range.start..range.end)
                        .step_by(960)
                        .filter(|&p| {
                            let r = p..(p + 960).min(range.end);
                            reference[r.clone()]
                                .iter()
                                .zip(&actual[r])
                                .any(|(&a, &b)| a != b && a != 0)
                        })
                        .map(|i| i / 48)
                        .collect();
                    println!(
                        "  {}ms {:.3}% {:?}",
                        range.start / 48,
                        100. * share,
                        &mismatches[..mismatches.len().min(12)]
                    );
                }
                total += 1;
            }
            assert!(total > 0);
            failures += total - ok;
            println!(
                "{bank}/{stream}: {next} packets, {starts} pages, {} events, {ok}/{total} cues, worst {:.3}%",
                rx.as_ref()
                    .map_or_else(|| "worker".to_owned(), |r| r.try_iter().count().to_string()),
                100. * worst
            );
            if let Some(out) = std::env::var_os("VICTORY_VOICE_PREVIEW").map(PathBuf::from) {
                victory_core::ensure_outside_repo(&out).unwrap();
                let mut bytes = wav;
                for (dst, s) in bytes[44..].as_chunks_mut::<2>().0.iter_mut().zip(actual) {
                    *dst = s.to_le_bytes();
                }
                let name = if stream == 0 {
                    bank.to_owned()
                } else {
                    format!("{bank}-{stream}")
                };
                fs::write(out.join(format!("{name}.wav")), bytes).unwrap();
            }
        }
    }
    assert_eq!(XApuDisconnect(handle), S_OK);
    assert_eq!(failures, 0);
    if rx.is_none() {
        verify_worker(&dir, &root, commands, dual);
    }
}

fn verify_worker(dir: &std::path::Path, root: &std::path::Path, commands: u64, dual: bool) {
    use serde_json::Value;
    use std::collections::BTreeSet;
    let rows: Vec<Value> =
        serde_json::from_slice(&fs::read(root.join("active.json")).unwrap()).unwrap();
    let wanted: BTreeSet<_> = rows
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect();
    assert!(!wanted.is_empty());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let mut received = 0u64;
        let mut seen = BTreeSet::new();
        let data = fs::read_to_string(dir.join("playback.jsonl")).unwrap_or_default();
        for line in data.split_inclusive('\n').filter(|s| s.ends_with('\n')) {
            let row: Value = serde_json::from_str(line).unwrap();
            assert_eq!(row["pid"], std::process::id());
            received += row[if dual { "dual" } else { "mono" }].as_u64().unwrap();
            for hit in row["routes"].as_array().unwrap() {
                if hit["dub_frames"].as_u64().unwrap() > 0 {
                    seen.insert(hit["id"].as_str().unwrap().to_owned());
                }
            }
        }
        if received >= commands && seen == wanted {
            assert_eq!(received, commands);
            assert!(!dir.join("missing.jsonl").exists());
            println!(
                "worker journal: {received} commands, {} dubbed routes",
                seen.len()
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "received {received}/{commands}, routes {}/{}",
            seen.len(),
            wanted.len()
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
