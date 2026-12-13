use super::*;
use crate::{
    catalog::{Catalog, Line},
    studio::Studio,
};
use std::{path::PathBuf, sync::Arc, time::Duration};
use voice_live::{discovery_batch, discovery_state};

// One 96-bit line ID plus a 32-bit byte offset. Build lazily, once per map
// revision, on a dedicated thread. Never keep the full TSV or WAVs in memory.
struct Lookup {
    keys: Vec<u128>,
    file: BufReader<File>,
}
impl Lookup {
    fn open(path: &Path) -> Result<Self> {
        let mut file = BufReader::with_capacity(256 * 1024, File::open(path)?);
        let len = file.get_ref().metadata()?.len();
        ensure!(len <= u32::MAX as u64, "Слишком большая карта потоков");
        let mut line = String::new();
        let mut offset = file.read_line(&mut line)?;
        ensure!(line.trim_end() == MAP, "Неверная карта audio.rpf");
        let mut keys = Vec::with_capacity((len as usize / 115).min(2_000_000));
        loop {
            line.clear();
            let n = file.read_line(&mut line)?;
            if n == 0 {
                break;
            }
            let id = line.get(..24).context("Повреждён идентификатор")?;
            ensure!(voice_live::hex(id, 24) && line.as_bytes().get(24) == Some(&b'\t'));
            keys.push((u128::from_str_radix(id, 16)? << 32) | offset as u128);
            offset += n;
        }
        keys.sort_unstable();
        Ok(Self {
            keys,
            file: BufReader::new(file.into_inner()),
        })
    }
    fn find(&mut self, id: &str) -> Result<Option<Line>> {
        let key = u128::from_str_radix(id, 16)?;
        let i = self.keys.partition_point(|k| k >> 32 < key);
        let Some(&v) = self.keys.get(i).filter(|v| **v >> 32 == key) else {
            return Ok(None);
        };
        ensure!(
            self.keys.get(i + 1).is_none_or(|v| *v >> 32 != key),
            "Дублируется запись {id}"
        );
        self.file.seek(SeekFrom::Start(v as u32 as u64))?;
        let mut raw = String::new();
        self.file.read_line(&mut raw)?;
        let row = to_line(raw.trim_end())?;
        ensure!(row.id == id, "Карта audio.rpf изменилась во время чтения");
        Ok(Some(row))
    }
}
fn to_line(raw: &str) -> Result<Line> {
    let e = Entry::parse(raw)?;
    let selector = format!("{}/{}", e.bank, e.container);
    let name = raw.rsplit('\t').next().unwrap_or_default();
    let patrol = include_str!("patrol.tsv").lines().skip(1).find_map(|s| {
        let mut fields = s.split('\t');
        let key = fields.next()?;
        let voice = fields.next()?;
        let group = fields.next()?;
        (key == selector && fields.next()? == name).then_some((voice, group))
    });
    let (kind, voice) = match e.bank {
        "0xd22595cd38f2e2ed" => ("chase/radio", "Диспетчер"),
        "0x8d69c701181f6777" => ("chase/radio", "Вертолёт"),
        _ => match patrol {
            Some((v, "dispatch")) => ("chase/radio", v),
            Some((v, _)) => ("chase/patrol", v),
            None => ("ambient/ped", "Прохожий"),
        },
    };
    let bank = format!("audio/sfx/{kind}/{}", e.bank);
    let search = format!("{} {} {} {} {}", e.label(), selector, voice, bank, e.id)
        .to_lowercase()
        .replace('ё', "е");
    Ok(Line {
        original_text: Default::default(),
        ambient: Some(raw.to_owned()),
        story: None,
        id: e.id.into(),
        wave: e.wave(),
        label: e.label(),
        hint: voice.into(),
        ru: String::new(),
        en: String::new(),
        archive: "audio.rpf".into(),
        bank,
        container: format!("{}.awc", e.container),
        selector,
        stream: format!("{:08X}", e.stream),
        samples: e.samples,
        status: "single".into(),
        search,
    })
}
fn cache(cfg: &Config) -> PathBuf {
    cfg.root.join("chase/discovered.tsv")
}

// Only exact bank/container matches get the registered name. A similar
// embedding from a different bank is not a casting decision.
#[derive(Default)]
struct StreetVoices(std::collections::BTreeMap<String, String>);

impl StreetVoices {
    fn load(root: &Path) -> Self {
        let mut voices = Self::default();
        let Ok(dirs) = fs::read_dir(root.join("chase/jobs")) else {
            return voices;
        };
        for dir in dirs.flatten() {
            let name = dir.file_name();
            let Some(number) = name.to_str().and_then(|s| s.strip_prefix("street-")) else {
                continue;
            };
            if number.len() != 4 || !number.bytes().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let Some(receipt) = voice_live::bounded(&dir.path().join("voice.json"), 16384)
                .ok()
                .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            else {
                continue;
            };
            let Some(key) = receipt["source"].as_str() else {
                continue;
            };
            if receipt["verification"] == false
                && receipt["profile"] == format!("street:{number}")
                && receipt["id"].as_str().is_some_and(|s| !s.is_empty())
                && key.starts_with("0xdba16ef85233fb29/")
            {
                voices
                    .0
                    .entry(key.into())
                    .and_modify(|s| s.clear())
                    .or_insert_with(|| format!("VODKA Street {number}"));
            }
        }
        voices
    }

    fn tag(&self, row: &mut Line) {
        if row.hint == "Прохожий"
            && let Some(title) = self.0.get(&row.selector).filter(|s| !s.is_empty())
        {
            row.hint = format!("Прохожий · {title}");
            row.search.push_str(&format!(" {}", title.to_lowercase()));
        }
    }
}
pub(crate) fn restore(cfg: &Config, catalog: &Catalog) -> Result<()> {
    let path = cache(cfg);
    if !path.try_exists()? {
        return Ok(());
    }
    let voices = StreetVoices::load(&cfg.root);
    for line in BufReader::new(File::open(path)?).lines() {
        let line = line?;
        if !line.is_empty()
            && let Ok(mut row) = to_line(&line)
        {
            voices.tag(&mut row);
            catalog.remember(row)?;
        }
    }
    let transcripts = cfg.root.join("chase/transcripts.jsonl");
    if transcripts.try_exists()? {
        for line in BufReader::new(File::open(transcripts)?).lines() {
            if let Ok((id, text)) = serde_json::from_str::<(String, String)>(&line?)
                && let Ok(row) = catalog.get(&id)
                && row.ambient.is_some()
            {
                let _ = row.original_text.set(text);
            }
        }
    }
    Ok(())
}
pub(crate) fn recognize(st: &Studio, id: &str) -> Result<(String, PathBuf)> {
    let row = st.catalog.get(id)?;
    ensure!(row.ambient.is_some());
    let dir = st.folder(id)?;
    if row.original_text.get().is_none() {
        let mut path = st.original(id)?;
        let temp = tempfile::tempdir_in(&dir)?;
        if dispatch(&row.selector) {
            let file = temp.path().join("radio.wav");
            audio::convert(&path, &file, "asetrate=32000,aresample=48000")?;
            path = file;
        }
        let result = asr::transcribe(&st.config.root.join("gigaam"), &path, "")?;
        let text = result.text.trim();
        ensure!(!text.is_empty(), "GigaAM не обнаружил речь");
        let mut out = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(st.config.root.join("chase/transcripts.jsonl"))?;
        writeln!(out, "\n{}", serde_json::to_string(&(id, text))?)?;
        let _ = row.original_text.set(text.into());
        discovery_state(st, "", true);
    }
    Ok(("Оригинал распознан".into(), dir))
}
#[derive(Default)]
struct Scanner {
    stamp: Option<(u64, std::time::SystemTime)>,
    lookup: Option<Lookup>,
    cursor: (u64, usize),
}
impl Scanner {
    fn tick(&mut self, st: &Studio) -> Result<()> {
        let map = st.config.root.join("chase/index/ambient-map.tsv");
        let stamp = match map.metadata() {
            Ok(m) => Some((m.len(), m.modified()?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if self.stamp != stamp {
            self.lookup = None;
            self.cursor = (0, 0);
            self.stamp = stamp;
        }
        let mut next = self.cursor;
        let ids = discovery_batch(st, &mut next)?;
        if stamp.is_none() {
            self.cursor = next;
            discovery_state(
                st,
                "Нет карты audio.rpf. Фоновые записи без карточек останутся в журнале.",
                false,
            );
            return Ok(());
        }
        let mut rows = vec![];
        if !ids.is_empty() {
            if self.lookup.is_none() {
                discovery_state(st, "Сопоставляем пропуски с банками audio.rpf…", false);
                self.lookup = Some(Lookup::open(&map)?);
            }
            let lookup = self.lookup.as_mut().unwrap();
            for id in ids {
                if let Some(row) = lookup.find(&id)? {
                    rows.push(row)
                }
            }
        }
        let changed = !rows.is_empty();
        if changed {
            let path = cache(&st.config);
            let mut out = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?;
            // A previous interruption may have left an incomplete final line.
            writeln!(out)?;
            for row in &rows {
                writeln!(out, "{}", row.ambient.as_deref().unwrap())?;
            }
            out.flush()?;
            let voices = StreetVoices::load(&st.config.root);
            for mut row in rows {
                voices.tag(&mut row);
                st.catalog.remember(row)?;
            }
        }
        self.cursor = next;
        discovery_state(st, "", changed);
        Ok(())
    }
}
pub(crate) fn start(st: &Arc<Studio>) -> Result<()> {
    let weak = Arc::downgrade(st);
    std::thread::Builder::new()
        .name("voice-discovery".into())
        .spawn(move || {
            let mut scanner = Scanner::default();
            while let Some(st) = weak.upgrade() {
                let delay = if let Err(err) = scanner.tick(&st) {
                    eprintln!("Журнал пропусков: {err:#}");
                    discovery_state(
                        st.as_ref(),
                        "Не удалось обновить очередь. Повторим автоматически.",
                        false,
                    );
                    15
                } else {
                    3
                };
                drop(st);
                std::thread::sleep(Duration::from_secs(delay));
            }
        })?;
    Ok(())
}
pub(crate) fn extract(st: &Studio, line: &Line, tmp: &Path, path: &Path) -> Result<bool> {
    let Some(raw) = line.ambient.as_deref() else {
        return Ok(false);
    };
    let row = Entry::parse(raw)?;
    ensure!(row.id == line.id);
    let mut reader = Reader::new(&st.config)?;
    let pcm = reader.pcm(&row)?;
    let frames = awc::parse(&reader.data, row.stream, row.samples)?;
    let route = awc::Record::from_packets(row.id, row.samples, &frames);
    let bytes = serde_json::to_vec(&route)?;
    let checked: voice_live::Route = serde_json::from_slice(&bytes)?;
    checked.check()?;
    let index = voice_live::index_path(st, row.id)?;
    if !index.try_exists()? {
        voice_live::atomic(&index, &bytes, false)?;
    }
    voice_live::index(st, row.id)?;
    let wav = tmp.join("original.wav");
    audio::write(&wav, &pcm)?;
    fs::rename(wav, path)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    const UNIT: &str = "d6be8de667d79b1383991003\taudio.rpf\t0xdba16ef85233fb29/0x9c424199704104b2\t00006D02\t99200\t12995420160\t66835880\t2281\t0x787f4292";
    const AIR: &str = "4982f1bff26021f348d75217\taudio.rpf\t0x8d69c701181f6777/0x9e5306af84237544\t00117371\t70400\t4315357184\t394002\t134\t0xbade03cb";
    #[test]
    fn only_a_registered_civilian_bank_is_named() -> Result<()> {
        let root = tempfile::tempdir()?;
        let folder = root.path().join("chase/jobs/street-0088");
        fs::create_dir_all(&folder)?;
        let mut row = to_line(UNIT)?;
        let mut receipt = serde_json::json!({"source":row.selector,"verification":true,"id":"example","profile":"street:0088"});
        fs::write(folder.join("voice.json"), receipt.to_string())?;
        assert!(StreetVoices::load(root.path()).0.is_empty());
        receipt["verification"] = false.into();
        fs::write(folder.join("voice.json"), receipt.to_string())?;
        let voices = StreetVoices::load(root.path());
        let patrol = row.hint.clone();
        voices.tag(&mut row);
        assert_eq!(row.hint, patrol);
        row.hint = "Прохожий".into();
        voices.tag(&mut row);
        assert!(row.search.contains("vodka street 0088"));
        Ok(())
    }
    #[test]
    fn resolves_offsets_and_recovers_queue_without_decoding() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().to_owned();
        let dir = root.join("live");
        fs::create_dir_all(&dir)?;
        fs::create_dir_all(root.join("chase/index"))?;
        let index = root.join("voices.tsv");
        fs::write(
            &index,
            concat!(
                "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k\n",
                "single\tw\ts\tLABEL\tA\tТест\tTest\ta\tb\tc\t1\t1\tOpus-mono\t48000\n"
            ),
        )?;
        let map = root.join("chase/index/ambient-map.tsv");
        fs::write(&map, format!("{MAP}\r\n{UNIT}\r\n{AIR}\r\n"))?;
        let start = || {
            Studio::for_cli(Config {
                root: root.clone(),
                index: index.clone(),
                tools: voice_core::archive::Tools {
                    game: root.clone(),
                    cli: root.clone(),
                    inspector: root.clone(),
                },
            })
        };
        let st = start()?;
        let mut scanner = Scanner::default();
        let journal = dir.join("missing.jsonl");
        let event = |s: &str| {
            format!(
                "{}\n",
                serde_json::json!({"pid":23,"seq":if s==UNIT{1}else{2},"id":&s[..24],"at_ms":654})
            )
        };
        fs::write(&journal, event(UNIT))?;
        scanner.tick(&st)?;
        scanner.tick(&st)?;
        assert_eq!(st.catalog.total_rows(), 2);
        assert!(st.catalog.get(&UNIT[..24])?.bank.contains("chase/patrol"));
        fs::rename(&journal, dir.join("missing.1.jsonl"))?;
        fs::write(&journal, event(AIR) + &event(AIR))?;
        scanner.tick(&st)?;
        assert_eq!(st.catalog.total_rows(), 3);
        assert!(!root.join("clips").exists());
        let again = start()?;
        assert_eq!(again.catalog.total_rows(), 3);
        assert_eq!(again.catalog.get(&AIR[..24])?.hint, "Вертолёт");
        assert!(to_line(&UNIT.replace("99200", "12345")).is_err());
        Ok(())
    }
}
