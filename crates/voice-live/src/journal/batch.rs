use super::*;
use std::sync::Arc;
use voice_project::catalog::Line;

pub(super) fn ids(v: &Value) -> Result<Vec<&str>> {
    let Some(list) = v.get("ids") else {
        let id = arg(v, "id")?;
        ensure!(hex(id, 24), "Неверный ID реплики");
        return Ok(vec![id]);
    };
    let list = list.as_array().context("Нужен список реплик")?;
    ensure!(
        v.get("id").is_none() && (1..=1000).contains(&list.len()),
        "Выбери от 1 до 1000 реплик"
    );
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for value in list {
        let id = value
            .as_str()
            .filter(|s| hex(s, 24))
            .context("Неверный ID реплики")?;
        if seen.insert(id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

pub(super) fn recognizable(row: &Line) -> bool {
    row.ambient.is_some()
        && row.original_text.get().is_none()
        && row.en.trim().is_empty()
        && row.ru.trim().is_empty()
}

/// One reservation per job. Dropping a cancelled or rejected task frees
/// the same lines as a normal completion, even before the worker starts.
pub struct Originals {
    ids: Vec<String>,
    cache: Arc<Mutex<Cache>>,
}

impl Originals {
    pub fn reserve(st: &impl Host, author: &Author, v: &Value) -> Result<Self> {
        ensure!(author.editor(), "Распознавание доступно редакторам");
        let ids = ids(v)?;
        let cache = st.heard().lock().unwrap().journal.clone();
        let mut c = cache.lock().unwrap();
        c.refresh(&st.root().join("live"))?;
        let hidden = st.heard().lock().unwrap().hidden.clone();
        let ids: Vec<_> = ids
            .into_iter()
            .filter(|id| {
                c.journal.merged.all.rows.contains_key(*id)
                    && !hidden.contains(*id)
                    && !c.recognizing.contains(*id)
                    && st.catalog().get(id).is_ok_and(recognizable)
            })
            .map(str::to_owned)
            .collect();
        if !ids.is_empty() {
            c.recognizing.extend(ids.iter().cloned());
            c.generation += 1;
        }
        drop(c);
        Ok(Self { ids, cache })
    }

    pub fn ids(&self) -> &[String] {
        &self.ids
    }
}

impl Drop for Originals {
    fn drop(&mut self) {
        if self.ids.is_empty() {
            return;
        }
        let mut c = self.cache.lock().unwrap();
        for id in &self.ids {
            c.recognizing.remove(id);
        }
        c.generation += 1;
    }
}
