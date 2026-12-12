//! VODKA's victory-mods loader reads the same v2 manifests as VIctory.
use anyhow::Result;
use std::{fs, path::Path};

pub(super) fn stage(
    stage: &Path,
    archive: &str,
    leaf: &str,
    digest: &str,
    verified: &Path,
) -> Result<()> {
    super::victory::stage(stage, archive, leaf, digest, verified)?;
    fs::write(
        stage.join("README.txt"),
        format!(
            "VODKA с поддержкой victory-mods\n\nПомести папку с model.json в mods/models активного профиля VODKA. Включи пакет в профиле и перезапусти игру.\nИспользуй только одну замену {archive}. Сохрани оригинальный архив игры.\nBLAKE3 EXE = {digest}\n"
        ),
    )?;
    Ok(())
}
