//! An independent check of full decoded speech, after bilingual + voice matching.
//! Only correct a constant start offset. Do not warp words or skip the ending.
use super::*;

#[derive(Clone, Copy, Serialize)]
pub(super) struct Check {
    pub kind: &'static str,
    pub score: f64,
    pub offset: i32,
}
const FRAME: usize = 96; // 2 ms at 48 kHz
const WINDOW: usize = 5760;

fn envelope(x: &[i16]) -> Vec<f64> {
    x.chunks(FRAME)
        .map(|w| w.iter().map(|&y| f64::from(y).powi(2)).sum::<f64>().sqrt())
        .collect()
}
fn align(a: &[i16], b: &[i16]) -> i32 {
    let ea = envelope(a);
    let eb = envelope(b);
    let mut best = (0., 0);
    for lag in -125_i32..=125 {
        let start = (-lag).max(0) as usize;
        let other = lag.max(0) as usize;
        let score = ea
            .iter()
            .skip(start)
            .zip(eb.iter().skip(other))
            .map(|(x, y)| x * y)
            .sum::<f64>();
        if score > best.0 {
            best = (score, lag);
        }
    }
    let peak = ea
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .unwrap()
        .0
        * FRAME;
    let lo = peak.saturating_sub(2048);
    let hi = a.len().min(peak + 2048);
    let dot = |s: i32| {
        (lo..hi)
            .step_by(4)
            .map(|i| i64::from(a[i]) * i64::from(*b.get((i as i32 + s) as usize).unwrap_or(&0)))
            .sum::<i64>()
    };
    let mid = best.1 * FRAME as i32;
    (mid - 144..=mid + 144)
        .chain([0])
        .max_by_key(|&s| dot(s))
        .unwrap()
}
fn check(a: &[i16], b: &[i16]) -> Check {
    if a == b && a.iter().any(|&v| v != 0) {
        return Check {
            kind: "identical",
            score: 1.,
            offset: 0,
        };
    }
    let offset = align(a, b);
    let start = (-offset).max(0) as usize;
    let other = offset.max(0) as usize;
    let size = (a.len() + other).max(b.len() + start);
    let mut blocks = Vec::new();
    let (mut aa, mut bb, mut ab) = (0., 0., 0.);
    for left in (0..size).step_by(WINDOW) {
        let (mut xx, mut yy, mut xy) = (0., 0., 0.);
        for i in left..size.min(left + WINDOW) {
            let x = f64::from(*a.get(i.wrapping_sub(other)).unwrap_or(&0));
            let y = f64::from(*b.get(i.wrapping_sub(start)).unwrap_or(&0));
            xx += x * x;
            yy += y * y;
            xy += x * y;
        }
        aa += xx;
        bb += yy;
        ab += xy;
        blocks.push((xx, yy, xy));
    }
    let cos = |x: f64, y: f64, z: f64| (z / (x * y).sqrt().max(1.)).clamp(-1., 1.);
    let score = cos(aa, bb, ab);
    // Compare every audible region, including padded non-overlapping ends.
    let strong = score >= 0.97
        && blocks
            .iter()
            .all(|&(x, y, z)| (x < aa * 0.0001 && y < bb * 0.0001) || cos(x, y, z) >= 0.9);
    Check {
        kind: if strong { "close" } else { "different" },
        score,
        offset,
    }
}
fn read(dir: &Path, r: &Recording, hash: Digest) -> Result<Vec<i16>> {
    let path = root_file(dir, &format!("voice-wav/{:024x}.wav", r.id))?;
    ensure!(fs::metadata(&path)?.len() <= 64 << 20);
    let bytes = fs::read(path)?;
    ensure!(
        *blake3::hash(&bytes).as_bytes() == hash,
        "Изменилась запись {:024x}",
        r.id
    );
    let mut w = hound::WavReader::new(std::io::Cursor::new(bytes))?;
    let spec = w.spec();
    ensure!(
        spec.channels == 1
            && spec.sample_rate == 48000
            && spec.bits_per_sample == 16
            && w.duration() == r.samples
            && r.samples >= 43200
    );
    Ok(w.samples().collect::<hound::Result<_>>()?)
}
pub(super) fn assess(dir: &Path, inv: &Inventory, matches: &mut compare::Matches) -> Result<()> {
    if !dir.join("voice-ready.tsv").is_file() {
        return Ok(());
    }
    let mut hashes = HashMap::new();
    input::tsv(
        &root_file(dir, "voice-ready.tsv")?,
        "id\thz\tsamples\twavSamples\tbytes\thash",
        |row| {
            let key = id(row[0])?;
            ensure!(row[1] == "48000" && row[2] == row[3]);
            ensure!(
                hashes
                    .insert(key, *blake3::Hash::from_hex(row[5])?.as_bytes())
                    .is_none()
            );
            Ok(())
        },
    )?;
    for (&i, &(j, _)) in &matches.same_voice {
        let a = &inv.audio[i];
        let b = &inv.audio[j];
        if let (Some(ha), Some(hb)) = (hashes.get(&a.id), hashes.get(&b.id)) {
            let a = read(dir, a, *ha)?;
            let b = read(dir, b, *hb)?;
            matches.wave.insert(i, check(&a, &b));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detect_offset_gain_and_a_missing_quiet_word() {
        let mut seed = 11_u32;
        let a: Vec<_> = (0..48000)
            .map(|i| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let x = (seed >> 16) as i16;
                if i >= 40960 {
                    x / 20
                } else if (9000..15000).contains(&i) {
                    x / 2
                } else {
                    x / 6
                }
            })
            .collect();
        assert_eq!(check(&a, &a).kind, "identical");
        let mut b = vec![0; 1729];
        b.extend(a.iter().map(|&x| x * 2));
        let m = check(&a, &b);
        assert_eq!((m.offset, m.kind), (1729, "close"));
        assert_eq!(check(&b, &a).offset, -1729);
        b.truncate(1729 + 40960);
        let m = check(&a, &b);
        assert!(m.score > 0.97);
        assert_eq!(m.kind, "different");
        assert_eq!(check(&a, &vec![0; a.len()]).kind, "different");
    }
}
