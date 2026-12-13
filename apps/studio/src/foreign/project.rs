//! Persist the imported takes one complete project shard at a time.
use super::*;
fn put(path: &Path, bytes: &[u8]) -> Result<()> {
    if path.is_file() {
        ensure!(
            voice_live::bounded(path, bytes.len() as u64)? == bytes,
            "Файл {} уже занят другим дублем",
            path.display()
        );
        return Ok(());
    }
    voice_live::atomic(path, bytes, false)
}

pub(super) fn take_path(root: &Path, line: &str, take: &str, raw: bool) -> PathBuf {
    root.join("clips")
        .join(line)
        .join(take)
        .join(if raw { "raw.wav" } else { "ready.wav" })
}

pub(super) fn can_add(entry: Option<&Entry>, item: &Pending, options: &Options) -> bool {
    if !options.include_existing && protected(entry, item.row.published) {
        return false;
    }
    entry.is_none_or(|e| !e.hidden && !e.takes.iter().chain(&e.trash).any(|t| t.id == item.take_id))
}

/// Commit only complete shards. If the disk fills, an incomplete shard stays
/// unchanged and the same content-addressed WAVs can be reused on retry.
pub(super) fn apply_pending(
    root: &Path,
    project: &mut catalog::Project,
    pending: &[Pending],
    pack: &str,
    stats: &mut Stats,
) -> Result<()> {
    let created = now();
    let mut shards = BTreeMap::<&str, Vec<&Pending>>::new();
    for item in pending {
        shards.entry(&item.row.id[..2]).or_default().push(item);
    }
    for (key, items) in shards {
        let mut next: catalog::Project = project
            .range(key.to_owned()..)
            .take_while(|(id, _)| id.starts_with(key))
            .map(|(id, e)| (id.clone(), e.clone()))
            .collect();
        let mut selected = 0;
        for &item in &items {
            let row = &item.row;
            let bytes = voice_live::bounded(&item.ready, u64::from(row.samples) * 2 + 44)?;
            ensure!(
                blake3::hash(&bytes).to_hex().as_str()[..32] == item.take_id,
                "Изменился WAV {}",
                item.ready.display()
            );
            let index = voice_live::bounded(&item.index, 2 << 20)?;
            let route: voice_live::Route = serde_json::from_slice(&index)?;
            route.check()?;
            ensure!(route.id == row.id && route.samples == row.samples && route.take.is_none());
            put(
                &root.join("opuscatalog").join(format!("{}.json", row.id)),
                &index,
            )?;
            for raw in [false, true] {
                put(&take_path(root, &row.id, &item.take_id, raw), &bytes)?;
            }
            let entry = next.entry(row.id.clone()).or_insert_with(|| Entry {
                draft: row.draft.clone(),
                ..Default::default()
            });
            if !protected(Some(entry), row.published) {
                entry.selected = Some(item.take_id.clone());
                selected += 1;
            }
            entry.takes.push(Take {
                imported: Some(Imported {
                    pack: pack.to_owned(),
                    archive: row.archive.clone(),
                    selector: row.selector.clone(),
                    stream: row.stream.clone(),
                    at: created,
                }),
                montage: None,
                profile: None,
                delivery: None,
                series: None,
                id: item.take_id.clone(),
                source: format!("Импорт · {pack}"),
                draft: row.draft.clone(),
                metrics: item.metrics.clone(),
                created,
                raw_ms: u64::from(row.samples) / 48,
                ratio: 1.,
                gain: 0.,
                offset: 0,
                transcript: None,
                similarity: None,
                reference: String::new(),
            });
        }
        catalog::save_shard(root, &next, key)?;
        project.extend(next);
        stats.imported += items.len();
        stats.selected += selected;
    }
    Ok(())
}
