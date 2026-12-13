use super::*;
use voice_live::Originals;
use voice_project::team::Author;

impl Studio {
    pub fn original_speech(&self, author: &Author, v: &Value) -> Result<Value> {
        let batch = Originals::reserve(self, author, v)?;
        let multiple = v.get("ids").is_some();
        let ids = batch.ids();
        if ids.is_empty() {
            ensure!(multiple, "Нет оригинала без текста или он уже в очереди");
            return Ok(json!({"accepted":[]}));
        }
        ensure!(
            crate::asr::installed(&self.config.root.join("gigaam")),
            "Установи GigaAM в разделе моделей"
        );
        let (line, title) = if ids.len() == 1 {
            (
                ids[0].clone(),
                format!("GigaAM · {}", self.catalog.get(&ids[0])?.hint),
            )
        } else {
            (String::new(), format!("GigaAM · оригиналы · {}", ids.len()))
        };
        let accepted = json!(ids);
        let key = self.enqueue(&line, title, Action::OriginalSpeech(batch))?;
        Ok(if multiple {
            json!({"accepted":accepted,"job":key})
        } else {
            json!(key)
        })
    }

    pub(super) fn run_originals(&self, key: &str, batch: &Originals) -> Result<(String, PathBuf)> {
        let total = batch.ids().len();
        let mut done = 0;
        let mut skipped = 0;
        let mut failed = 0;
        let mut last_error = String::new();
        let mut last_failed = "";
        let mut folder = self.config.root.join("chase");
        for (index, id) in batch.ids().iter().enumerate() {
            if self.stopping(key) {
                return Ok((
                    format!("Остановлено · распознано {done} из {total}"),
                    folder,
                ));
            }
            // A colleague can hide a line while this job waits or runs.
            if self
                .project
                .lock()
                .unwrap()
                .get(id)
                .is_some_and(|e| e.hidden)
            {
                skipped += 1;
                continue;
            }
            self.queue.progress(
                key,
                &format!("GigaAM · {} из {total} · распознано {done}", index + 1),
            );
            match crate::chase::discovery::recognize(self, id) {
                Ok((_, dir)) => {
                    done += 1;
                    if total == 1 {
                        folder = dir;
                    }
                }
                Err(err) => {
                    failed += 1;
                    last_failed = id;
                    last_error = err.to_string();
                }
            }
        }
        if done == 0 && failed > 0 {
            bail!("GigaAM · не удалось распознать {failed} · {last_failed} · {last_error}");
        }
        let mut message = format!("GigaAM · распознано {done} из {total}");
        if skipped > 0 {
            message.push_str(&format!(" · скрыто {skipped}"));
        }
        if failed > 0 {
            // Completed jobs are visible to the team. Keep local error paths private.
            message.push_str(&format!(" · ошибок {failed} · последняя в {last_failed}"));
        }
        Ok((message, folder))
    }
}
