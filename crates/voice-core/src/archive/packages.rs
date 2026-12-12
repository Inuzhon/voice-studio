use super::*;
pub(super) use voice_mods::ARCHIVES;
pub use voice_mods::Format;
use voice_mods::{
    name,
    victory::{self, Manifest},
};

pub(super) fn publish(
    work: &Path,
    archive: &str,
    digest: &str,
    format: Format,
    game: &Path,
    verified: &Path,
    progress: &impl Fn(&str),
) -> Result<PathBuf> {
    name(archive)?;
    let dir = tempfile::tempdir_in(work)?;
    let stage = dir.path();
    let folder = format!(
        "Voice Studio {}",
        work.file_name().unwrap_or_default().to_string_lossy()
    );
    let package = work.join(&folder);
    ensure!(!package.try_exists()?, "Папка пакета уже существует");
    progress(&format!("Упаковка · {}", format.label()));
    match format {
        Format::Vodka | Format::Victory | Format::Overlay | Format::Game | Format::Vise => {
            format.stage(stage, archive, digest, verified)?
        }
        Format::Portable => {
            let tool = std::env::current_exe()?.with_file_name("voice-pack.exe");
            ensure!(
                tool.is_file(),
                "Нет voice-pack.exe рядом со студией. Выполни sh start.sh"
            );
            fs::copy(tool, stage.join("voice-pack.exe"))?;
            progress("Сравнение оригинала и RPF · запись различий");
            portable::encode(
                &game.join(archive),
                verified,
                archive,
                digest,
                &stage.join("voice.vvp"),
                progress,
            )?;
            fs::write(
                stage.join("README.txt"),
                format!(
                    "Переносной пакет Voice Studio\n{archive}\nBLAKE3 EXE = {digest}\n\nЗапусти voice-pack.exe и укажи исходную папку игры, формат и путь к НОВОЙ папке. Оригиналы не заменяются. Нужен свободный объём под один RPF.\n\nКоманда из каталога пакета\n.\\voice-pack.exe \"<папка игры>\" overlay \"<новая папка>\"\n\nvodka — помести папку с model.json в mods/models профиля VODKA с victory-mods и включи пакет перед запуском.\nvictory — помести полученную папку Voice Studio … в mods/models активного профиля VIctory и включи в F1 → Mods.\noverlay — Mandy и Kuma через --overlay.\nvise — VISE VFS, экспериментальный вариант mods/g/.\ngame — архив с относительным путём для отдельной полной копии игры.\n\nИспользуй утилиту из доверенной сборки. Контрольные суммы проверяют совместимость, а не авторство.\n"
                ),
            )?;
        }
    }
    fs::rename(stage, &package)?;
    let _ = dir.keep();
    Ok(package)
}

// Only locally produced VIctory v2 jobs are enumerated. A client-supplied path is not used.
fn previous(root: &Path, job: &str) -> Result<(Manifest, PathBuf)> {
    let (time, key) = job.split_once('-').context("Неверный номер сборки")?;
    ensure!(
        (1..=16).contains(&time.len())
            && time.bytes().all(|c| c.is_ascii_digit())
            && key.len() == 8
            && key.bytes().all(|c| c.is_ascii_hexdigit()),
        "Неверный номер сборки"
    );
    let dir = root.join(job).join(format!("Voice Studio {job}"));
    let file = dir.join("model.json");
    ensure!(
        file.canonicalize()?.starts_with(root.canonicalize()?) && file.metadata()?.len() < 4096,
        "Проверь манифест"
    );
    let manifest = victory::read(&file)?;
    let source = dir.join(&manifest.patched_archive);
    ensure!(
        source.is_file() && source.canonicalize()?.starts_with(root.canonicalize()?),
        "Нет архива внутри exports"
    );
    Ok((manifest, source))
}

pub fn exports(root: &Path) -> BTreeMap<String, String> {
    root.read_dir()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let job = entry.file_name().into_string().ok()?;
            let (m, _) = previous(root, &job).ok()?;
            Some((job, m.archive))
        })
        .collect()
}

pub fn repack(
    tools: &Tools,
    work: &Path,
    job: &str,
    format: Format,
    progress: impl Fn(&str),
) -> Result<PathBuf> {
    let root = work.parent().context("Нет каталога сборок")?;
    let (m, source) = previous(root, job)?;
    let archive = &m.archive;
    let original = tools.game.join(archive);
    let digest = tools.game_hash()?;
    ensure!(digest == m.game_blake3, "Сборка игры отличается от пакета");
    let size = original.metadata()?.len();
    ensure!(size == source.metadata()?.len(), "Изменилась длина RPF");
    let work = workspace(&tools.game, work)?;
    progress("Повторная сверка архива с игрой");
    let report = run(command(&tools.cli)
        .args(["rpf9", "verify-patch"])
        .arg(&original)
        .arg(&source)
        .arg("--exe")
        .arg(tools.exe()))?;
    ensure!(
        report.contains(" stored byte(s) differ in "),
        "Нет изменённых записей"
    );
    fs::write(work.join("verify.txt"), report)?;
    let temp = tempfile::tempdir_in(&work)?;
    let path = if format == Format::Portable {
        source
    } else {
        free(&work, size + 128 * 1024 * 1024)?;
        progress("Копирование проверенного RPF");
        let copy = temp.path().join(name(archive)?);
        ensure!(
            fs::copy(&source, &copy)? == size && hash(&source)? == hash(&copy)?,
            "Копия отличается"
        );
        copy
    };
    publish(
        &work,
        archive,
        &digest,
        format,
        &tools.game,
        &path,
        &progress,
    )
}
