//! VIctory v2 mod directory. The archive is flat; model.json retains the game path.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Deserialize, Serialize)]
pub struct Manifest {
    version: u8,
    pub game_blake3: String,
    pub archive: String,
    pub patched_archive: String,
}

pub fn read(file: &Path) -> Result<Manifest> {
    let manifest: Manifest = serde_json::from_slice(&fs::read(file)?)?;
    ensure!(
        manifest.version == 2 && manifest.patched_archive == super::name(&manifest.archive)?,
        "Нужен пакет VIctory v2"
    );
    Ok(manifest)
}

pub(super) fn stage(
    stage: &Path,
    archive: &str,
    leaf: &str,
    digest: &str,
    verified: &Path,
) -> Result<()> {
    let manifest = Manifest {
        version: 2,
        game_blake3: digest.into(),
        archive: archive.into(),
        patched_archive: leaf.into(),
    };
    fs::rename(verified, stage.join(leaf))?;
    fs::write(
        stage.join("model.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(())
}
