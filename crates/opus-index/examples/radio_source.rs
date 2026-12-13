//! Collect the separate Studio --chase jobs and Match32 candidates. Keep
//! the untouched transcripts and the chosen reading separate for review.
//! Run --partial to make a review checklist. Listen to the unconfirmed clips,
//! correct the text and mark them audio-reviewed in radio-review.tsv.
//! The final pass refuses to publish a guess for a missing or imperfect match.
use anyhow::{Context, Result, ensure};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::Path;

fn rows<const N: usize>(s: &str) -> Result<Vec<[&str; N]>> {
    s.trim_start_matches('\u{feff}')
        .lines()
        .skip(1)
        .filter(|line| !line.is_empty())
        .map(|row| {
            row.split('\t')
                .collect::<Vec<_>>()
                .try_into()
                .map_err(|_| anyhow::anyhow!("Expected {N} fields in {row}"))
        })
        .collect()
}
fn id_ok(s: &str) -> bool {
    s.len() == 24 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn header(text: &str, expected: &str) -> Result<()> {
    ensure!(
        text.trim_start_matches('\u{feff}').lines().next() == Some(expected),
        "Expected columns {expected}"
    );
    Ok(())
}
fn checked_wav(path: &Path, n: u32) -> Result<()> {
    let f = hound::WavReader::open(path)?;
    let spec = f.spec();
    ensure!(
        spec.channels == 1
            && spec.sample_rate == 48000
            && spec.bits_per_sample == 16
            && spec.sample_format == hound::SampleFormat::Int
    );
    ensure!(
        n > 0 && (u64::from(f.duration()) * 2).abs_diff(3 * u64::from(n)) <= 2,
        "Wrong playback duration for {}",
        path.display()
    );
    Ok(())
}
fn save(path: &Path, text: &str) -> Result<()> {
    if path.exists() {
        ensure!(
            fs::read_to_string(path)? == text,
            "Refusing to overwrite {}",
            path.display()
        );
        return Ok(());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(text.as_bytes())?;
    tmp.persist_noclobber(path)?;
    Ok(())
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(
        args.len() == 2 || args.len() == 3 && (args[2] == "--partial" || args[2] == "--candidate"),
        "radio_source <current-police.tsv> <radio-dir> [--partial|--candidate]"
    );
    let partial = args.len() == 3 && args[2] == "--partial";
    let candidate = args.len() == 3 && args[2] == "--candidate";
    let dir = Path::new(&args[1]).canonicalize()?;
    let chase = dir.join("work/voice-studio/chase");
    let originals = dir.join("originals");
    fs::create_dir_all(&originals)?;
    ensure!(originals.canonicalize()?.starts_with(&dir));
    let current = fs::read_to_string(&args[0])?;
    header(
        &current,
        "id\tgroup\taction\tsame_audio\tprofile\tlabel\tru\tplays",
    )?;
    let selected = rows::<8>(&current)?
        .into_iter()
        .filter(|r| matches!(r[1], "center" | "heli"))
        .collect::<Vec<_>>();
    ensure!(!selected.is_empty(), "No radio lines in selected queue");
    let mut ids = HashSet::new();
    for r in &selected {
        ensure!(id_ok(r[0]) && ids.insert(r[0]) && r[7].parse::<u32>()? > 0);
    }
    let review = dir.join("radio-review.tsv");
    let overrides = if review.try_exists()? {
        fs::read_to_string(review)?
    } else {
        String::new()
    };
    if !overrides.is_empty() {
        header(&overrides, "id\tasr\ttext\tquality")?;
    }
    let mut choices = HashMap::new();
    for [id, asr, text, quality] in rows(&overrides)? {
        ensure!(
            ids.contains(id)
                && !text.trim().is_empty()
                && matches!(quality, "audio-reviewed" | "dictionary-reviewed")
                && choices.insert(id, (asr, text, quality)).is_none()
        );
    }
    let mut records = HashMap::new();
    let mut audit = String::from("id\tgroup\tstream\tms\tasr\tnearest\tdist\tsecond\tdist2\n");
    let mut checklist = String::from("id\tasr\ttext\tquality\n");
    for (group, alias, bank) in [
        ("heli", "heli", "0x8d69c701181f6777/"),
        ("center", "central", "0xd22595cd38f2e2ed/"),
    ] {
        let job = chase.join("jobs").join(group);
        let subset = fs::read_to_string(job.join("subset.tsv"))?;
        header(
            &subset,
            "id\tarchive\tselector\tstream\tsamples48k\toffset\tsize\tstreams\tname32",
        )?;
        let mut registry = HashMap::new();
        let mut streams = HashSet::new();
        for [id, archive, sel, stream, n, _, _, _, _] in rows(&subset)? {
            ensure!(
                id_ok(id) && ids.contains(id) && archive == "audio.rpf" && sel.starts_with(bank)
            );
            ensure!(
                streams.insert(stream),
                "Ambiguous stream {stream} in {group}. Split this job by container."
            );
            ensure!(registry.insert(id, (stream, n.parse::<u32>()?)).is_none());
        }
        let source = fs::read_to_string(job.join("text-0.tsv"))?;
        header(&source, "id\tstream\tms\ttext")?;
        let matches =
            fs::read_to_string(chase.join(format!("speechmap/{alias}-text-0-fuzzy32.tsv")))?;
        header(&matches, "stream\tms\tasr\tnearest\tdist\tsecond\tdist2")?;
        let mut dictionary = HashMap::new();
        for line in rows::<7>(&matches)? {
            ensure!(dictionary.insert(line[0], line).is_none());
        }
        for [id, stream, ms, asr] in rows(&source)? {
            let (s, n) = registry.remove(id).context("ASR missing from subset")?;
            ensure!(s == stream && n / 32 == ms.parse::<u32>()?);
            let input = job.join(format!("wav/{id}.radio.wav"));
            checked_wav(&input, n)?;
            let target = originals.join(format!("{id}.wav"));
            if !target.try_exists()? {
                let mut file = tempfile::NamedTempFile::new_in(&originals)?;
                std::io::copy(&mut fs::File::open(&input)?, &mut file)?;
                file.persist_noclobber(&target)?;
            }
            ensure!(
                fs::read(&input)? == fs::read(&target)?,
                "Original mismatch for {id}"
            );
            let Some([_, duration, raw, nearest, d, second, d2]) = dictionary.remove(stream) else {
                let (check, text, quality) = choices.remove(id).unwrap_or((asr, asr, "asr-review"));
                ensure!(
                    check == asr && (partial || quality != "asr-review"),
                    "No dictionary row for {id}"
                );
                checklist.push_str(&format!("{id}\t{asr}\t{text}\tpending\n"));
                audit.push_str(&format!("{id}\t{group}\t{stream}\t{ms}\t{asr}\t\t\t\t\n"));
                ensure!(
                    records
                        .insert(id.to_owned(), (group, format!("{ms}\t{text}\t\t{quality}")))
                        .is_none()
                );
                continue;
            };
            ensure!(ms == duration && asr == raw);
            let first = d.parse::<usize>()?;
            let next = d2.parse::<usize>()?;
            ensure!(next >= first && !nearest.is_empty() && second != nearest && !asr.is_empty());
            let (text, quality) = if let Some((check, text, q)) = choices.remove(id) {
                ensure!(check == asr, "ASR changed for {id}");
                (text, q)
            } else if first == 0 && next > 0 {
                (nearest, "asr-dictionary")
            } else if first <= 2 && next > first {
                (nearest, "dictionary-likely")
            } else {
                (asr, "asr-review")
            };
            if quality != "asr-dictionary" {
                let draft = clean(if quality == "asr-review" {
                    nearest
                } else {
                    text
                });
                checklist.push_str(&format!("{id}\t{asr}\t{draft}\tpending\n"));
                ensure!(
                    partial || quality.ends_with("-reviewed"),
                    "Review required for {id}"
                );
            }
            let en = clean(text);
            let alt = if en == clean(nearest) {
                second
            } else {
                nearest
            };
            audit.push_str(&format!(
                "{id}\t{group}\t{stream}\t{ms}\t{asr}\t{nearest}\t{d}\t{second}\t{d2}\n"
            ));
            let row = format!("{ms}\t{en}\t{alt}\t{quality}");
            ensure!(records.insert(id.to_owned(), (group, row)).is_none());
        }
        ensure!(dictionary.is_empty() && (registry.is_empty() || partial));
    }
    ensure!(partial || records.len() == selected.len() && choices.is_empty());
    let mut out = String::from("id\tgroup\tplays\tms\ten\tmatch\tquality\n");
    for [id, group, _, _, _, _, _, plays] in selected {
        if let Some((g, text)) = records.get(id) {
            ensure!(group == *g);
            out.push_str(&format!("{id}\t{group}\t{plays}\t{text}\n"));
        }
    }
    let stage = if partial {
        ".partial"
    } else if candidate {
        ".candidate"
    } else {
        ""
    };
    if partial {
        save(&dir.join("radio-review.pending.tsv"), &checklist)?;
    }
    save(&dir.join(format!("radio-audit{stage}.tsv")), &audit)?;
    save(&dir.join(format!("radio{stage}.tsv")), &out)?;
    eprintln!("{} verified addresses", records.len());
    Ok(())
}
// Literal and slot boundaries without intervening spaces in the English
// export. These corrections only restore spaces, never add or remove words.
fn clean(s: &str) -> String {
    s.replace("theirfront", "their front")
        .replace("trespassingin ", "trespassing in ")
        .replace("robberyin ", "robbery in ")
        .replace("theftin ", "theft in ")
        .replace("vehiclein ", "vehicle in ")
        .replace("vandalismat ", "vandalism at ")
        .replace("yellowtruck", "yellow truck")
        .replace("destructionin ", "destruction in ")
        .replace("assaultin ", "assault in ")
        .replace("drivingin ", "driving in ")
        .replace("driveron ", "driver on ")
        .replace("assaulton ", "assault on ")
        .replace("bluemuscle", "blue muscle")
        .replace(" isa latina", " is a latina")
        .replace(" ismedium", " is medium")
        .replace("greyscuba", "grey scuba")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bom_crlf_and_empty_tail_are_supported() -> Result<()> {
        let source = "\u{feff}one\ttwo\r\nx\t\r\n\r\n";
        header(source, "one\ttwo")?;
        assert_eq!(rows::<2>(source)?, vec![["x", ""]]);
        assert!(rows::<3>(source).is_err());
        assert!(header(source, "one").is_err());
        Ok(())
    }
    #[test]
    fn wrong_clock_and_channels_are_rejected() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for (rate, channels, samples, valid) in [
            (48000, 1, 480, true),
            (48000, 1, 320, false),
            (32000, 1, 320, false),
            (48000, 2, 480, false),
        ] {
            let path = dir.path().join("test.wav");
            let spec = hound::WavSpec {
                channels,
                sample_rate: rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut writer = hound::WavWriter::create(&path, spec)?;
            for _ in 0..samples * channels {
                writer.write_sample(0i16)?;
            }
            writer.finalize()?;
            assert_eq!(checked_wav(&path, 320).is_ok(), valid);
        }
        Ok(())
    }
    #[test]
    fn dictionary_cleanup_preserves_numbers_actors_and_negation() {
        let s = "4-8-4 did not report a yellowtruck drivingin Southside.";
        assert_eq!(
            clean(s),
            "4-8-4 did not report a yellow truck driving in Southside."
        );
        assert_eq!(clean(s).replace(' ', ""), s.replace(' ', ""));
    }
    #[test]
    fn publication_is_idempotent_and_preserves_a_manual_edit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("radio.tsv");
        save(&path, "a")?;
        save(&path, "a")?;
        assert!(save(&path, "b").is_err());
        assert_eq!(fs::read(&path)?, b"a");
        Ok(())
    }
}
