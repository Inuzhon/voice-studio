//! Resolve Studio-specific sources (original lines, takes and imported voices).
use crate::studio::Studio;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use voice_project::profiles::{self, Match, Sample, Source, public_sample, valid_id};

fn source_path(st: &Studio, source: &Source) -> Result<PathBuf> {
    if !source.voice.is_empty() {
        ensure!(
            valid_id(&source.voice) && source.take.is_empty() && source.id.is_empty(),
            "Неверный образец из библиотеки"
        );
        return st.reference(&source.voice);
    }
    let row = st.catalog.get(&source.id)?;
    row.clip()?;
    ensure!(row.samples <= 1_440_000, "Нужен образец до 30 секунд");
    if source.take.is_empty() {
        return st.original(&source.id);
    }
    ensure!(
        st.project
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&source.id)
            .is_some_and(|e| e.takes.iter().any(|t| t.id == source.take)),
        "Нет такого дубля в проекте"
    );
    st.take_path(&source.id, &source.take, false)
}

fn collect(st: &Studio, source: Source) -> Result<Sample> {
    ensure!(
        source.note.chars().count() <= 96,
        "Сократи пометку образца до 96 символов"
    );
    let path = source_path(st, &source)?;
    let (label, line) = if !source.voice.is_empty() {
        let voice = st
            .voices()?
            .into_iter()
            .find(|v| v["id"] == source.voice)
            .context("Нет образца в библиотеке")?;
        (
            voice["name"].as_str().unwrap_or("Голос").into(),
            voice["line"].as_str().unwrap_or("").into(),
        )
    } else {
        let row = st.catalog.get(&source.id)?;
        let kind = if source.take.is_empty() {
            "Оригинал"
        } else {
            "Дубль"
        };
        (format!("{kind} · {}", row.wave), source.id.clone())
    };
    profiles::sample(&st.config.root, &path, source, label, line)
}

pub fn reference(st: &Studio, id: &str) -> Result<PathBuf> {
    profiles::reference(&st.config.root, id, |source| source_path(st, source))
}

pub fn assess(st: &Studio, voice: &str, wav: &Path) -> Result<Match> {
    profiles::assess(&st.config.root, voice, wav)
}

pub fn api(st: &Studio, v: &Value) -> Result<Value> {
    match v["action"].as_str().unwrap_or("list") {
        "list" => profiles::list(&st.config.root),
        "page" => {
            let ids = v["ids"].as_array().context("Укажи реплики страницы")?;
            ensure!(ids.len() <= 100, "Слишком много реплик");
            let project = st.project.lock().unwrap_or_else(|e| e.into_inner());
            let mut list = Vec::new();
            for id in ids.iter().filter_map(Value::as_str) {
                let Some(entry) = project.get(id) else {
                    continue;
                };
                let row = st.catalog.get(id)?;
                for (i, take) in entry.takes.iter().enumerate() {
                    list.push(json!({"id":id,"take":take.id,"name":format!("Дубль {} · {} · {}",i+1,take.source,row.wave),
                        "text":take.draft.text.chars().take(120).collect::<String>()}));
                }
            }
            Ok(Value::Array(list))
        }
        "prepare" => Ok(public_sample(&collect(
            st,
            serde_json::from_value(v["source"].clone())?,
        )?)),
        "save" => profiles::save(
            &st.config.root,
            serde_json::from_value(v.clone())?,
            |source| collect(st, source),
        ),
        "compare" => {
            let source: Source = serde_json::from_value(v["source"].clone())?;
            let key = v["id"].as_str().context("Выбери профиль")?;
            ensure!(valid_id(key), "Неверный профиль");
            Ok(json!(assess(
                st,
                &format!("profile:{key}"),
                &source_path(st, &source)?
            )?))
        }
        _ => bail!("Неизвестное действие с профилем"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio;
    use std::fs;
    use voice_analysis::similarity::{DIMENSIONS, ENCODER};

    #[test]
    fn profile_edits_preserve_queued_references_and_reject_duplicates() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let index = root.join("voices.tsv");
        fs::write(
            &index,
            concat!(
                "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k\n",
                "single\tdemo\t00123456\ttest\t\t\t\taudio.rpf\t\t\tpath\t1\tOpus-mono\t48000\n"
            ),
        )?;
        let st = Studio::new(crate::catalog::Config {
            root: root.into(),
            index,
            tools: voice_core::archive::Tools {
                cli: "".into(),
                game: "".into(),
                inspector: "".into(),
            },
        })?;
        let line = &st.catalog.default;
        fs::create_dir_all(st.folder(line)?)?;
        let a = st.folder(line)?.join("original.wav");
        let key = studio::id();
        fs::create_dir(root.join("voices"))?;
        let b = root.join("voices").join(format!("{key}.wav"));
        fs::write(
            root.join("voices").join(format!("{key}.json")),
            json!({"id":key,"name":"Voice","line":"test"}).to_string(),
        )?;
        for (i, path) in [&a, &b].iter().enumerate() {
            let mut wav = hound::WavWriter::create(
                path,
                hound::WavSpec {
                    channels: 1,
                    sample_rate: 48000,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                },
            )?;
            for n in 0..48000 {
                wav.write_sample(if n % 2 == 0 { 1000 + i as i16 } else { -1000 })?;
            }
            wav.finalize()?;
            let hash = blake3::hash(&fs::read(path)?).to_hex().to_string();
            let cache = root.join("fingerprints").join(ENCODER).join(&hash[..2]);
            fs::create_dir_all(&cache)?;
            let mut v = vec![0f32; DIMENSIONS];
            v[i] = 1.;
            fs::write(cache.join(format!("{hash}.json")), serde_json::to_vec(&v)?)?;
        }
        let mut request = json!({"action":"save","name":"Demo","state":"Test","emotion":"Quiet",
            "sources":[{"id":line},{"voice":key}],"pinned":0});
        let first = api(&st, &request)?;
        let id = first["id"].as_str().unwrap();
        assert_eq!(reference(&st, id)?, a);
        request["id"] = json!(id);
        request["pinned"] = json!(1);
        let second = api(&st, &request)?;
        assert_eq!(second["revision"], 2);
        assert_eq!(reference(&st, id)?, a);
        assert_eq!(reference(&st, second["id"].as_str().unwrap())?, b);
        assert_eq!(profiles::list(root)?.as_array().unwrap().len(), 1);
        assert!(api(&st, &request).is_err());
        request["id"] = json!("");
        request["sources"][1] = json!({"id":line});
        assert!(api(&st, &request).is_err());
        fs::write(&a, b"changed")?;
        assert!(reference(&st, id).is_err());
        assert!(reference(&st, "../bad").is_err());
        Ok(())
    }
}
