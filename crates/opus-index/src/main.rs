//! Build local mono Opus fingerprints without creating a game package.
mod awc;
mod global;
mod verify;
use anyhow::{Context, Result, bail, ensure};
use awc::Record;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
const USAGE: &str = "opus-index.exe --global | --ensure-global\nopus-index.exe --audio-hashes RUN main|ambient|fragments|verify|all|voices\nopus-index.exe --ambient [--bank 0x<16 hex>]...\nopus-index.exe --ambient-trace <subset.tsv>\nopus-index.exe --chase-index | --install-chase-index\nopus-index.exe [--id <24 hex>]... [--group INT_PROLO] [--cast100] [--takes] [--trace] [--verify] [--check-traces]";
struct Config {
    game: PathBuf,
    cli: PathBuf,
    studio: PathBuf,
    out: PathBuf,
    index: PathBuf,
}
impl Config {
    fn load() -> Result<Self> {
        let voice_core::paths::Paths {
            bench,
            game,
            index,
            cli,
            ..
        } = voice_core::paths::Paths::load()?;
        let studio = bench.join("voice-studio");
        let out = studio.join("opuscatalog");
        ensure!(
            bench.is_dir()
                && game.join("game_scarlett_master.exe").is_file()
                && index.is_file()
                && cli.is_file(),
            "Проверь каталог замеров, voices.tsv, игру и OpenRage"
        );
        ensure!(!bench.canonicalize()?.starts_with(game.canonicalize()?));
        subdir(&bench, "voice-studio")?;
        subdir(&studio, "opuscatalog")?;
        ensure!(
            fs2::available_space(&out)? > 512 * 1024 * 1024,
            "Свободно меньше 512 МиБ"
        );
        Ok(Self {
            game,
            cli,
            studio,
            out,
            index,
        })
    }
}
fn subdir(parent: &Path, name: &str) -> Result<PathBuf> {
    let d = parent.join(name);
    fs::create_dir_all(&d)?;
    ensure!(
        d.canonicalize()? == parent.canonicalize()?.join(name),
        "Ссылка в рабочем каталоге"
    );
    Ok(d)
}
fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c.stdin(Stdio::null());
    c
}
fn run(c: &mut Command) -> Result<Vec<u8>> {
    let out = c
        .output()
        .with_context(|| format!("Не удалось запустить {:?}", c.get_program()))?;
    ensure!(
        out.status.success(),
        "{:?}: {} {}",
        c.get_program(),
        String::from_utf8_lossy(&out.stderr)
            .chars()
            .take(500)
            .collect::<String>(),
        String::from_utf8_lossy(&out.stdout)
            .chars()
            .take(300)
            .collect::<String>()
    );
    Ok(out.stdout)
}
fn only(mut path: PathBuf) -> Result<PathBuf> {
    for _ in 0..16 {
        let mut files = fs::read_dir(&path)?;
        let file = files.next().context("AWC не извлечён")??;
        ensure!(files.next().is_none(), "Селектор охватывает несколько AWC");
        if file.file_type()?.is_file() {
            return Ok(file.path());
        }
        ensure!(file.file_type()?.is_dir());
        path = file.path();
    }
    bail!("Слишком глубокий путь AWC")
}
fn write_once(path: &Path, bytes: &[u8]) -> Result<()> {
    if !path.exists() {
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        match temp.persist_noclobber(path) {
            Ok(_) => return Ok(()),
            Err(e) if path.is_file() => drop(e),
            Err(e) => return Err(e.into()),
        }
    }
    ensure!(
        fs::read(path)? == bytes,
        "Другая запись уже существует: {}",
        path.display()
    );
    Ok(())
}
struct Line {
    id: String,
    group: String,
    stream: u32,
    samples: u32,
}
type Banks = BTreeMap<(String, String), Vec<Line>>;
fn add(ids: &mut BTreeSet<String>, id: &str) -> Result<()> {
    ensure!(
        id.len() == 24 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "Нужен ID студии из 24 шестнадцатеричных цифр"
    );
    ids.insert(id.to_ascii_lowercase());
    Ok(())
}
fn takes(studio: &Path, ids: &mut BTreeSet<String>) -> Result<()> {
    for shard in fs::read_dir(studio.join("project"))? {
        let path = shard?.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let v: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
        for (id, entry) in v.as_object().context("Ожидался каталог реплик")? {
            if entry["takes"].as_array().is_some_and(|arr| !arr.is_empty()) {
                add(ids, id)?
            }
        }
    }
    Ok(())
}
fn lines(index: &Path, ids: &BTreeSet<String>, group: Option<&str>, all: bool) -> Result<Banks> {
    let mut reader = BufReader::new(fs::File::open(index)?).lines();
    let header = reader.next().context("Пустой каталог реплик")??;
    ensure!(
        header.trim_start_matches('\u{feff}')
            == "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k",
        "Нужен voices.tsv из VoiceIndex"
    );
    let mut banks = BTreeMap::new();
    let mut matched = BTreeSet::new();
    for (number, line) in reader.enumerate() {
        let s = line?;
        let f = s.split('\t').collect::<Vec<_>>();
        ensure!(f.len() == 14, "Ошибка TSV, строка {}", number + 2);
        if f[0] != "single" || f[12] != "Opus-mono" || f[13] == "0" {
            continue;
        }
        let id = blake3::hash(
            format!(
                "{}\n{}\n{}\n{}\n{}\n{}\n{}",
                f[1], f[2], f[3], f[7], f[10], f[13], f[0]
            )
            .as_bytes(),
        )
        .to_hex()[..24]
            .to_owned();
        // Legacy --group selects only story lines. The global index also
        // admits ambient speech and checks pair uniqueness across archives.
        let grouped = f[7] == "pack/story000/story000.rpf"
            && group.is_some_and(|g| f[1].split_once("AU_").is_some_and(|(key, _)| key == g));
        if !all && !ids.contains(&id) && !grouped {
            continue;
        }
        ensure!(matches!(f[7], "pack/story000/story000.rpf" | "audio.rpf"));
        let (a, b) = f[10].split_once('/').context("Неверный селектор")?;
        ensure!([a, b].iter().all(|s| s.len() == 18
            && s.starts_with("0x")
            && s.as_bytes()[2..].iter().all(u8::is_ascii_hexdigit)));
        ensure!(matched.insert(id.clone()), "Дублируется {id}");
        let line = Line {
            id,
            group: f[1].split_once("AU_").map_or("other", |p| p.0).into(),
            stream: u32::from_str_radix(f[2], 16)?,
            samples: f[13].parse()?,
        };
        banks
            .entry((f[7].into(), f[10].into()))
            .or_insert_with(Vec::new)
            .push(line);
    }
    if let Some(id) = ids.difference(&matched).next() {
        bail!("{id}: однозначный моно Opus не найден")
    }
    ensure!(!banks.is_empty(), "Группа с однозначным звуком не найдена");
    Ok(banks)
}
fn process(c: &Config, banks: Banks, trace: bool, verify: bool) -> Result<Vec<Record>> {
    let mut records = vec![];
    let mut metrics = verify::Metrics::default();
    for ((archive, selector), items) in banks {
        let tmp = tempfile::tempdir_in(&c.out)?;
        let dest = tmp.path().join("bank");
        let (bank, entry) = selector.split_once('/').unwrap();
        run(command(&c.cli)
            .args(["rpf9", "extract"])
            .arg(c.game.join(archive))
            .arg(&dest)
            .args([bank, "--entry", entry, "--exe"])
            .arg(c.game.join("game_scarlett_master.exe")))?;
        let awc = only(dest)?;
        ensure!(
            awc.metadata()?.len() <= 256 * 1024 * 1024,
            "Слишком большой банк"
        );
        let bytes = fs::read(&awc)?;
        if verify {
            verify::export(c, &awc, tmp.path())?
        }
        for l in items {
            let packets = awc::parse(&bytes, l.stream, l.samples).with_context(|| l.id.clone())?;
            if verify {
                metrics
                    .check(tmp.path(), &l, &packets)
                    .with_context(|| l.id.clone())?;
            }
            let record = Record::from_packets(&l.id, l.samples, &packets);
            if trace {
                let folder = subdir(&subdir(&c.out, "trace")?, &l.id)?;
                for (i, p) in packets.iter().enumerate() {
                    write_once(&folder.join(format!("{i}.opus")), p)?;
                }
            }
            write_once(
                &c.out.join(format!("{}.json", l.id)),
                &serde_json::to_vec(&record)?,
            )?;
            println!(
                "{} {:08X} samples={} skip={} packets={}",
                l.id,
                l.stream,
                l.samples,
                awc::SKIP,
                packets.len()
            );
            records.push(record);
        }
    }
    metrics.report();
    Ok(records)
}
fn load_traces(root: &Path, ids: &BTreeSet<String>) -> Result<Vec<Record>> {
    let mut records = vec![];
    for id in ids {
        let path = root.join(format!("{id}.json"));
        let record: Record = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(record.id == *id && record.skip == awc::SKIP && record.samples > 0);
        let dir = root.join("trace").join(id);
        ensure!(
            fs::read_dir(&dir)?.count() == record.packets.len(),
            "Число пакетов {id}"
        );
        ensure!(
            record.packets.len() as u64 * u64::from(awc::FRAME)
                >= u64::from(record.samples) + u64::from(record.skip)
        );
        for (i, p) in record.packets.iter().enumerate() {
            let bin = fs::read(dir.join(format!("{i}.opus")))?;
            ensure!(
                p.frames == awc::FRAME
                    && !bin.is_empty()
                    && p.hash == blake3::hash(&bin).to_hex().as_str(),
                "Ошибка проверки {id}/{i}"
            );
        }
        records.push(record);
    }
    Ok(records)
}
fn report(records: &[Record]) {
    let mut starts = BTreeMap::new();
    let mut pairs = BTreeSet::new();
    let mut max_run = 0;
    let mut start_count = 0;
    let mut tails = BTreeMap::new();
    let mut hashes = BTreeSet::new();
    let mut repeats = 0;
    for r in records {
        *starts.entry(&r.packets[0].hash).or_insert(0usize) += 1;
        if let [a, b, ..] = &r.packets[..] {
            pairs.insert((&a.hash, &b.hash));
            start_count += 1;
        }
        max_run = max_run.max(
            r.packets
                .chunk_by(|a, b| a.hash == b.hash)
                .map(|p| p.len())
                .max()
                .unwrap_or_default(),
        );
        let need = (r.samples as usize + awc::SKIP as usize).div_ceil(awc::FRAME as usize);
        *tails.entry(r.packets.len() - need).or_insert(0usize) += 1;
        for packet in &r.packets {
            if !hashes.insert(&packet.hash) {
                repeats += 1;
            }
        }
    }
    let inside = records
        .iter()
        .flat_map(|r| &r.packets[1..])
        .filter(|p| starts.contains_key(&p.hash))
        .count();
    let pairs_inside = records
        .iter()
        .flat_map(|r| r.packets[1..].windows(2))
        .filter(|pair| pairs.contains(&(&pair[0].hash, &pair[1].hash)))
        .count();
    println!(
        "duplicate_start_pairs={} start_pairs_inside={pairs_inside} max_identical_run={max_run}",
        start_count - pairs.len()
    );
    println!(
        "packets={} unique={} duplicate_starts={} starts_inside={} unused_tail_histogram={tails:?}",
        hashes.len() + repeats,
        hashes.len(),
        records.len() - starts.len(),
        inside
    );
    for cnt in starts.values().filter(|n| **n > 1) {
        println!("Совпадающий начальный пакет у {cnt} реплик");
    }
}
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    if std::env::args().nth(1).as_deref() == Some("--audio-hashes") {
        ensure!(args.len() == 3, USAGE);
        let run = args.nth(1).context(USAGE)?;
        return global::ambient::dedup::scan(&Config::load()?, &run, &args.next().context(USAGE)?);
    }
    if std::env::args().nth(1).as_deref() == Some("--vodka") {
        let mode = match args.skip(1).collect::<Vec<_>>().as_slice() {
            [] => "--play",
            [flag] if flag == "--check" => "--config",
            _ => bail!("Play-Voice.cmd [--check]"),
        };
        let paths = voice_core::paths::Paths::load()?;
        ensure!(
            paths.inspector.ends_with("vodka.exe") && paths.inspector.is_file(),
            "Собери VODKA с озвучкой в target/release"
        );
        let root = paths
            .inspector
            .ancestors()
            .nth(4)
            .context("Проверь VODKA_SRC_DIR")?;
        let script = root.join("scripts/VodkaPlay.cs");
        ensure!(script.is_file(), "Не найден {}", script.display());
        let config = Config::load()?;
        global::build(&config, true)?;
        let status = Command::new("dotnet")
            .current_dir(root)
            .args(["run", "--file"])
            .arg(&script)
            .args(["--", mode, "--voice"])
            .env("VODKA_EXE", &paths.inspector)
            .env("VICTORY_GAME_DIR", &paths.game)
            .env("VICTORY_BENCH_CACHE_ROOT", &paths.bench)
            .status()
            .context("Не удалось запустить VodkaPlay.cs")?;
        ensure!(status.success(), "VodkaPlay завершился с кодом {status}");
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--install-chase-index") {
        ensure!(args.len() == 1, "{USAGE}");
        return global::ambient::chase::install(&Config::load()?);
    }
    if std::env::args().nth(1).as_deref() == Some("--chase-index") {
        ensure!(args.len() == 1, "{USAGE}");
        return global::ambient::chase::build(&Config::load()?);
    }
    if std::env::args().nth(1).as_deref() == Some("--ambient") {
        return global::ambient::scan(&Config::load()?, args.skip(1));
    }
    if std::env::args().nth(1).as_deref() == Some("--ambient-trace") {
        ensure!(args.len() == 2, "{USAGE}");
        return global::ambient::trace(&Config::load()?, Path::new(&args.nth(1).context(USAGE)?));
    }
    if let Some(flag @ ("--global" | "--ensure-global")) = std::env::args().nth(1).as_deref() {
        ensure!(args.len() == 1, "{USAGE}");
        return global::build(&Config::load()?, flag == "--ensure-global");
    }
    let mut ids = BTreeSet::new();
    let mut check = false;
    let mut group = None;
    let (mut trace, mut verify, mut take, mut cast) = (false, false, false, false);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--id" => add(&mut ids, &args.next().context(USAGE)?)?,
            "--group" => {
                let name = args.next().context(USAGE)?.to_ascii_uppercase();
                ensure!(
                    group.is_none()
                        && !name.is_empty()
                        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
                    "{USAGE}"
                );
                group = Some(name);
            }
            "--check-traces" => check = true,
            "--takes" => take = true,
            "--cast100" => cast = true,
            "--trace" => trace = true,
            "--verify" => verify = true,
            _ => bail!("{USAGE}"),
        }
    }
    let conf = Config::load()?;
    if take {
        takes(&conf.studio, &mut ids)?
    }
    if cast {
        let t = fs::read_to_string(conf.studio.join("cast100/sources/test.tsv"))?;
        for line in t.lines().skip(1) {
            add(
                &mut ids,
                line.split('\t').nth(1).context("Нужен ID в test.tsv")?,
            )?
        }
    }
    ensure!(!ids.is_empty() || group.is_some(), "{USAGE}");
    let records = if check {
        ensure!(
            !trace && !verify && group.is_none(),
            "--check-traces нельзя совмещать с записью или повторным экспортом"
        );
        load_traces(&conf.out, &ids)?
    } else {
        let banks = lines(&conf.index, &ids, group.as_deref(), false)?;
        process(&conf, banks, trace, verify)?
    };
    report(&records);
    println!("Готово: {} в {}", records.len(), conf.out.display());
    Ok(())
}
