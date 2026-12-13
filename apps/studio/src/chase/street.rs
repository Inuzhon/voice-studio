//! Offline WeSpeaker survey. Keep one AWC in memory and one PCM clip on disk
//! per worker. No publication or provider calls are made here.
use super::*;
use serde_json::json;
use std::collections::HashSet;
use voice_analysis::similarity;

/// Reuse the exact selection of a registered voice. Never submit samples
/// to the provider when rebuilding the local comparison gallery.
pub(super) fn center(cfg: &Config, dir: &Path) -> Result<()> {
    let selection: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("selection.json"))?)?;
    let source = selection["source"].as_str().context("Нет банка")?;
    let rows = selection["rows"].as_array().context("Нет записей")?;
    ensure!((7..=96).contains(&rows.len()));
    let mut center = vec![0f64; 256];
    let mut ids = HashSet::new();
    for row in rows {
        let id = row["id"].as_str().context("Нет реплики")?;
        ensure!(voice_live::hex(id, 24) && ids.insert(id));
        let ext = if dispatch(source) {
            ".radio.wav"
        } else {
            ".wav"
        };
        let (v, _, _) =
            similarity::cached_embedding(&cfg.root, &dir.join(format!("wav/{id}{ext}")))?;
        let len = v.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>().sqrt();
        ensure!(v.len() == center.len() && len.is_finite() && len > 0.);
        for (sum, x) in center.iter_mut().zip(v) {
            *sum += f64::from(x) / len;
        }
    }
    let norm = center.iter().map(|x| x * x).sum::<f64>().sqrt();
    ensure!(norm > 0.);
    for item in &mut center {
        *item /= norm;
    }
    let data = json!({"source":source,"hash":selection["hash"],"encoder":similarity::ENCODER,"center":center,"count":ids.len()});
    voice_live::atomic(&dir.join("center.json"), &serde_json::to_vec(&data)?, true)
}

pub(super) fn scan(cfg: &Config, dir: &Path, shard: usize, total: usize) -> Result<()> {
    ensure!(shard < total && total <= 4);
    let mut entries = BufReader::new(File::open(dir.join("subset.tsv"))?).lines();
    ensure!(entries.next().context("Карта пуста")?? == MAP);
    let mut reader = Reader::new(cfg)?;
    let temp = tempfile::tempdir_in(dir)?;
    let path = temp.path().join("speech.wav");
    let dest = dir.join("speakers");
    fs::create_dir_all(&dest)?;
    let mut keys = HashSet::new();
    let mut count = 0;
    let mut seen = HashSet::new();
    let mut failures = 0;
    for s in entries {
        let s = s?;
        let row = Entry::parse(&s)?;
        ensure!(
            row.bank == "0xdba16ef85233fb29"
                && seen.insert(row.id.to_owned())
                && seen.len() <= 10000,
            "Проверь карту прохожих"
        );
        if !(24000..=576000).contains(&row.samples) {
            continue;
        }
        let group = u64::from_str_radix(&row.container[2..], 16)?;
        if group as usize % total != shard {
            continue;
        }
        let file = dest.join(format!("{}.json", row.id));
        if file.try_exists()? {
            let item: serde_json::Value = serde_json::from_slice(&fs::read(&file)?)?;
            ensure!(
                item["id"] == row.id
                    && item["container"] == row.container
                    && item["encoder"] == similarity::ENCODER
            );
            continue;
        }
        let pcm = reader.pcm(&row)?;
        let levels = audio::measure(&pcm);
        if similarity::active(&pcm).is_err() {
            failures += 1;
            continue;
        }
        audio::write(&path, &pcm)?;
        let (vector, ms, hash) = similarity::embedding(&cfg.root, &path)?;
        let value = json!({"id":row.id,"container":row.container,"ms":row.samples/48,"active":ms,
            "peak":levels.peak,"rms":levels.rms,"lead":levels.lead_ms,"tail":levels.tail_ms,
            "hash":hash,"encoder":similarity::ENCODER,"vector":vector});
        voice_live::atomic(&file, &serde_json::to_vec(&value)?, false)?;
        keys.insert(group);
        count += 1;
        if count % 100 == 0 {
            println!("{count} фраз · {} контейнеров", keys.len());
        }
    }
    println!("Готово {count} · без речи {failures}");
    Ok(())
}
