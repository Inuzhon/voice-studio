//! Extract an entire bank or a private directory for each requested selector.
use super::*;
fn command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(std::process::Stdio::null());
    cmd
}

pub(super) fn extract(
    cli: &Path,
    archive: &Path,
    dest: &Path,
    selector: &str,
    entry: Option<&str>,
    game: &Path,
) -> Result<()> {
    fs::create_dir_all(dest)?;
    let mut cmd = command(cli);
    cmd.args(["rpf9", "extract"])
        .arg(archive)
        .arg(dest)
        .arg(selector)
        .args(["--exe"])
        .arg(game.join("game_scarlett_master.exe"));
    if let Some(entry) = entry {
        cmd.args(["--entry", entry]);
    }
    let out = cmd
        .output()
        .with_context(|| format!("Запуск {}", cli.display()))?;
    ensure!(
        out.status.success(),
        "rpf9 extract не смог открыть {}: {} {}",
        archive.display(),
        String::from_utf8_lossy(&out.stderr)
            .chars()
            .take(500)
            .collect::<String>(),
        String::from_utf8_lossy(&out.stdout)
            .chars()
            .take(300)
            .collect::<String>()
    );
    Ok(())
}

pub(super) fn files(dir: &Path) -> Result<HashMap<String, PathBuf>> {
    let mut files = HashMap::new();
    let mut stack = vec![(dir.to_owned(), 0)];
    while let Some((parent, depth)) = stack.pop() {
        ensure!(depth <= 16, "Слишком глубокий каталог банка");
        for entry in fs::read_dir(parent)? {
            let entry = entry?;
            let ty = entry.file_type()?;
            let path = entry.path();
            if ty.is_dir() {
                stack.push((path, depth + 1));
                continue;
            }
            ensure!(ty.is_file(), "Ссылка внутри распакованного архива");
            let name = path
                .file_stem()
                .and_then(|v| v.to_str())
                .context("Неверное имя AWC")?;
            let key = name.to_ascii_lowercase();
            ensure!(files.insert(key, path).is_none(), "Неоднозначное имя AWC");
        }
    }
    Ok(files)
}

pub(super) fn single(dir: &Path) -> Result<PathBuf> {
    let map = files(dir)?;
    ensure!(map.len() == 1, "По селектору нужен ровно один AWC");
    Ok(map.into_values().next().unwrap())
}

pub(super) fn lookup<'a>(all: &'a HashMap<String, PathBuf>, row: &RowInfo) -> Option<&'a PathBuf> {
    let hash = format!("hash_{}", row.selector_b[2..].to_ascii_lowercase());
    all.get(&hash).or_else(|| all.get(&row.container_key))
}
