//! Match actual journal events to verified police streams, outside the audio
//! thread. Keep only the heard IDs in memory while scanning the full inventory.
use super::*;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

const CENTRAL: &str = "0xd22595cd38f2e2ed";
const HELI: &str = "0x8d69c701181f6777";
const PED: &str = "0xdba16ef85233fb29";
const LIMIT: usize = 10_000;

#[derive(Default, Copy, Clone)]
struct Hits {
    count: usize,
    last: u64,
}

fn journal(dir: &Path) -> Result<HashMap<String, Hits>> {
    let mut events = HashSet::new();
    let mut hits = HashMap::<String, Hits>::new();
    for filename in ["missing.1.jsonl", "missing.jsonl"] {
        let path = dir.join(filename);
        if !path.try_exists()? {
            continue;
        }
        let f = File::open(path)?;
        let size = f.metadata()?.len();
        ensure!(size <= 2 << 20, "Журнал превышает лимит движка");
        // Read a bounded snapshot. An incomplete append can be picked up next time.
        for bytes in BufReader::new(f.take(size)).split(b'\n') {
            let Ok(event) = serde_json::from_slice::<voice_live::Miss>(&bytes?) else {
                continue;
            };
            if !voice_live::hex(&event.id, 24) || event.at_ms > 8_640_000_000_000_000 {
                continue;
            }
            if events.insert((
                event.pid,
                event.session_ms.unwrap_or_default(),
                event.seq,
                event.at_ms,
            )) {
                let h = hits.entry(event.id).or_default();
                h.count += 1;
                h.last = h.last.max(event.at_ms);
            }
        }
    }
    Ok(hits)
}

fn localized(path: &Path) -> Result<HashSet<String>> {
    let mut done = HashSet::new();
    if path.try_exists()? {
        let mut lines = BufReader::new(File::open(path)?).lines();
        let header = lines.next().context("Пустой localized.tsv")??;
        ensure!(
            header.split('\t').nth(3) == Some("label"),
            "Проверь localized.tsv"
        );
        for line in lines {
            let line = line?;
            if !line.is_empty() {
                done.insert(
                    line.split('\t')
                        .nth(3)
                        .context("Нет метки в localized.tsv")?
                        .to_owned(),
                );
            }
        }
    }
    Ok(done)
}

struct Heard {
    id: String,
    line: String,
    voice: String,
    group: String,
    hits: Hits,
}

fn select(root: &Path, hits: &HashMap<String, Hits>) -> Result<Vec<Heard>> {
    if hits.is_empty() {
        return Ok(vec![]);
    }
    let done = localized(&root.join("localized.tsv"))?;
    let mut names = HashMap::new();
    for line in include_str!("patrol.tsv").lines().skip(1) {
        let mut columns = line.split('\t');
        let selector = columns.next().context("Нет контейнера")?;
        let voice = columns.next().context("Нет голоса")?;
        let group = columns.next().context("Нет группы")?;
        let hash = columns.next().context("Нет хеша имени")?;
        ensure!(
            !voice.is_empty()
                && matches!(
                    group,
                    "cop_ambient" | "cop_dispatch" | "dirty_cop" | "dispatch"
                )
        );
        ensure!(
            names.insert(selector, (hash, voice, group)).is_none(),
            "Повтор ID в списке полицейских"
        );
    }
    let mut map = BufReader::new(File::open(root.join("index/ambient-map.tsv"))?);
    let mut line = String::new();
    map.read_line(&mut line)?;
    ensure!(line.trim_end() == MAP, "Проверь заголовок ambient-map.tsv");
    let mut out = vec![];
    let mut seen = HashSet::new();
    loop {
        line.clear();
        if map.read_line(&mut line)? == 0 {
            break;
        }
        let raw = line.trim_end_matches(['\r', '\n']);
        let Some((id, _)) = raw.split_once('\t') else {
            continue;
        };
        let Some(&hits) = hits.get(id) else { continue };
        let r = Entry::parse(raw)?;
        if done.contains(&r.label()) {
            continue;
        }
        let (voice, group) = match r.bank {
            CENTRAL => ("dispatch_central".to_owned(), "central".to_owned()),
            HELI => ("dispatch_heli".to_owned(), "heli".to_owned()),
            PED => {
                let Some(&(hash, voice, group)) =
                    names.get(format!("{}/{}", r.bank, r.container).as_str())
                else {
                    continue;
                };
                ensure!(
                    raw.split('\t').nth(8) == Some(hash),
                    "Устарела карта полицейских для {id}"
                );
                (voice.to_owned(), group.to_owned())
            }
            _ => continue,
        };
        ensure!(seen.insert(id.to_owned()), "Повтор ID в ambient-map.tsv");
        out.push(Heard {
            id: id.to_owned(),
            line: raw.to_owned(),
            voice,
            group,
            hits,
        });
    }
    out.sort_unstable_by(|a, b| {
        let rank = |r: &Heard| Reverse((r.hits.count, r.hits.last));
        rank(a).cmp(&rank(b)).then_with(|| a.id.cmp(&b.id))
    });
    Ok(out)
}

fn save(dir: &Path, rows: &[Heard]) -> Result<()> {
    let mut heard = String::from("id\tselector\tstream\tvoice\tgroup\thits\tlast_ms\n");
    let mut subset = format!("{MAP}\n");
    for (i, h) in rows.iter().enumerate() {
        let r = Entry::parse(&h.line)?;
        writeln!(
            heard,
            "{}\t{}/{}\t{:08X}\t{}\t{}\t{}\t{}",
            r.id, r.bank, r.container, r.stream, h.voice, h.group, h.hits.count, h.hits.last
        )?;
        if i < LIMIT {
            writeln!(subset, "{}", h.line)?;
        }
    }
    let path = dir.join("subset.tsv");
    if path.try_exists()? {
        ensure!(
            fs::read_to_string(path)? == subset,
            "Подборка уже существует, выбери другое имя"
        );
    } else if !rows.is_empty() {
        voice_live::atomic(&path, subset.as_bytes(), false)?;
    }
    voice_live::atomic(&dir.join("heard.tsv"), heard.as_bytes(), true)?;
    println!(
        "В журнале {} разных полицейских реплик без перевода, в подборке {}",
        rows.len(),
        rows.len().min(LIMIT)
    );
    Ok(())
}

pub(super) fn collect(cfg: &Config, dir: &Path) -> Result<()> {
    let hits = journal(&cfg.root.join("live"))?;
    let rows = select(&cfg.root.join("chase"), &hits)?;
    save(dir, &rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    const UNIT: &str = "d6be8de667d79b1383991003\taudio.rpf\t0xdba16ef85233fb29/0x9c424199704104b2\t00006D02\t99200\t12995420160\t66835880\t2281\t0x787f4292";
    const AIR: &str = "4982f1bff26021f348d75217\taudio.rpf\t0x8d69c701181f6777/0x9e5306af84237544\t00117371\t70400\t4315357184\t394002\t134\t0xbade03cb";
    const CENTER: &str = "98fc95365a9f7ad4a23f2ca4\taudio.rpf\t0xd22595cd38f2e2ed/0x9e5306af84237544\t000194E5\t58880\t254730240\t7686498\t1885\t0xbade03cb";

    #[test]
    fn prioritizes_logged_police_without_repeating_rotated_events_or_localized_lines() -> Result<()>
    {
        let t = tempfile::tempdir()?;
        let root = t.path();
        let event = |line: &str, seq: u32| {
            serde_json::json!({"pid":1,"id":&line[..24],"at_ms":seq,"seq":seq}).to_string()
        };
        fs::write(
            root.join("missing.1.jsonl"),
            format!("{}\n{}\n", event(AIR, 1), event(UNIT, 2)),
        )?;
        fs::write(
            root.join("missing.jsonl"),
            format!(
                "{}\n{}\n{}\n{{",
                event(UNIT, 2),
                event(UNIT, 3),
                event(CENTER, 4)
            ),
        )?;
        fs::create_dir(root.join("index"))?;
        fs::write(
            root.join("index/ambient-map.tsv"),
            format!("{MAP}\n{AIR}\n{UNIT}\n{CENTER}\n"),
        )?;
        fs::write(
            root.join("localized.tsv"),
            format!(
                "status\twave\tstream\tlabel\nsingle\twave\t000194E5\t{}\n",
                Entry::parse(CENTER)?.label()
            ),
        )?;
        let hits = journal(root)?;
        let rows = select(root, &hits)?;
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (
                rows[0].voice.as_str(),
                rows[0].hits.count,
                rows[0].hits.last
            ),
            ("0060_l_f_m_cop_white_urban_dispatch_02", 2, 3)
        );
        save(root, &rows)?;
        save(root, &rows)?;
        fs::write(
            root.join("index/ambient-map.tsv"),
            format!("{MAP}\n{AIR}\n{CENTER}\n"),
        )?;
        let reduced = select(root, &hits)?;
        assert_eq!(reduced.len(), 1);
        assert!(save(root, &reduced).is_err());
        assert_eq!(
            fs::read_to_string(root.join("subset.tsv"))?,
            format!("{MAP}\n{UNIT}\n{AIR}\n")
        );
        Ok(())
    }
}
