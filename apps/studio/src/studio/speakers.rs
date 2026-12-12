//! Local identification jobs share the Studio queue. No analysis runs on the game thread.
use super::*;
use crate::{arg, team};
use voice_project::profiles::gallery::Print;

impl Studio {
    pub fn index_cached(&self) -> Result<()> {
        let root = &self.config.root;
        let mut records = Vec::new();
        let clips = root.join("clips");
        if !clips.try_exists()? {
            println!("В студии пока нет извлечённых оригиналов");
            return Ok(());
        }
        for dir in std::fs::read_dir(clips)? {
            let dir = dir?;
            let id = dir.file_name().to_string_lossy().into_owned();
            if self.catalog.get(&id).is_ok_and(|r| r.status == "single")
                && let Ok(print) = Print::cached(root, &dir.path().join("original.wav"))
            {
                records.push((id, print));
            }
        }
        println!("Готовых слепков оригиналов: {}", records.len());
        let project = self.project.lock().unwrap();
        let mut gallery = self.speakers.lock().unwrap();
        gallery.save(root, records)?;
        let view = gallery.view(&project);
        println!(
            "Голосов: {} · эталонов: {} · назначено: {} · предположений: {} · не определено: {}",
            view.names.len(),
            view.names.values().map(|v| v.examples).sum::<usize>(),
            view.names.values().map(|v| v.assigned).sum::<usize>(),
            view.names.values().map(|v| v.guessed).sum::<usize>(),
            view.labels.values().filter(|l| l.name.is_empty()).count()
        );
        Ok(())
    }
    pub fn gallery(&self, v: &Value) -> Result<Value> {
        let id = v["id"].as_str().unwrap_or("");
        let p = self.project.lock().unwrap();
        let gallery = self.speakers.lock().unwrap().view(&p);
        let reference = p.get(id).is_some_and(|e| e.voice_reference);
        drop(p);
        Ok(json!({
            "voices":gallery.names,"speaker":gallery.labels.get(id),
            "reference":reference,
            "cast":crate::story_cast::roster(self,&gallery)?,
            "analyzed":gallery.labels.values().filter(|l|l.active_ms.is_some()).count()
        }))
    }

    pub fn set_voice_reference(&self, id: &str, v: &Value, author: &team::Author) -> Result<Value> {
        let enable = v["enabled"].as_bool().context("Укажи состояние эталона")?;
        let base = arg(v, "base")?;
        let check = |entry: &Entry| -> Result<()> {
            ensure!(
                team::revision(&entry.draft) == base,
                "Реплика изменилась. Открой её заново"
            );
            ensure!(
                !entry.draft.actor.trim().is_empty(),
                "Сначала назначь персонажа"
            );
            Ok(())
        };
        check(
            self.project
                .lock()
                .unwrap()
                .get(id)
                .context("Сначала назначь персонажа")?,
        )?;
        if enable {
            let row = self.catalog.get(id)?;
            ensure!(
                row.status == "single" && (48000..=1440000).contains(&row.samples),
                "Нужен оригинал от 1 до 30 секунд"
            );
            let print = Print::read(&self.config.root, &self.original(id)?)?;
            let mut gallery = self.speakers.lock().unwrap();
            gallery.save(&self.config.root, vec![(id.into(), print)])?;
            ensure!(
                gallery.duration(id).unwrap_or_default() >= 1000,
                "Для эталона нужна хотя бы секунда активной речи"
            );
        }
        self.update(id, |entry| {
            check(entry)?;
            if entry.voice_reference != enable {
                entry.voice_reference = enable;
                team::annotate(
                    entry,
                    author,
                    "voiceReference",
                    if enable {
                        "Добавлен эталон"
                    } else {
                        "Убран эталон"
                    },
                    "",
                );
            }
            Ok(())
        })?;
        self.gallery(v)
    }

    pub fn scan_voices(&self, v: &Value) -> Result<Value> {
        let mut ids: Vec<String> = serde_json::from_value(v["ids"].clone())?;
        ensure!(
            (1..=70).contains(&ids.len()),
            "Выбери от 1 до 70 оригиналов"
        );
        ids.sort();
        ids.dedup();
        let mut eligible = Vec::new();
        for id in ids {
            let row = self.catalog.get(&id)?;
            if row.status == "single" && (12000..=1440000).contains(&row.samples) {
                eligible.push(id);
            }
        }
        let ids = eligible;
        ensure!(
            !ids.is_empty(),
            "Нужны одиночные оригиналы от 0,25 до 30 секунд"
        );
        let title = format!("Определение голосов · {}", ids.len());
        Ok(json!(self.enqueue("", title, Action::Identify(ids))?))
    }

    pub(super) fn identify(
        &self,
        key: &str,
        ids: Vec<String>,
        progress: &dyn Fn(&str),
    ) -> Result<(String, PathBuf)> {
        let root = &self.config.root;
        let mut records = Vec::new();
        let mut processed = 0;
        let mut error = None;
        for (i, id) in ids.iter().enumerate() {
            if self.stopping(key) {
                break;
            }
            progress(&format!("Сравниваю оригиналы · {} из {}", i + 1, ids.len()));
            match self.original(id).and_then(|path| Print::read(root, &path)) {
                Ok(print) => {
                    records.push((id.clone(), print));
                    processed += 1;
                }
                Err(e) => {
                    error = Some(e);
                }
            }
        }
        if processed == 0
            && let Some(err) = error
        {
            return Err(err);
        }
        self.speakers.lock().unwrap().save(root, records)?;
        let p = self.project.lock().unwrap();
        let view = self.speakers.lock().unwrap().view(&p);
        let found = ids
            .iter()
            .filter(|id| view.labels.get(*id).is_some_and(|l| l.source == "guess"))
            .count();
        Ok((
            format!(
                "Обработано {processed} из {} · предположений {found}",
                ids.len()
            ),
            root.clone(),
        ))
    }
}
