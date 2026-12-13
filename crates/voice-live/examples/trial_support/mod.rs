use anyhow::{Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};
use voice_live::bounded;

pub(super) fn local(path: PathBuf) -> Result<PathBuf> {
    ensure!(
        path.canonicalize()? == path,
        "Подмена пути {}",
        path.display()
    );
    Ok(path)
}

pub(super) fn global(live: &Path) -> Result<Vec<u8>> {
    let b = bounded(&local(live.join("global-v1.bin"))?, 48 + 32 * 2_000_000)?;
    ensure!(
        b.len() >= 48 && &b[..8] == b"VSGLOB01",
        "Нет глобального индекса"
    );
    let count = u32::from_le_bytes(b[12..16].try_into()?) as usize;
    ensure!(
        b.len() == 48 + count * 32 && blake3::hash(&b[48..]).as_bytes() == &b[16..48],
        "Повреждён глобальный индекс"
    );
    Ok(b)
}

pub(super) fn digest(file: &Path) -> Result<String> {
    Ok(blake3::Hasher::new()
        .update_reader(fs::File::open(local(file.to_owned())?)?)?
        .finalize()
        .to_string())
}
