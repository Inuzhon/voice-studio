use super::*;
use voice_pipeline::{ChapterPlan, ChapterRequest};

impl Studio {
    pub fn chapter(&self, v: &Value, digest: Option<&str>) -> Result<Value> {
        let request: ChapterRequest = serde_json::from_value(v["request"].clone())?;
        let plan = {
            let library = self.library.lock().unwrap();
            let project = self.project.lock().unwrap();
            ChapterPlan::build(request, &self.catalog, &project, |id| {
                library.lines.contains_key(id)
            })?
        };
        let Some(expected) = digest else {
            return Ok(plan.preview());
        };
        ensure!(
            plan.digest == expected,
            "Список или настройки изменились. Обнови предпросмотр"
        );
        ensure!(!plan.lines.is_empty(), "Нет подходящих реплик");
        if plan.request.reference != "original" {
            self.reference(&plan.request.reference)?;
        }
        let models = voice_engine::status(&self.config.root);
        for engine in &plan.request.casting.engines {
            ensure!(
                models
                    .get(engine.as_str())
                    .is_some_and(|s| s.starts_with("OK")),
                "Модель {engine} недоступна"
            );
        }
        let title = format!(
            "Глава {} · реплик в серии {}",
            plan.request.chapter,
            plan.lines.len()
        );
        Ok(json!(self.enqueue(
            "",
            title,
            Action::Chapter(Box::new(plan))
        )?))
    }

    pub(super) fn run_chapter(
        &self,
        key: &str,
        plan: ChapterPlan,
        progress: &dyn Fn(&str),
    ) -> Result<(String, PathBuf)> {
        let output = self.config.root.join("chapter-runs").join(key);
        fs::create_dir_all(&output)?;
        let mut report = fs::File::create_new(output.join("results.jsonl"))?;
        let mut completed = 0;
        let mut review = 0;
        let mut skipped = 0;
        let mut failed = 0;
        let mut first_error = None;
        let total = plan.lines.len();
        let detect = plan.request.emotion
            && plan
                .request
                .casting
                .engines
                .iter()
                .any(|e| e == "ZONOS3-Mini");
        for (i, line) in plan.lines.iter().enumerate() {
            if self.stopping(key) {
                break;
            }
            let show = |s: &str| progress(&format!("{} из {} · {} · {s}", i + 1, total, line.wave));
            let mut item = json!({"id":line.id,"wave":line.wave,"actor":line.actor});
            if self.library.lock().unwrap().lines.contains_key(&line.id)
                || !plan.current(line, &self.project.lock().unwrap())
            {
                skipped += 1;
                item["skipped"] = json!("Реплика изменилась или уже записана");
            } else {
                let result = (|| -> Result<voice_pipeline::Outcome> {
                    let scores = if detect && line.draft.zonos_style.trim().is_empty() {
                        show("Определяю эмоцию");
                        Some(crate::emotion::detect(self, &self.original(&line.id)?)?)
                    } else {
                        None
                    };
                    let mood = scores
                        .as_ref()
                        .map(voice_analysis::emotion::top)
                        .transpose()?;
                    item["emotion"] = json!(mood);
                    let mut outcome = self.cast(&line.id, key, plan.cast(line, mood), &show)?;
                    if line.replace.is_some() && !outcome.review {
                        let library = self.library.lock().unwrap();
                        let mut replaced = false;
                        if !library.lines.contains_key(&line.id) && !self.stopping(key) {
                            self.update(&line.id, |entry| {
                                replaced = plan.select_winner(line, entry, key, &outcome);
                                Ok(())
                            })?;
                        }
                        item["replaced"] = json!(replaced);
                        if !replaced {
                            outcome.review = true;
                            outcome
                                .summary
                                .push_str(" · выбор изменился, проверь вручную");
                        }
                    }
                    Ok(outcome)
                })();
                match result {
                    Ok(outcome) => {
                        completed += 1;
                        review += usize::from(outcome.review);
                        item["result"] = json!(outcome);
                    }
                    Err(e) => {
                        failed += 1;
                        first_error.get_or_insert_with(|| e.to_string());
                        item["error"] = json!(format!("{e:#}"));
                    }
                }
            }
            use std::io::Write;
            serde_json::to_writer(&mut report, &item)?;
            writeln!(report)?;
            report.flush()?;
        }
        let mut summary = format!(
            "Записано {completed} из {total} · на проверку {review} · пропущено {skipped} · ошибок {failed}"
        );
        if self.stopping(key) {
            summary.push_str(" · остановлено")
        } else if completed == 0
            && let Some(error) = first_error
        {
            if let Some(job) = self.jobs.lock().unwrap().iter_mut().find(|j| j.key == key) {
                job.path = Some(output);
            }
            bail!("{summary} · {error}");
        }
        Ok((summary, output))
    }
}
