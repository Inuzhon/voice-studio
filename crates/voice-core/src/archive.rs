//! Offline AWC edits with OpenRage. Only verified, complete packages are published.
mod packages;
pub use packages::{Format, exports, repack};
pub mod portable;
mod sound;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, bail, ensure};
use sound::{Bank, check_wav, hash};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug)]
pub struct Tools {
    pub cli: PathBuf,
    pub game: PathBuf,
    pub inspector: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Clip {
    pub archive: String,
    pub selector: String,
    pub stream: String,
    pub samples: u32,
}

impl Clip {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            packages::ARCHIVES.contains(&self.archive.as_str()),
            "Неподдерживаемый архив"
        );
        let (a, b) = self
            .selector
            .split_once('/')
            .context("Нужны два идентификатора AWC")?;
        for s in [a, b] {
            ensure!(
                s.len() == 18
                    && s.starts_with("0x")
                    && s[2..].bytes().all(|c| c.is_ascii_hexdigit()),
                "Некорректный селектор AWC"
            );
        }
        ensure!(
            self.stream.len() == 8
                && self.stream.bytes().all(|c| c.is_ascii_hexdigit())
                && self.samples > 0,
            "Неверный поток или длина"
        );
        Ok(())
    }
}

fn command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.stdin(Stdio::null());
    cmd
}

fn run(cmd: &mut Command) -> Result<String> {
    let out = cmd
        .output()
        .with_context(|| format!("Запуск {}", Path::new(cmd.get_program()).display()))?;
    let text = String::from_utf8_lossy(&out.stdout);
    ensure!(
        out.status.success(),
        "{} завершился с кодом {}. {} {}",
        Path::new(cmd.get_program()).display(),
        out.status,
        String::from_utf8_lossy(&out.stderr)
            .chars()
            .take(900)
            .collect::<String>(),
        text.chars().take(900).collect::<String>()
    );
    Ok(text.into_owned())
}

fn free(dir: &Path, required: u64) -> Result<()> {
    let bytes = fs2::available_space(dir)?;
    ensure!(
        bytes >= required,
        "Недостаточно места, нужно {} МиБ, свободно {} МиБ",
        required.div_ceil(1 << 20),
        bytes >> 20
    );
    Ok(())
}

fn workspace(game: &Path, work: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(work)?;
    ensure!(
        path.file_name().is_some() && !path.components().any(|c| c == Component::ParentDir),
        "Некорректный рабочий каталог"
    );
    // Resolve the closest existing parent before creating any missing directories.
    let parent = path.parent().context("Нет родительского каталога")?;
    let ancestor = parent
        .ancestors()
        .find(|p| p.exists())
        .context("Рабочий диск недоступен")?;
    let game = game.canonicalize()?;
    ensure!(
        !ancestor.canonicalize()?.starts_with(&game),
        "Выберите каталог вне игры"
    );
    fs::create_dir_all(parent)?;
    ensure!(
        !parent.canonicalize()?.starts_with(&game),
        "Выберите каталог вне игры"
    );
    fs::create_dir(&path).with_context(|| format!("Нужна новая папка {}", path.display()))?;
    #[cfg(windows)]
    let path = if let Some(p) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        if let Some(unc) = p.strip_prefix(r"UNC\") {
            PathBuf::from(format!(r"\\{unc}"))
        } else {
            PathBuf::from(p)
        }
    } else {
        path
    };
    Ok(path)
}

fn only_file(dir: &Path) -> Result<PathBuf> {
    let mut p = dir.to_owned();
    for _ in 0..16 {
        let mut entries = fs::read_dir(&p)?;
        let entry = entries.next().context("OpenRage не извлёк контейнер")??;
        ensure!(
            entries.next().is_none(),
            "Селектор должен указывать один AWC"
        );
        if entry.file_type()?.is_file() {
            return Ok(entry.path());
        }
        ensure!(
            entry.file_type()?.is_dir(),
            "Ссылка внутри распакованного архива"
        );
        p = entry.path();
    }
    bail!("Превышена глубина вложения AWC")
}

impl Tools {
    pub fn engine_format(&self) -> Format {
        if self.inspector.ends_with("vodka.exe") {
            Format::Vodka
        } else {
            Format::Victory
        }
    }

    fn exe(&self) -> PathBuf {
        self.game.join("game_scarlett_master.exe")
    }

    fn unpack(&self, source: &Path, sel: &str, dest: &Path) -> Result<PathBuf> {
        let (bank, entry) = sel.split_once('/').context("Неверный селектор AWC")?;
        run(command(&self.cli)
            .args(["rpf9", "extract"])
            .arg(source)
            .arg(dest)
            .args([bank, "--entry", entry, "--exe"])
            .arg(self.exe()))?;
        only_file(dest)
    }

    fn decode(&self, awc: &Path, dest: &Path, bank: &Bank) -> Result<()> {
        let bytes: u64 = bank
            .streams
            .values()
            .map(|n| u64::from(*n) * 2 + 4096)
            .sum();
        free(awc.parent().context("Нет каталога для AWC")?, bytes)?;
        run(command(&self.cli)
            .args(["awc", "export"])
            .arg(awc)
            .arg(dest)
            .args(["--wav", "--game"])
            .arg(&self.game))?;
        for (id, samples) in &bank.streams {
            check_wav(&dest.join(format!("{id}.wav")), *samples)?;
        }
        Ok(())
    }

    fn game_hash(&self) -> Result<String> {
        // Compute directly when this portable installation has no engine binary.
        let digest = hash(&self.exe())?.to_hex().to_string();
        if self.inspector.is_file() {
            let inspection = run(command(&self.inspector).arg("inspect").arg(self.exe()))?;
            ensure!(
                inspection.lines().any(|line| {
                    let mut row = line.split_whitespace();
                    row.next() == Some("blake3") && row.next() == Some(&digest)
                }),
                "Контрольная сумма игры не совпала с выводом inspect"
            );
        }
        Ok(digest)
    }
}

/// Return the only requested WAV. Other decoded streams live in a private scratch directory.
pub fn extract(tools: &Tools, clip: &Clip, work: &Path) -> Result<PathBuf> {
    let mut files = extract_bank(tools, std::slice::from_ref(clip), work)?;
    files.pop().context("Нет оригинала")
}

/// Decode one container once, returning only requested streams in request order.
pub fn extract_bank(tools: &Tools, clips: &[Clip], work: &Path) -> Result<Vec<PathBuf>> {
    let clip = clips.first().context("Нет выбранных потоков")?;
    let mut ids = std::collections::BTreeSet::new();
    for item in clips {
        item.validate()?;
        ensure!(
            item.archive == clip.archive && item.selector == clip.selector,
            "Разные контейнеры AWC"
        );
        ensure!(
            ids.insert(item.stream.to_ascii_uppercase()),
            "Повтор потока"
        );
    }
    let work = workspace(&tools.game, work)?;
    let temp = tempfile::tempdir_in(&work)?;
    let awc = tools.unpack(
        &tools.game.join(&clip.archive),
        &clip.selector,
        &temp.path().join("bank"),
    )?;
    let bank = Bank::inspect(&awc)?;
    for item in clips {
        bank.require(&item.stream.to_ascii_uppercase(), item.samples)?;
    }
    let decoded = temp.path().join("wav");
    tools.decode(&awc, &decoded, &bank)?;
    clips
        .iter()
        .map(|item| {
            let name = format!("{}.wav", item.stream.to_ascii_uppercase());
            let result = work.join(&name);
            fs::rename(decoded.join(&name), &result)?;
            Ok(result)
        })
        .collect()
}

type Takes<'a> = BTreeMap<String, (&'a Clip, &'a Path)>;

fn group(items: &[(Clip, PathBuf)]) -> Result<BTreeMap<String, Takes<'_>>> {
    let archive = &items.first().context("Нет выбранных дублей")?.0.archive;
    let mut groups = BTreeMap::<String, Takes>::new();
    for (clip, path) in items {
        clip.validate()?;
        ensure!(
            clip.archive == *archive,
            "Нужна отдельная сборка для каждого RPF"
        );
        let takes = groups
            .entry(clip.selector.to_ascii_lowercase())
            .or_default();
        ensure!(
            takes
                .insert(clip.stream.to_ascii_uppercase(), (clip, path))
                .is_none(),
            "Для потока {} выбран второй дубль",
            clip.stream
        );
    }
    Ok(groups)
}

fn edit(
    tools: &Tools,
    source: &Path,
    selector: &str,
    takes: &Takes<'_>,
    changes: &Path,
) -> Result<blake3::Hash> {
    let scratch = tempfile::tempdir_in(changes.parent().context("Нет каталога задания")?)?;
    let dir = scratch.path();
    let mut current = tools.unpack(source, selector, &dir.join("source"))?;
    let before = Bank::inspect(&current)?;
    for (id, (clip, _)) in takes {
        before.require(id, clip.samples)?;
    }
    let en = dir.join("original");
    tools.decode(&current, &en, &before)?;
    for (i, (id, (clip, take))) in takes.iter().enumerate() {
        let next = dir.join(format!("take-{i}.awc"));
        let frozen = dir.join("recording.wav");
        // A private copy is read so a new recording in the editor cannot alter this job.
        fs::copy(take, &frozen)?;
        check_wav(&frozen, clip.samples)?;
        run(command(&tools.cli)
            .args(["awc", "replace"])
            .arg(&current)
            .arg(id)
            .arg(&frozen)
            .arg(&next)
            .args(["--length", "own", "--markers", "keep", "--game"])
            .arg(&tools.game))
        .with_context(|| format!("Не удалось заменить поток {id}"))?;
        if i > 0 {
            fs::remove_file(&current)?;
        }
        current = next;
    }
    ensure!(
        Bank::inspect(&current)? == before,
        "Изменились параметры AWC, анимация или маркеры"
    );
    let decoded = dir.join("decoded");
    tools.decode(&current, &decoded, &before)?;
    for id in before.streams.keys() {
        let name = format!("{id}.wav");
        let changed = hash(&en.join(&name))? != hash(&decoded.join(&name))?;
        ensure!(
            changed == takes.contains_key(id),
            "Ошибка сверки потока {id}. Проверьте набор изменённых реплик"
        );
    }
    let dest = changes.join(selector);
    fs::create_dir_all(dest.parent().context("Нет каталога контейнера")?)?;
    fs::rename(current, &dest)?;
    hash(&dest)
}

fn write_patch(
    tools: &Tools,
    source: &Path,
    changes: &Path,
    dest: &Path,
    work: &Path,
    progress: &impl Fn(&str),
) -> Result<()> {
    let mut child = command(&tools.cli)
        .args(["rpf9", "patch"])
        .arg(source)
        .arg("--from")
        .arg(changes)
        .arg("--out")
        .arg(dest)
        .arg("--exe")
        .arg(tools.exe())
        .stdout(File::create_new(work.join("patch.txt"))?)
        .stderr(Stdio::piped())
        .spawn()?;
    let mut last = String::new();
    if let Some(pipe) = child.stderr.take() {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            if let Some(data) = line
                .strip_prefix("writing ")
                .and_then(|s| s.rsplit_once(", "))
            {
                progress(&format!(
                    "Запись архива · {}",
                    data.1.replace(" of ", " из ")
                ));
            }
            last = line;
        }
    }
    ensure!(
        child.wait()?.success(),
        "OpenRage не смог собрать архив. {last}"
    );
    Ok(())
}

/// Group by AWC first, then pass the complete tree to a single RPF9 patch operation.
/// --from avoids Windows command-line limits on projects with many containers.
pub fn build(
    tools: &Tools,
    items: &[(Clip, PathBuf)],
    work: &Path,
    full: bool,
    progress: impl Fn(&str),
) -> Result<PathBuf> {
    build_for(
        tools,
        items,
        work,
        full.then_some(tools.engine_format()),
        progress,
    )
}

pub fn build_for(
    tools: &Tools,
    items: &[(Clip, PathBuf)],
    work: &Path,
    format: Option<Format>,
    progress: impl Fn(&str),
) -> Result<PathBuf> {
    let groups = group(items)?;
    for (clip, take) in items {
        check_wav(take, clip.samples)?;
    }
    let archive = &items[0].0.archive;
    let source = tools.game.join(archive);
    let source_bytes = source.metadata()?.len();
    let work = workspace(&tools.game, work)?;
    let changes = work.join("changes");
    fs::create_dir(&changes)?;
    let mut expected = BTreeMap::new();
    for (index, (selector, takes)) in groups.iter().enumerate() {
        progress(&format!(
            "Контейнер {} из {} · дублей {}",
            index + 1,
            groups.len(),
            takes.len()
        ));
        let digest = edit(tools, &source, selector, takes, &changes)
            .with_context(|| format!("AWC {selector}"))?;
        expected.insert(selector, digest);
    }
    progress("Проверка размещения новых записей в архиве");
    let fits = run(command(&tools.cli)
        .args(["rpf9", "fits"])
        .arg(&source)
        .arg("--from")
        .arg(&changes)
        .arg("--exe")
        .arg(tools.exe())
        .arg("--quiet"))?;
    fs::write(work.join("fits.txt"), fits)?;
    let Some(format) = format else {
        return Ok(changes);
    };

    let digest = tools.game_hash()?;
    free(&work, source_bytes + 128 * 1024 * 1024)?;
    let name = source.file_name().context("Некорректное имя RPF")?;
    let staging = tempfile::tempdir_in(&work)?;
    let dest = staging.path().join(name);
    progress(&format!(
        "Создание копии · {:.2} ГиБ",
        source_bytes as f64 / 1073741824.0
    ));
    write_patch(tools, &source, &changes, &dest, &work, &progress)?;
    progress("Сверка таблиц и изменённых записей RPF9");
    let report = run(command(&tools.cli)
        .args(["rpf9", "verify-patch"])
        .arg(&source)
        .arg(&dest)
        .arg("--exe")
        .arg(tools.exe()))?;
    fs::write(work.join("verify.txt"), &report)?;
    let rows = report
        .lines()
        .filter(|s| s.contains(" stored byte(s) differ in "))
        .count();
    ensure!(
        rows == expected.len(),
        "В RPF изменено {rows} записей, ожидалось {}",
        expected.len()
    );
    ensure!(
        dest.metadata()?.len() == source_bytes,
        "Длина архива изменилась"
    );
    let mut header = [0; 64];
    let mut patched = [0; 64];
    File::open(&source)?.read_exact(&mut header)?;
    File::open(&dest)?.read_exact(&mut patched)?;
    ensure!(
        header[..4] == *b"9FPR" && header == patched,
        "Заголовок архива изменился"
    );
    for (index, (selector, digest)) in expected.iter().enumerate() {
        progress(&format!(
            "Повторное извлечение AWC {} из {}",
            index + 1,
            expected.len()
        ));
        let scratch = tempfile::tempdir_in(&work)?;
        let actual = tools.unpack(&dest, selector, &scratch.path().join("restored"))?;
        ensure!(
            hash(&actual)? == *digest,
            "Повторное извлечение {selector} не совпало"
        );
    }
    ensure!(
        hash(&tools.exe())?.to_hex().as_str() == digest,
        "Сборка игры сменилась во время работы"
    );
    packages::publish(
        &work,
        archive,
        &digest,
        format,
        &tools.game,
        &dest,
        &progress,
    )
}
