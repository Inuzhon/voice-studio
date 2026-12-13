//! Offline listening sheet. Only read completed jobs, including rejected ones.
//! Compare the raw Qwen audio on all attempts to avoid selection bias.
use super::*;
use voice_analysis::{delivery, similarity};
use voice_core::audio;
use voice_speech::asr;

pub(super) fn audit(st: &Studio, dir: &Path) -> Result<()> {
    let drafts = dir.join("drafts");
    let output = drafts.join("audit");
    fs::create_dir_all(&output)?;
    let mut list = vec![];
    for file in fs::read_dir(&drafts)? {
        let path = file?.path();
        if path.extension().and_then(|s| s.to_str()) != Some("done") {
            continue;
        }
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .context("Неверное имя записи")?;
        ensure!(voice_live::hex(id, 24));
        let key: String = serde_json::from_slice(&voice_live::bounded(&path, 512)?)?;
        ensure!(voice_live::hex(&key, 64));
        let mut row: Value = serde_json::from_slice(&voice_live::bounded(
            &drafts.join(format!("{key}.json")),
            1 << 20,
        )?)?;
        ensure!(row["key"] == key && row["id"] == id);
        let source = drafts.join(format!("{key}.wav"));
        ensure!(row["source"] == blake3::hash(&voice_live::bounded(&source, 8 << 20)?).to_string());
        let line = st.catalog.get(id)?;
        let text = crate::arg(&row, "text")?;
        ensure!(Draft::new(line).text.trim() == text);
        let original = st.original(id)?;
        let hash = blake3::hash(&fs::read(&original)?);
        ensure!(
            key == blake3::hash(format!("qwen-17-v1:{id}:{hash}:{text}").as_bytes()).to_string()
        );
        let cache = output.join(format!("{key}.json"));
        let score = if cache.is_file() {
            let v: Value = serde_json::from_slice(&voice_live::bounded(&cache, 8192)?)?;
            ensure!(v["source"] == row["source"]);
            v
        } else {
            let tmp = tempfile::tempdir_in(&output)?;
            let raw = tmp.path().join("raw.wav");
            audio::convert(&source, &raw, "anull")?;
            let score = similarity::compare(&st.config.root, &original, &raw);
            let v = match score {
                Ok(s) => json!({"source":row["source"],"score":s}),
                Err(err) => {
                    eprintln!("{id} {err:#}");
                    json!({"source":row["source"],"score":null})
                }
            };
            if !v["score"].is_null() {
                save(&cache, &v)?;
            }
            v
        };
        let heard = row["before"].as_str().unwrap_or_default();
        let same = asr::words(text) == asr::words(heard);
        let word_score = delivery::word_match(text, heard);
        if let Some(expected) = row["hash"].as_str() {
            let path = drafts.join(format!("listen/{id}.wav"));
            ensure!(
                blake3::hash(&voice_live::wav(&path, line.samples)?)
                    .to_hex()
                    .as_str()
                    == expected
            );
        }
        row["raw_similarity"] = score["score"].clone();
        row["exact_raw"] = json!(same);
        row["words_raw"] = json!(word_score);
        row["label"] = json!(line.label);
        list.push(row);
    }
    ensure!(!list.is_empty(), "Нет проверенных дублей");
    list.sort_unstable_by(|a, b| a["label"].as_str().cmp(&b["label"].as_str()));
    let json = serde_json::to_string(&list)?.replace('<', "\\u003c");
    let html = include_str!("draft-listen.html").replace("__ROWS__", &json);
    voice_live::atomic(&drafts.join("listen.html"), html.as_bytes(), true)?;
    save(&drafts.join("report.json"), &list)?;
    println!(
        "Проверено {}, точный текст {}, прошли все проверки {}",
        list.len(),
        list.iter().filter(|v| v["exact_raw"] == true).count(),
        list.iter().filter(|v| v["ok"] == true).count()
    );
    Ok(())
}
