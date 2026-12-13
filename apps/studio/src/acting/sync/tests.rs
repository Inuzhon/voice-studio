use super::*;
use voice_live::Packet;

fn route() -> Route {
    Route {
        scene: true,
        standalone: true,
        id: "1".repeat(24),
        samples: 48000,
        skip: 312,
        take: None,
        packets: (0..51)
            .map(|p| Packet {
                frames: 960,
                hash: format!("{:064x}", if (10..16).contains(&p) { 95 } else { p }),
            })
            .collect(),
    }
}

#[test]
fn preview_keeps_clock_and_only_removes_confirmed_silence() {
    let r = route();
    let mut source = vec![200; 48000];
    let gap = 9288..15048;
    assert!(pauses::silence(&r, &source).is_empty());
    source[gap.clone()].fill(0);
    let spans = pauses::silence(&r, &source);
    assert_eq!(spans, vec![gap.clone()]);
    let mut take = vec![1200; 48000];
    assert_eq!(lost(&take, &spans), 120 * MS);
    let preview = simulate(&take, &spans);
    assert_eq!(preview.len(), take.len());
    assert_eq!(lost(&preview, &spans), 0);
    assert_eq!(preview[gap.start - 1], 1200);
    assert_eq!(preview[gap.end], 1200);
    take[gap].fill(320);
    assert_eq!(lost(&take, &spans), 0);
}

#[test]
fn shortlist_rejects_stale_bytes_and_stops_before_reading() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let takes = directory(dir.path(), "takes")?;
    let mut r = route();
    let encoded = audio::encoded(&vec![501; 48000])?;
    let hash = blake3::hash(&encoded).to_string();
    let path = takes.join(format!("{hash}.wav"));
    r.take = Some(hash);
    let book = Table {
        version: 1,
        entries: vec![r],
    };
    assert_eq!(
        shortlist(&book, dir.path(), &|| true)
            .err()
            .unwrap()
            .to_string(),
        "Анализ остановлен"
    );
    fs::write(&path, encoded)?;
    assert_eq!(shortlist(&book, dir.path(), &|| false)?[0].1, 120 * MS);
    audio::write(&path, &vec![502; 48000])?;
    assert!(shortlist(&book, dir.path(), &|| false).is_err());
    Ok(())
}

#[test]
fn word_timing_threshold_counts_partial_frames_exactly() {
    let mut pcm = vec![328; 100 * MS];
    assert_eq!(active(&pcm), LIMIT);
    pcm.pop();
    assert!(active(&pcm) < LIMIT);
    pcm.fill(327);
    assert_eq!(active(&pcm), 0);
}
