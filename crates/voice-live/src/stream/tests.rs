use super::*;
use crate::{Packet, Route, Table};
use tempfile::tempdir;

fn route(id: u64, samples: u32) -> Route {
    let packets = (0..samples.div_ceil(960))
        .map(|_| Packet {
            hash: "a1".repeat(32),
            frames: 960,
        })
        .collect();
    Route {
        id: format!("{id:024x}"),
        samples,
        skip: 0,
        scene: false,
        standalone: false,
        take: None,
        packets,
    }
}

fn take(r: &mut Route, live: &Path, rate: u32) -> Result<PathBuf> {
    let dir = live.join("takes");
    fs::create_dir_all(&dir)?;
    let input = dir.join("tmp.wav");
    let mut wav = hound::WavWriter::create(
        &input,
        hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for i in 0..r.samples {
        wav.write_sample((i as i16).wrapping_sub(400))?;
    }
    wav.finalize()?;
    let hash = blake3::hash(&fs::read(&input)?).to_string();
    let path = dir.join(format!("{hash}.wav"));
    fs::rename(input, &path)?;
    r.take = Some(hash);
    Ok(path)
}

#[test]
fn record_layout_checksum_and_tail_clipping() -> Result<()> {
    let root = tempdir()?;
    let dest = root.path().join("pack");
    let mut long = route(42, 3900);
    long.skip = 312;
    long.story_resume(true);
    let a = take(&mut long, root.path(), 48000)?;
    let mut short = route(43, 120);
    let b = take(&mut short, root.path(), 48000)?;
    let table = Table {
        version: 1,
        entries: vec![long, route(44, 960)],
    };
    let mut out = Export::new(Some(&dest))?;
    out.table(&table, root.path())?;
    out.append(&short, Some(&b))?;
    assert!(!dest.exists());
    let report = out.finish()?;
    assert_eq!((report.routes, report.takes, report.packets), (3, 2, 7));
    assert_eq!(report.prefix_bytes, 2 * (3840 + 120));
    assert_eq!(report.pcm_bytes, 2 * (3900 + 120));
    let marker: serde_json::Value = serde_json::from_slice(&fs::read(dest.join("current.json"))?)?;
    assert_eq!(marker["version"], 2);
    let key = marker["index"].as_str().unwrap();
    let bytes = fs::read(dest.join("indices").join(format!("{key}.bin")))?;
    assert_eq!(key, blake3::hash(&bytes).to_string());
    assert_eq!(report.index.as_deref(), Some(key));
    let index = dest.join("indices").join(format!("{key}.bin"));
    let ids = published(&index, blake3::Hash::from_hex(key)?)?;
    assert_eq!(
        ids,
        HashSet::from([format!("{:024x}", 42), format!("{:024x}", 43)])
    );
    assert!(published(&index, blake3::hash(b"tamper")).is_err());
    assert_eq!(bytes.len() as u64, report.index_bytes);
    assert_eq!(&bytes[..16], b"VODKAV02\x03\0\0\0\x07\0\0\0");
    let mut p = 16;
    for (r, src, flags) in [
        (&table.entries[0], Some(&a), 7u32),
        (&table.entries[1], None, 0),
        (&short, Some(&b), 2),
    ] {
        assert_eq!(&bytes[p..p + 11], &[0; 11]);
        assert_eq!(bytes[p + 11], u8::from_str_radix(&r.id[22..], 16)?);
        assert_eq!(bytes[p + 12..p + 16], r.samples.to_le_bytes());
        assert_eq!(bytes[p + 16..p + 18], (r.skip as u16).to_le_bytes());
        assert_eq!(
            bytes[p + 18..p + 20],
            (r.packets.len() as u16).to_le_bytes()
        );
        assert_eq!(bytes[p + 20..p + 24], flags.to_le_bytes());
        let hash = r.take.as_ref().map(blake3::Hash::from_hex).transpose()?;
        assert_eq!(
            &bytes[p + 24..p + 56],
            hash.as_ref().map_or(&[0; 32], blake3::Hash::as_bytes)
        );
        p += 56;
        for _ in &r.packets {
            assert_eq!(bytes[p..p + 32], [0xa1; 32]);
            assert_eq!(bytes[p + 32..p + 34], 960u16.to_le_bytes());
            p += 34;
        }
        if let Some(path) = src {
            let n = r.samples.min(3840) as usize * 2;
            let file = fs::read(path)?;
            assert_eq!(&bytes[p..p + n], &file[44..44 + n]);
            assert_eq!(
                fs::read(dest.join("takes").join(path.file_name().unwrap()))?,
                file
            );
            p += n;
        }
    }
    assert_eq!(p, bytes.len());
    assert!(Export::new(Some(&dest)).is_err());
    // Mutable supplemental material must never alias the delivered audio.
    fs::write(&b, "edited")?;
    assert_eq!(
        fs::metadata(dest.join("takes").join(b.file_name().unwrap()))?.len(),
        284
    );
    Ok(())
}

#[test]
fn invalid_source_never_becomes_visible() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("export");
    let mut bad = route(1, 960);
    let wav = take(&mut bad, dir.path(), 44100)?;
    let mut out = Export::new(Some(&path))?;
    out.append(&route(2, 240), None)?;
    assert!(out.append(&bad, Some(&wav)).is_err());
    assert!(out.finish().is_err());
    assert!(!path.exists());
    let mut r = route(3, 120);
    let input = take(&mut r, dir.path(), 48000)?;
    fs::write(&input, [0; 284])?;
    assert!(Export::new(None)?.append(&r, Some(&input)).is_err());
    assert!(Export::new(None)?.append(&r, None).is_err());
    let mut out = Export::new(None)?;
    out.append(&route(1, 240), None)?;
    assert!(out.append(&route(1, 240), None).is_err());
    Ok(())
}

#[test]
fn append_after_full_legacy_table_preserves_all_records() -> Result<()> {
    let root = tempdir()?;
    let output = root.path().join("stream");
    let table = Table {
        version: 1,
        entries: (0..10_000).map(|id| route(id, 120)).collect(),
    };
    table.check()?;
    let mut export = Export::new(Some(&output))?;
    export.table(&table, root.path())?;
    let mut extra = route(10_000, 256);
    let source = take(&mut extra, root.path(), 48000)?;
    export.append(&extra, Some(&source))?;
    let report = export.finish()?;
    assert_eq!(report.routes, 10_001);
    assert_eq!(report.packets, 10_001);
    assert_eq!(report.takes, 1);
    let file = output.join(format!("indices/{}.bin", report.index.unwrap()));
    let index = fs::read(file)?;
    assert_eq!(index[8..12], 10_001u32.to_le_bytes());
    assert_eq!(index[12..16], 10_001u32.to_le_bytes());
    let last = 16 + 10_000 * 90;
    assert_eq!(index[last + 8..last + 12], 10_000u32.to_be_bytes());
    assert_eq!(index[last + 90..], fs::read(source)?[44..]);
    Ok(())
}

#[test]
fn preview_supports_large_catalogues_but_retains_bounds() -> Result<()> {
    let mut preview = Export::new(None)?;
    let mut r = route(0, 120);
    for id in 0..100_001 {
        r.id = format!("{id:024x}");
        preview.append(&r, None)?;
    }
    let report = preview.finish()?;
    assert_eq!(report.routes, 100_001);
    assert_eq!(report.index_bytes, 16 + 90 * 100_001);
    assert!(report.index.is_none());
    for (routes, packets, bytes) in [(MAX_ROUTES, 0, 16), (0, MAX_PACKETS, 16), (0, 0, MAX_INDEX)] {
        let mut preview = Export::new(None)?;
        preview.stats.routes = routes;
        preview.stats.packets = packets;
        preview.stats.index_bytes = bytes;
        assert!(preview.append(&r, None).is_err());
    }
    let mut preview = Export::new(None)?;
    let dir = tempdir()?;
    let file = take(&mut r, dir.path(), 48000)?;
    preview.stats.prefix_bytes = MAX_PREFIX;
    assert!(preview.append(&r, Some(&file)).is_err());
    Ok(())
}
