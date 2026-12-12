//! Resolve workstation paths at runtime, without embedding the build directory.
use anyhow::{Context, Result};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

pub struct Paths {
    pub inspector: PathBuf,
    pub bench: PathBuf,
    pub game: PathBuf,
    pub index: PathBuf,
    pub cli: PathBuf,
}

fn path(base: &Path, file: &str, key: &str, override_path: Option<PathBuf>) -> Result<PathBuf> {
    let value = override_path
        .or_else(|| {
            file.trim_start_matches('\u{feff}')
                .lines()
                .filter_map(|line| line.split_once('='))
                .find(|(k, _)| k.trim() == key)
                .map(|(_, v)| PathBuf::from(v.trim().trim_matches('"')))
        })
        .filter(|v| !v.as_os_str().is_empty())
        .with_context(|| format!("Укажи {key} в {}", base.join(".env").display()))?;
    Ok(std::path::absolute(base.join(value))?)
}

impl Paths {
    pub fn load() -> Result<Self> {
        let exe = env::current_exe()?;
        let cwd = env::current_dir()?;
        let studio = exe
            .parent()
            .filter(|dir| dir.join(".env.example").is_file() || dir.join(".env").is_file())
            .or_else(|| {
                exe.ancestors()
                    .skip(1)
                    .chain(cwd.ancestors())
                    .find(|p| p.join("start.sh").is_file() && p.join("Cargo.toml").is_file())
            })
            .context("Не найден каталог Voice Studio")?;
        Self::read(studio, |k| env::var_os(k).map(PathBuf::from))
    }

    fn read(studio: &Path, get: impl Fn(&str) -> Option<PathBuf>) -> Result<Self> {
        let file = studio.join(".env");
        let text = match fs::read_to_string(&file) {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => {
                return Err(e).with_context(|| format!("Не удалось открыть {}", file.display()));
            }
        };
        let local = |key| path(studio, &text, key, get(key));
        let configured = |key: &str| {
            get(key).is_some()
                || text
                    .trim_start_matches('\u{feff}')
                    .lines()
                    .any(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == key))
        };
        let (engine, binary) = if configured("VODKA_SRC_DIR") {
            (local("VODKA_SRC_DIR")?, "vodka.exe")
        } else {
            (
                local("VICTORY_SRC_DIR")
                    .context("Укажи VODKA_SRC_DIR или VICTORY_SRC_DIR в .env")?,
                "victory.exe",
            )
        };
        let shared_file = if configured("VOICE_PATHS_ENV") {
            local("VOICE_PATHS_ENV")?
        } else {
            engine.join(".env")
        };
        let shared = fs::read_to_string(&shared_file)
            .with_context(|| format!("Проверь настройки игры в {}", shared_file.display()))?;
        let base = shared_file
            .parent()
            .context("Неверный путь к настройкам игры")?;
        let shared_path = |key| path(base, &shared, key, get(key));
        Ok(Self {
            bench: shared_path("VICTORY_BENCH_CACHE_ROOT")?,
            game: shared_path("VICTORY_GAME_DIR")?,
            inspector: engine.join("target/release").join(binary),
            index: local("VOICE_INDEX")?,
            cli: local("OPENRAGE_CLI")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_paths_from_their_own_files_and_allows_overrides() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        let engine = root.join("my engine");
        fs::create_dir(&engine)?;
        fs::write(
            engine.join(".env"),
            "VICTORY_GAME_DIR=game\nVICTORY_BENCH_CACHE_ROOT=bench\n",
        )?;
        fs::write(
            root.join(".env"),
            "\u{feff}# sample\r\nVICTORY_SRC_DIR=\"my engine\"\r\nVOICE_INDEX=audio files/voices.tsv\r\nOPENRAGE_CLI=tools/old.exe\r\n",
        )?;
        let p = Paths::read(root, |k| {
            (k == "OPENRAGE_CLI").then(|| PathBuf::from("new.exe"))
        })?;
        assert_eq!(p.cli, root.join("new.exe"));
        assert_eq!(p.inspector, engine.join("target/release/victory.exe"));
        assert_eq!(p.index, root.join("audio files/voices.tsv"));
        assert_eq!(p.game, engine.join("game"));
        assert_eq!(p.bench, engine.join("bench"));
        assert!(path(root, "VOICE_INDEX=\"\"", "VOICE_INDEX", None).is_err());
        Ok(())
    }

    #[test]
    fn vodka_reuses_shared_data_and_respects_isolated_cache() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        fs::create_dir(root.join("shared"))?;
        fs::write(
            root.join("shared/game.env"),
            "VICTORY_GAME_DIR=game\nVICTORY_BENCH_CACHE_ROOT=bench",
        )?;
        fs::write(
            root.join(".env"),
            "VODKA_SRC_DIR=vodka\nVICTORY_SRC_DIR=legacy\nVOICE_PATHS_ENV=shared/game.env\nVOICE_INDEX=index\nOPENRAGE_CLI=cli",
        )?;
        let p = Paths::read(root, |k| {
            (k == "VICTORY_BENCH_CACHE_ROOT").then(|| root.join("demo"))
        })?;
        assert_eq!(p.game, root.join("shared/game"));
        assert_eq!(p.bench, root.join("demo"));
        assert_eq!(p.inspector, root.join("vodka/target/release/vodka.exe"));
        assert!(
            Paths::read(root, |k| (k == "VOICE_PATHS_ENV")
                .then(|| root.join("missing")))
            .is_err()
        );
        Ok(())
    }
}
