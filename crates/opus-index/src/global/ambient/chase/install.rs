//! Explicit publication only. Lock both producers, back up both files and
//! commit the engine-visible binary last via a same-directory atomic rename.
use super::{BANKS, Config, HEADER, MAX_ANCHORS, RECORD, Value, atomic, current, sources, subdir};
use crate::global::{build_lock, validated};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};

const BIN: &str = "global-v1.bin";
const REPORT: &str = "global-v1.json";

fn verify(bytes: &[u8], raw: &[u8]) -> Result<()> {
    let r: Value = serde_json::from_slice(raw)?;
    ensure!(r["errors"] == 0 && r["story"]["covered"].as_u64().unwrap_or(0) > 0);
    let groups = r["groups"].as_array().context("Нет групп")?;
    for bank in BANKS {
        ensure!(
            groups
                .iter()
                .any(|g| g["group"] == bank && g["covered"].as_u64().unwrap_or(0) > 0),
            "Нет банка {bank}"
        );
    }
    for k in ["covered", "eligible", "anchors"] {
        ensure!(
            r["story"][k]
                .as_u64()
                .context(k)?
                .checked_add(r["ambient"][k].as_u64().context(k)?)
                == Some(r[k].as_u64().context(k)?)
        );
    }
    let mut previous = None;
    for rec in bytes[HEADER..].as_chunks::<RECORD>().0 {
        let a = u64::from_le_bytes(rec[..8].try_into()?);
        let b = u64::from_le_bytes(rec[8..16].try_into()?);
        ensure!(
            a != b
                && a != 0
                && b != 0
                && previous < Some((a, b))
                && u32::from_le_bytes(rec[28..].try_into()?) != 0,
            "Некорректная пара в расширенном индексе"
        );
        previous = Some((a, b));
    }
    Ok(())
}

fn old(path: &Path, max: usize) -> Result<Option<Vec<u8>>> {
    if !path.try_exists()? {
        return Ok(None);
    }
    let metadata = path.symlink_metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= max as u64,
        "Проверь {}",
        path.display()
    );
    Ok(Some(fs::read(path)?))
}
fn restore(path: &Path, previous: Option<&[u8]>, ours: &[u8]) -> Result<()> {
    ensure!(fs::read(path)? == ours, "Файл изменён извне, откат отменён");
    match previous {
        Some(bytes) => atomic(path, bytes),
        None => Ok(fs::remove_file(path)?),
    }
}
pub(crate) fn install(c: &Config) -> Result<()> {
    let dir = subdir(&subdir(&c.studio, "chase")?, "index")?;
    let _candidate = build_lock(&dir)?;
    let _live = build_lock(&subdir(&c.out, "global-v1")?)?;
    let stamp = sources(c)?;
    let (bin, raw) = validated(&dir.join(BIN), &dir.join(REPORT), &stamp)?;
    verify(&bin, &raw)?;
    let live = subdir(&c.studio, "live")?;
    let index = live.join(BIN);
    let report = live.join(REPORT);
    let previous = old(&index, HEADER + MAX_ANCHORS * RECORD)?;
    let metadata = old(&report, 32 << 20)?;
    if previous.as_deref() == Some(&bin) && metadata.as_deref() == Some(&raw) {
        eprintln!("Расширенный индекс уже установлен");
        return Ok(());
    }
    if previous.is_some() || metadata.is_some() {
        let backups = subdir(&dir, "backups")?;
        let backup = tempfile::Builder::new()
            .prefix("previous-")
            .tempdir_in(backups)?;
        if let Some(data) = &previous {
            atomic(&backup.path().join(BIN), data)?;
        }
        if let Some(data) = &metadata {
            atomic(&backup.path().join(REPORT), data)?;
        }
        eprintln!("Предыдущие файлы сохранены в {}", backup.keep().display());
    }
    ensure!(
        stamp == sources(c)?,
        "Источники изменились перед установкой"
    );
    atomic(&report, &raw)?;
    if let Err(e) = atomic(&index, &bin) {
        restore(&report, metadata.as_deref(), &raw)?;
        return Err(e);
    }
    if let Err(e) = current(&index, &report, &stamp) {
        restore(&index, previous.as_deref(), &bin)?;
        restore(&report, metadata.as_deref(), &raw)?;
        return Err(e);
    }
    eprintln!("Установлен расширенный индекс. Пакеты озвучки остались без изменений.");
    Ok(())
}
