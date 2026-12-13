//! Measure police audio and two *independent* English grammars offline.
//! Usage: police_text <studio>/chase <new-output-directory>
//!     [--audio <audio-ambient.tsv>] [--heli-fuzzy <heli-text-0-fuzzy32.tsv>] [--replace]
//! Nothing is read from the game, provider receipts or the running server.
//! Each TSV row identifies a recording. 'exact' confirms the local Russian
//! draft was attached to this ID. English transcripts are ASR only. A radio
//! actor is a routing group, not proof of a single human voice.
//! Expanded English combinations and repeated pieces are a separate estimate.
//! 'sentences' follows XML Sentences, 'reports' also requires a report link.
//! 'recursive_sentences' breaks down nested replacements where possible.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

#[path = "police_text/grammar.rs"]
mod grammar;
#[path = "police_text/ratios.rs"]
mod ratios;
#[path = "police_text/recordings.rs"]
mod recordings;
#[path = "police_text/sources.rs"]
mod sources;

const CENTRAL: &str = "0xd22595cd38f2e2ed";
const HELI: &str = "0x8d69c701181f6777";
const PED: &str = "0xdba16ef85233fb29";

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let replace = args.last().is_some_and(|s| s == "--replace");
    let args = &args[..args.len() - usize::from(replace)];
    const HELP: &str = "police_text <studio>/chase <output-directory> [--audio <audio-ambient.tsv>] [--heli-fuzzy <heli-text-0-fuzzy32.tsv>] [--replace]";
    ensure!(args.len() >= 2 && args.len().is_multiple_of(2), HELP);
    let (mut audio, mut fuzzy) = (None, None);
    for [flag, path] in args[2..].as_chunks::<2>().0 {
        match flag.to_str() {
            Some("--audio") if audio.is_none() => audio = Some(Path::new(path)),
            Some("--heli-fuzzy") if fuzzy.is_none() => fuzzy = Some(Path::new(path)),
            _ => bail!(HELP),
        }
    }
    let root = PathBuf::from(&args[0]).canonicalize()?;
    ensure!(
        root.join("index/ambient-map.tsv").is_file() && root.join("speechmap/events.tsv").is_file()
    );
    let path = PathBuf::from(&args[1]);
    fs::create_dir_all(&path)?;
    let dir = path.canonicalize()?;
    ensure!(
        !dir.starts_with(&root),
        "Keep generated reports outside the source directory"
    );
    ensure!(
        fs2::available_space(&dir)? > 512 * 1024 * 1024,
        "Need 512 MiB of free space"
    );
    let names = [
        "police.tsv",
        "police-parts.tsv",
        "police-extra-parts.tsv",
        "police.json",
    ];
    for name in names {
        let path = dir.join(name);
        if path.try_exists()? {
            ensure!(
                replace && path.is_file() && !path.is_symlink(),
                "{} exists; use --replace for a previous report",
                path.display()
            );
        }
    }
    let stage = tempfile::Builder::new()
        .prefix("police-count-")
        .tempdir_in(&dir)?;
    let cues = sources::lines(&root)?;
    let ratios = ratios::measure(&root, fuzzy, &cues)?;
    let recordings = recordings::measure(&root, stage.path(), audio, cues)?;
    eprintln!("Verified {} police audio IDs", recordings["rows"]);
    let (speech, parts, additional) = grammar::measure(&root.join("speechmap"))?;
    fs::write(stage.path().join(names[1]), parts)?;
    fs::write(stage.path().join(names[2]), additional)?;
    let data =
        json!({"version":1,"english_grammar":speech,"recordings":recordings,"pricing":ratios});
    fs::write(
        stage.path().join(names[3]),
        serde_json::to_vec_pretty(&data)?,
    )?;
    for name in names {
        let src = stage.path().join(name);
        let dst = dir.join(name);
        if replace {
            fs::rename(src, dst)?;
        } else {
            fs::hard_link(src, dst)?;
        }
    }
    Ok(())
}

fn tsv(path: &Path, header: &str) -> Result<BufReader<File>> {
    let mut reader = BufReader::with_capacity(
        256 * 1024,
        File::open(path).with_context(|| path.display().to_string())?,
    );
    let mut actual = String::new();
    reader.read_line(&mut actual)?;
    ensure!(
        actual.trim_start_matches('\u{feff}').trim_end() == header,
        "Unexpected columns in {}",
        path.display()
    );
    Ok(reader)
}

fn fields<const N: usize>(line: &str) -> Result<[&str; N]> {
    let mut parts = line.trim_end_matches(['\r', '\n']).split('\t');
    let mut out = [""; N];
    for slot in &mut out {
        *slot = parts.next().context("Too few TSV columns")?;
    }
    ensure!(parts.next().is_none(), "Too many TSV columns");
    Ok(out)
}

fn joaat(seed: u32, text: &str) -> u32 {
    let mut h = seed;
    for c in text.bytes() {
        h = h.wrapping_add(c.to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}
fn hex(s: &str) -> Result<u32> {
    Ok(u32::from_str_radix(
        s.trim_start_matches("hash_").trim_start_matches("0x"),
        16,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_id_depends_on_container_and_length() {
        let sel = format!("{CENTRAL}/0x9e5306af84237544");
        let id = |sel: &str, samples: &str| {
            recordings::identity(
                "AMBIENT_d22595cd38f2e2edAU_9e5306af84237544_000194E5",
                "000194E5",
                "AMBIENT_d22595cd38f2e2ed_9e5306af84237544_000194E5",
                sel,
                samples,
            )
        };
        assert_eq!(id(&sel, "58880"), "98fc95365a9f7ad4a23f2ca4");
        assert_ne!(id(&sel, "58880"), id(&sel, "58879"));
        assert_ne!(id(&sel, "58880"), id(&sel.replace(CENTRAL, HELI), "58880"));
    }

    #[test]
    fn ped_hash_is_seeded_by_context() {
        assert_eq!(joaat(0, "road vehicle CLASS"), 0xf47f0815);
        assert_eq!(sources::variant_hash(0x0005255a, 1), 0x116511e7);
        assert_ne!(sources::variant_hash(0x0005255a, 2), 0x116511e7);
    }
}
