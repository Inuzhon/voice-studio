//! Output formats shared by the editor and the offline VVP unpacker.
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use std::{fs, path::Path};

mod game;
mod gta6rt;
pub mod victory;
mod vise;
mod vodka;

pub const ARCHIVES: [&str; 2] = ["audio.rpf", "pack/story000/story000.rpf"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Vodka,
    Victory,
    Overlay,
    Vise,
    Game,
    Portable,
}
impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Self::Vodka => "VODKA",
            Self::Victory => "VIctory",
            Self::Overlay => "Mandy / Kuma",
            Self::Vise => "VISE VFS · пробный",
            Self::Game => "Копия игры",
            Self::Portable => "Переносной VVP",
        }
    }
}

pub fn name(archive: &str) -> Result<&str> {
    ensure!(ARCHIVES.contains(&archive), "Неизвестный архив");
    Ok(archive.rsplit('/').next().unwrap())
}

struct Layout {
    root: &'static str,
    instructions: &'static str,
}

impl Format {
    /// Moves an already verified RPF into an empty, private staging directory.
    /// The caller owns the transaction and commits the finished tree by rename.
    pub fn stage(self, stage: &Path, archive: &str, digest: &str, verified: &Path) -> Result<()> {
        let leaf = name(archive)?;
        ensure!(
            stage.read_dir()?.next().is_none(),
            "Нужен пустой каталог пакета"
        );
        let Layout { root, instructions } = match self {
            Self::Vodka => return vodka::stage(stage, archive, leaf, digest, verified),
            Self::Victory => return victory::stage(stage, archive, leaf, digest, verified),
            Self::Overlay => gta6rt::LAYOUT,
            Self::Vise => vise::LAYOUT,
            Self::Game => game::LAYOUT,
            Self::Portable => bail!("VVP нужно сначала распаковать"),
        };
        let output = stage.join(root).join(archive);
        fs::create_dir_all(output.parent().unwrap())?;
        fs::rename(verified, &output)?;
        fs::write(
            stage.join("README.txt"),
            format!(
                "{instructions}\n\n{root}/{archive}\nBLAKE3 EXE = {digest}\nИспользуй только с той же версией игры. Не объединяй две замены одного RPF.\n"
            ),
        )?;
        Ok(())
    }
}

#[test]
fn rejects_bad_staging_before_moving_audio() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let stage = dir.path().join("stage");
    fs::create_dir(&stage)?;
    let source = dir.path().join("original");
    fs::write(&source, b"unchanged")?;
    assert!(
        Format::Victory
            .stage(&stage, "../audio.rpf", "digest", &source)
            .is_err()
    );
    assert!(
        Format::Portable
            .stage(&stage, "audio.rpf", "digest", &source)
            .is_err()
    );
    fs::write(stage.join("model.json"), b"existing")?;
    assert!(
        Format::Victory
            .stage(&stage, "audio.rpf", "digest", &source)
            .is_err()
    );
    assert_eq!(fs::read(source)?, b"unchanged");
    assert_eq!(fs::read(stage.join("model.json"))?, b"existing");
    Ok(())
}
