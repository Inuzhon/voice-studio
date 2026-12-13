//! Offline radio audition. Rendering requires an explicit cap and confirmation.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::{fs, io::Write};
use voice_core::paths::Paths;

#[path = "radio_lab/mix.rs"]
mod mix;
#[path = "radio_lab/rank.rs"]
mod rank;
#[path = "radio_lab/record.rs"]
mod record;
#[path = "radio_lab/report.rs"]
mod report;
#[path = "radio_lab/scan.rs"]
mod scan;

const TONES: [&str; 3] = ["serious", "calm", "urgent"];

fn key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}
fn digest(s: &[u8]) -> String {
    blake3::hash(s).to_hex().to_string()
}
fn parse<T: serde::de::DeserializeOwned>(p: &Path) -> Result<T> {
    ensure!(fs::metadata(p)?.len() <= 32 << 20);
    serde_json::from_slice(&fs::read(p)?).with_context(|| p.display().to_string())
}
fn put(path: &Path, v: &[u8]) -> Result<()> {
    let dir = path.parent().context("Нет родителя")?;
    let mut f = tempfile::NamedTempFile::new_in(dir)?;
    f.write_all(v)?;
    f.as_file_mut().sync_all()?;
    f.persist_noclobber(path)?;
    Ok(())
}
fn sub(dir: &Path, name: &str) -> Result<PathBuf> {
    ensure!(key(name));
    let p = dir.join(name);
    if !p.try_exists()? {
        fs::create_dir(&p)?;
    }
    ensure!(
        p.is_dir() && !p.is_symlink() && p.canonicalize()? == p,
        "Каталог вне подборки"
    );
    Ok(p)
}

#[derive(Clone, Debug)]
struct Line {
    id: String,
    group: String,
    plays: u32,
    ms: u32,
    en: String,
    quality: String,
    tone: String,
    ru: String,
    parts: Vec<String>,
}
fn read_lines(run: &Path) -> Result<Vec<Line>> {
    let mut orig = HashMap::new();
    let meta = fs::read_to_string(run.join("radio.tsv"))?;
    let mut rows = meta.trim_start_matches('\u{feff}').lines();
    ensure!(
        rows.next() == Some("id\tgroup\tplays\tms\ten\tmatch\tquality"),
        "Проверьте заголовок radio.tsv"
    );
    for row in rows {
        let t = row.split('\t').collect::<Vec<_>>();
        ensure!(
            t.len() == 7
                && t[0].len() == 24
                && t[0].bytes().all(|b| b.is_ascii_hexdigit())
                && matches!(t[1], "center" | "heli")
        );
        ensure!(orig.insert(t[0], t.clone()).is_none());
    }
    let mut result = Vec::new();
    for group in ["center", "heli"] {
        let file = run.join(format!("{group}.ru.tsv"));
        if !file.is_file() {
            continue;
        }
        for row in fs::read_to_string(file)?
            .trim_start_matches('\u{feff}')
            .lines()
            .filter(|l| !l.trim().is_empty())
        {
            let t = row.split('\t').collect::<Vec<_>>();
            ensure!(
                t.len() == 3 && TONES.contains(&t[1]),
                "Проверьте перевод {row}"
            );
            let info = orig
                .remove(t[0])
                .with_context(|| format!("Повтор или посторонний ID {}", t[0]))?;
            ensure!(info[1] == group);
            let parts = t[2]
                .split('|')
                .map(|s| s.trim().to_owned())
                .collect::<Vec<_>>();
            ensure!(
                (1..=5).contains(&parts.len())
                    && parts
                        .iter()
                        .all(|s| s.chars().any(|c| matches!(c, 'А'..='я' | 'ё' | 'Ё'))
                            && !s.contains(['[', ']', '{', '}'])
                            && !s.chars().any(char::is_control))
                    && t[2].chars().count() <= 220,
                "Проверьте части {row}"
            );
            let ms = info[3].parse()?;
            ensure!(
                (1..=30_000).contains(&ms),
                "Проверьте длительность {}",
                t[0]
            );
            result.push(Line {
                id: t[0].into(),
                group: group.into(),
                plays: info[2].parse()?,
                ms,
                en: info[4].into(),
                quality: info[6].into(),
                tone: t[1].into(),
                ru: parts.join(" "),
                parts,
            });
        }
    }
    ensure!(!result.is_empty() && result.len() <= 2000, "Нет переводов");
    result.sort_by_key(|r| std::cmp::Reverse(r.plays));
    println!(
        "Русских строк {} · без текста {} · с монтажом {}",
        result.len(),
        orig.len(),
        result.iter().filter(|r| r.parts.len() > 1).count()
    );
    Ok(result)
}
fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [name, mode, rest @ ..] = args.as_slice() else {
        bail!(
            "radio_lab voice-radio-<имя> plan | record <кредиты> <запросы> <потоки> --confirmed | ..."
        )
    };
    ensure!(key(name) && name.starts_with("voice-radio-"));
    let bench = Paths::load()?.bench.canonicalize()?;
    let run = bench.join(name);
    ensure!(run.canonicalize()? == run && run.is_dir());
    let studio = bench.join("voice-studio");
    let lines = read_lines(&run)?;
    let voices = record::voices(&studio)?;
    let jobs = record::plan(&lines, &voices)?;
    match (mode.as_str(), rest) {
        ("plan", []) => record::describe(&run, &jobs),
        ("report", [edition, name]) => report::emit(&run, &lines, &voices, edition, name, false),
        ("preview", [edition, name]) => report::emit(&run, &lines, &voices, edition, name, true),
        ("mix", [edition, wait]) => {
            mix::execute(&run, &studio, &lines, &voices, edition, wait.parse()?)
        }
        ("analyze", [wait]) => scan::run_scan(&run, &studio, &jobs, wait.parse()?),
        ("record", [cap, limit, workers, yes]) if yes == "--confirmed" => record::render(
            &run,
            &studio,
            &jobs,
            &voices,
            cap.parse()?,
            limit.parse()?,
            workers.parse()?,
        ),
        _ => bail!("Проверьте аргументы команды"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_parts_are_charged_once_per_tone_and_voice() -> Result<()> {
        let run = tempfile::tempdir()?;
        let p = run.path();
        let id = "11".repeat(12);
        let other = "22".repeat(12);
        fs::write(
            p.join("radio.tsv"),
            format!(
                "id\tgroup\tplays\tms\ten\tmatch\tquality\n{id}\tcenter\t2\t3100\tOne\t\taudio-reviewed\n{other}\tcenter\t1\t3000\tTwo\t\taudio-reviewed\n"
            ),
        )?;
        fs::write(
            p.join("center.ru.tsv"),
            format!(
                "{id}\tserious\tВнимание,|движется на север.\n{other}\turgent\tВнимание,|движется на юг.\n"
            ),
        )?;
        let lines = read_lines(p)?;
        assert_eq!(rank::gaps(&lines[0]), [46]);
        assert_eq!(rank::gaps(&lines[1]), [32]);
        let v = record::Voices::from([
            ("center".into(), "test".into()),
            ("heli".into(), "second".into()),
        ]);
        let plan = record::plan(&lines, &v)?;
        assert_eq!(plan.len(), 2 + 3 * TONES.len());
        let mut pilot = lines[1].clone();
        pilot.group = "heli".into();
        assert_eq!(
            record::plan(&[lines[0].clone(), pilot], &v)?.len(),
            2 + 4 * TONES.len()
        );
        fs::write(
            p.join("heli.ru.tsv"),
            format!("{id}\tcalm\tДругая строка.\n"),
        )?;
        assert!(read_lines(p).is_err());
        Ok(())
    }

    #[test]
    fn pending_payment_blocks_another_run_before_network_access() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let run = temp.path().canonicalize()?;
        let folder = sub(&run, "takes")?;
        fs::write(folder.join("unfinished.pending"), b"")?;
        let voices = record::Voices::new();
        let error = record::render(&run, &run, &[], &voices, 10, 1, 1).unwrap_err();
        assert!(error.to_string().contains("незавершённое списание"));
        Ok(())
    }
}
