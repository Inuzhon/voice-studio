//! Second-pass alignment for closely spaced words and recordings with a noise floor.
//! Work only in a low-energy interval next to two time-stamped words. Never
//! extrapolate a cut from word count, or overlap fragments of the same word.
use super::{MS, Span, asr};

fn quiet(s: &[i16]) -> bool {
    // About -43 dBFS, stricter than the loss meter. Retain low-energy
    // consonants on both sides and use a fade instead of a hard edge.
    s.iter().map(|&v| i64::from(v).pow(2)).sum::<i64>() < 225 * 225 * s.len() as i64
}

fn gaps(pcm: &[i16], words: &[asr::Word]) -> Vec<Span> {
    let mut runs = Vec::new();
    let mut a = 0;
    for (n, part) in pcm.chunks(2 * MS).enumerate() {
        if quiet(part) {
            continue;
        }
        let b = n * 2 * MS;
        if a > 0 && b - a >= 26 * MS {
            runs.push(a..b);
        }
        a = b + part.len();
    }
    let mut prev = 0;
    let mut selected = vec![];
    for pair in words.windows(2) {
        let end = (pair[0].end * 48000.) as usize;
        let start = (pair[1].start * 48000.) as usize;
        if start < end || start > pcm.len() {
            continue;
        }
        let mid = end + (start - end) / 2;
        let best = runs
            .iter()
            .filter(|r| {
                let p = r.start + r.len() / 2;
                let tolerance = if r.len() >= 60 * MS { 65 * MS } else { 26 * MS };
                r.start >= prev && p >= end.saturating_sub(tolerance) && p <= start + tolerance
            })
            .min_by_key(|r| {
                (r.start + r.len() / 2).abs_diff(mid) + 3 * (72 * MS).saturating_sub(r.len())
            });
        if let Some(r) = best {
            selected.push(r.clone());
            prev = r.end + 65 * MS;
        }
    }
    selected
}

pub(super) fn tighter(pcm: &[i16], words: &[asr::Word]) -> (Vec<i16>, Vec<usize>) {
    let mut cuts = vec![0];
    let mut out = Vec::with_capacity(pcm.len());
    let mut cursor = 0;
    for range in gaps(pcm, words) {
        let keep = (range.len() / 2).min(22 * MS);
        let edge = range.start;
        out.extend_from_slice(&pcm[cursor..edge]);
        for i in 0..keep {
            let gain = (keep - i).saturating_sub(6 * MS).min(6 * MS);
            out.push((i32::from(pcm[edge + i]) * gain as i32 / (6 * MS) as i32) as i16);
        }
        cuts.push(out.len());
        for i in 0..keep {
            let gain = i.saturating_sub(6 * MS).min(6 * MS);
            out.push((i32::from(pcm[range.end - keep + i]) * gain as i32 / (6 * MS) as i32) as i16);
        }
        cursor = range.end;
    }
    out.extend_from_slice(&pcm[cursor..]);
    // Some generated recordings include a very soft floor in the padding.
    // Suppress only the uninterrupted quiet leading and trailing regions.
    if let Some(n) = out.chunks(2 * MS).position(|s| !quiet(s)) {
        out[..(n * 2 * MS).saturating_sub(10 * MS)].fill(0);
    }
    if let Some(n) = out.chunks(2 * MS).rposition(|s| !quiet(s)) {
        let end = ((n + 1) * 2 * MS + 12 * MS).min(out.len());
        out[end..].fill(0);
    }
    out.resize(pcm.len(), 0);
    cuts.push(out.len());
    (out, cuts)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortens_only_between_words_and_preserves_samples() {
        let mut a = vec![3000; 48000];
        a[300 * MS..348 * MS].fill(0); // quiet consonant inside the first word
        a[480 * MS..620 * MS].fill(191);
        let words = [
            asr::Word {
                text: "раз".into(),
                start: 0.11,
                end: 0.45,
            },
            asr::Word {
                text: "два".into(),
                start: 0.65,
                end: 0.98,
            },
        ];
        let (b, cuts) = tighter(&a, &words);
        assert_eq!(b.len(), a.len());
        assert_eq!(cuts, vec![0, 502 * MS, a.len()]);
        assert_eq!(&b[..480 * MS], &a[..480 * MS]);
        assert_eq!(&b[524 * MS..904 * MS], &a[620 * MS..]);
        assert!(
            b[cuts[1] - 5 * MS..cuts[1] + 5 * MS]
                .iter()
                .all(|&x| x == 0)
        );
        assert_eq!(tighter(&a, &words[..1]).0, a);
    }
}
