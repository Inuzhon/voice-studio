use super::*;

fn digest(p: &Path) -> Result<String> {
    Ok(blake3::Hasher::new()
        .update_reader(File::open(p)?)?
        .finalize()
        .to_string())
}
pub(super) fn tsv(
    path: &Path,
    header: &str,
    mut visit: impl FnMut(&[&str]) -> Result<()>,
) -> Result<()> {
    let mut f = BufReader::new(File::open(path).with_context(|| path.display().to_string())?);
    let mut line = String::new();
    f.read_line(&mut line)?;
    let names = line.trim_start_matches('\u{feff}').trim_end();
    ensure!(
        names == header
            || names
                .strip_prefix(header)
                .is_some_and(|s| s.starts_with('\t')),
        "Неизвестный формат {}",
        path.display()
    );
    let width = names.split('\t').count();
    let mut row = 1;
    loop {
        line.clear();
        if f.read_line(&mut line)? == 0 {
            break;
        }
        row += 1;
        let fields = line
            .trim_end_matches(['\r', '\n'])
            .split('\t')
            .collect::<Vec<_>>();
        ensure!(fields.len() == width, "{} · строка {row}", path.display());
        visit(&fields).with_context(|| format!("{} · строка {row}", path.display()))?;
    }
    Ok(())
}

fn read_prints(inv: &mut Inventory, p: &Path) -> Result<()> {
    tsv(
        p,
        "id\tactor\tconfidence\tembedding\tactive_ms\thash\tsource",
        |f| {
            let vector = f[3]
                .split(',')
                .map(str::parse)
                .collect::<std::result::Result<Vec<f32>, _>>()?;
            let norm = vector.iter().map(|x| x * x).sum::<f32>();
            let confidence = f[2].parse::<f32>()?;
            ensure!(
                vector.len() == 256
                    && (norm - 1.).abs() < 0.005
                    && confidence.is_finite()
                    && confidence.abs() <= 1.001,
                "Проверьте слепок"
            );
            let p = Print {
                actor: f[1].to_owned(),
                confidence,
                vector,
                active: f[4].parse()?,
            };
            ensure!(inv.prints.insert(id(f[0])?, p).is_none(), "Слепок повторён");
            Ok(())
        },
    )
}

fn load_audio(
    inv: &mut Inventory,
    dir: &Path,
    set: &str,
    mut source: HashMap<Id, (usize, u32)>,
) -> Result<()> {
    let path = root_file(dir, &format!("audio-{set}.tsv"))?;
    let manifest = json_file(&root_file(dir, &format!("audio-{set}.progress.json"))?)?;
    let hash = digest(&path)?;
    ensure!(
        manifest["done"] == true
            && manifest["rows"] == source.len()
            && manifest["hash"] == hash
            && manifest["bytes"] == path.metadata()?.len(),
        "Неполный или устаревший файл {set}"
    );
    inv.hashes.insert(set.into(), hash);
    tsv(
        &path,
        "id\thash\ttrim\tsamples\tskip\tpackets\thead\ttail\tsignal",
        |f| {
            let id = id(f[0])?;
            let (group, samples) = source
                .remove(&id)
                .context("ID отсутствует в источнике или повторён")?;
            ensure!(
                f[3].parse::<u32>()? == samples
                    && samples > 0
                    && matches!(f[8], "0" | "1")
                    && (f[8] == "0") == f[2].is_empty()
            );
            let trim = if f[2].is_empty() {
                None
            } else {
                Some(*blake3::Hash::from_hex(f[2])?.as_bytes())
            };
            inv.audio.push(Recording {
                id,
                group,
                samples,
                signal: f[8] == "1",
                full: *blake3::Hash::from_hex(f[1])?.as_bytes(),
                trim,
            });
            Ok(())
        },
    )?;
    ensure!(source.is_empty());
    Ok(())
}

fn main_catalog(inv: &mut Inventory, dir: &Path, index: &Path) -> Result<()> {
    let catalog = Catalog::load(index)?;
    let mut source = HashMap::with_capacity(catalog.unique);
    for line in catalog.rows.into_iter().filter(|l| l.status == "single") {
        let id = id(&line.id)?;
        ensure!(source.insert(id, (0, line.samples)).is_none());
        if line.archive == "audio.rpf" {
            inv.overlaps
                .insert((line.selector, line.stream, line.samples), id);
        }
        let role = line.hint;
        inv.text.insert(
            id,
            Cue {
                ru: line.ru,
                en: line.en,
                role,
                label: line.label,
                chapter: line.story.map_or(0, |s| s.chapter),
            },
        );
    }
    load_audio(inv, dir, "main", source)
}
fn ambient(inv: &mut Inventory, dir: &Path, root: &Path) -> Result<()> {
    let mut patrol = HashMap::new();
    for row in include_str!("../../../../apps/studio/src/chase/patrol.tsv")
        .lines()
        .skip(1)
    {
        let t = row.split('\t').collect::<Vec<_>>();
        ensure!(t.len() == 4);
        patrol.insert((t[0], t[3]), t[1]);
    }
    let mut source = HashMap::with_capacity(1_600_000);
    let mut seen = HashSet::new();
    let streams: HashSet<_> = inv
        .overlaps
        .keys()
        .map(|(_, stream, _)| stream.clone())
        .collect();
    tsv(
        &root.join("chase/index/ambient-map.tsv"),
        "id\tarchive\tselector\tstream\tsamples48k\toffset\tsize\tstreams\tname32",
        |f| {
            let (bank, _) = f[2].split_once('/').context("Банк")?;
            let group = match bank {
                CENTER => 1,
                HELI => 2,
                PEOPLE if patrol.contains_key(&(f[2], f[8])) => 3,
                PEOPLE => 4,
                PLAYER => 5,
                _ => OTHER,
            };
            let id = id(f[0])?;
            ensure!(
                !inv.text.contains_key(&id) && source.insert(id, (group, f[4].parse()?)).is_none(),
                "ID пересекается"
            );
            if streams.contains(f[3])
                && let Some(&other) = inv.overlaps.get(&(f[2].into(), f[3].into(), f[4].parse()?))
            {
                ensure!(inv.aliases.insert(other, id).is_none());
            }
            if group == 3 {
                seen.insert(f[2].to_owned());
                inv.text.insert(
                    id,
                    Cue {
                        role: patrol[&(f[2], f[8])].to_owned(),
                        ..Default::default()
                    },
                );
            }
            Ok(())
        },
    )?;
    eprintln!("Голосовых банков патруля {}", seen.len());
    let file = dir.join("police.tsv");
    if file.exists() {
        let mut matched = 0;
        let mut verified = HashSet::new();
        tsv(&file, "id\tgroup\tactor\ten\tru\tconfidence", |f| {
            let k = id(f[0])?;
            let &(g, _) = source.get(&k).context("Полиция вне индекса")?;
            ensure!((1..=3).contains(&g));
            if f[5] == "exact" && !f[4].is_empty() {
                ensure!(verified.insert(k), "Дважды привязан перевод");
                let cue = inv.text.entry(k).or_default();
                ensure!(
                    cue.role.is_empty() || cue.role == f[2],
                    "Расхождение банка голоса {k:024x}"
                );
                cue.ru = f[4].into();
                cue.en = f[3].into();
                cue.role = f[2].into();
                matched += 1;
            }
            Ok(())
        })?;
        eprintln!("Сверенных полицейских текстов {matched}");
        inv.hashes.insert("police".into(), digest(&file)?);
    }
    let local = root.join("chase/localized.tsv");
    if local.exists() {
        let catalog = Catalog::load(&local)?;
        for r in catalog.rows.into_iter().filter(|l| l.status == "single") {
            let key = id(&r.id)?;
            ensure!(source.get(&key).is_some_and(|(_, n)| *n == r.samples));
            let cue = inv.text.entry(key).or_default();
            ensure!(
                cue.ru.is_empty() || cue.ru == r.ru,
                "Перевод в police.tsv устарел"
            );
            cue.ru = r.ru;
            cue.en = r.en;
            cue.label = r.label;
            if cue.role.is_empty() {
                cue.role = r.hint;
            }
        }
    }
    load_audio(inv, dir, "ambient", source)?;
    let cross: HashMap<_, _> = inv
        .audio
        .iter()
        .filter(|r| inv.aliases.contains_key(&r.id))
        .map(|r| (inv.aliases[&r.id], r.full))
        .collect();
    for r in &inv.audio {
        if let Some(h) = cross.get(&r.id) {
            ensure!(*h == r.full, "Один и тот же адрес, разные байты");
        }
    }
    inv.audio.retain(|r| !inv.aliases.contains_key(&r.id));
    for (old, new) in &inv.aliases {
        if let Some(times) = inv.heard.remove(old) {
            *inv.heard.entry(*new).or_default() += times;
        }
    }
    Ok(())
}
pub(super) fn load(
    inv: &mut Inventory,
    dir: &Path,
    root: &Path,
    index: &Path,
    published: &Path,
) -> Result<()> {
    let publication = json_file(published)?;
    for item in publication["entries"]
        .as_array()
        .context("Таблица озвучки")?
    {
        if item["take"].is_string() {
            inv.installed.insert(id(field(item, "id"))?);
        }
    }
    inv.hashes.insert("publication".into(), digest(published)?);
    drop(publication);
    for (k, v) in load_project(root)? {
        if v.hidden {
            inv.hidden.insert(id(&k)?);
        }
    }
    let log = root.join("live/missing.jsonl");
    if log.exists() {
        inv.heard = events(BufReader::new(File::open(log)?))?;
    }
    inv.audio.reserve(1_710_000);
    main_catalog(inv, dir, index)?;
    ambient(inv, dir, root)?;
    if dir.join("speakers.tsv").is_file() {
        let p = root_file(dir, "speakers.tsv")?;
        read_prints(inv, &p)?;
        inv.hashes.insert("speakers".into(), digest(&p)?);
    }
    ensure!(
        digest(published)? == inv.hashes["publication"],
        "Изменилась публикация"
    );
    eprintln!(
        "Потоков {}, слепков {}, текстовых карточек {}",
        inv.audio.len(),
        inv.prints.len(),
        inv.text.len()
    );
    Ok(())
}

fn events(mut log: impl BufRead) -> Result<HashMap<Id, u64>> {
    let mut heard = HashMap::new();
    let mut line = String::new();
    while log.read_line(&mut line)? > 0 {
        if !line.trim().is_empty() {
            let event: Value = match serde_json::from_str(&line) {
                Ok(v) => v,
                // A running game may be halfway through its last write.
                Err(e) if e.is_eof() && !line.ends_with('\n') => break,
                Err(e) => return Err(e.into()),
            };
            *heard.entry(id(field(&event, "id"))?).or_default() += 1;
        }
        line.clear();
    }
    Ok(heard)
}

#[test]
fn log_counts_repeats_and_only_allows_an_incomplete_tail() {
    let row = "{\"id\":\"123456789012345678901234\"}\n";
    let log = format!("{row}{row}{{");
    assert_eq!(
        events(log.as_bytes()).unwrap()[&0x123456789012345678901234],
        2
    );
    assert!(events(b"{\n".as_slice()).is_err());
}
