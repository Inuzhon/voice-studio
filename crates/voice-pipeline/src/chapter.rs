use crate::{Cast, CastRequest};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use voice_core::audio::Settings;
use voice_project::{
    catalog::{Catalog, Draft, Project},
    team::revision,
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChapterRequest {
    pub chapter: u8,
    pub limit: usize,
    pub inferred: bool,
    pub emotion: bool,
    pub actor: String,
    pub reference: String,
    pub casting: CastRequest,
    pub settings: Settings,
}

pub struct PlannedLine {
    pub id: String,
    pub wave: String,
    pub actor: String,
    pub draft: Draft,
}

pub struct ChapterPlan {
    pub request: ChapterRequest,
    pub lines: Vec<PlannedLine>,
    pub digest: String,
}

impl ChapterPlan {
    /// The same filter drives preview and execution. Do not silently substitute
    /// another line when a collaborator records or edits one in the meantime.
    pub fn build(
        mut request: ChapterRequest,
        catalog: &Catalog,
        project: &Project,
        published: impl Fn(&str) -> bool,
    ) -> Result<Self> {
        request.casting.check()?;
        ensure!(
            (1..=5).contains(&request.chapter) && (1..=1000).contains(&request.limit),
            "Проверь главу и число реплик"
        );
        request.actor = request.actor.trim().to_owned();
        ensure!(
            request.actor.len() <= 200
                && request.reference.len() <= 128
                && !request.reference.is_empty(),
            "Проверь роль и образец"
        );
        ensure!(
            request.reference == "original" || !request.actor.is_empty(),
            "Общий образец можно назначить только одной роли"
        );
        ensure!(
            request.settings.gain.abs() <= 24. && request.settings.offset < 600_000,
            "Проверь громкость или сдвиг"
        );
        let mut hash = blake3::Hasher::new();
        hash.update(&serde_json::to_vec(&request)?);
        let mut lines = Vec::new();
        for &idx in &catalog.story.order {
            let row = &catalog.rows[idx];
            if !row
                .story
                .is_some_and(|p| p.chapter == request.chapter && (request.inferred || !p.inferred))
                || row.status != "single"
                || row.samples <= request.settings.offset * 48
                || published(&row.id)
            {
                continue;
            }
            let entry = project.get(&row.id);
            if entry.is_some_and(|e| !e.takes.is_empty() || e.selected.is_some()) {
                continue;
            }
            let draft = entry
                .map(|e| e.draft.clone())
                .unwrap_or_else(|| Draft::new(row));
            let actor = if draft.actor.trim().is_empty() {
                row.hint.trim()
            } else {
                draft.actor.trim()
            };
            if draft.text.trim().is_empty() || (!request.actor.is_empty() && actor != request.actor)
            {
                continue;
            }
            draft.check()?;
            hash.update(row.id.as_bytes());
            hash.update(revision(&draft).as_bytes());
            lines.push(PlannedLine {
                id: row.id.clone(),
                wave: row.wave.clone(),
                actor: actor.to_owned(),
                draft,
            });
            if lines.len() == request.limit {
                break;
            }
        }
        Ok(Self {
            request,
            lines,
            digest: hash.finalize().to_hex().to_string(),
        })
    }

    pub fn preview(&self) -> Value {
        let count = self.lines.len();
        let preview:Vec<_>=self.lines.iter().take(5).map(|l|json!({
            "wave":l.wave,"actor":l.actor,"text":l.draft.text.chars().take(160).collect::<String>()
        })).collect();
        json!({"count":count,"preview":preview,"digest":self.digest,
            "variants":count*self.request.casting.engines.len()*usize::from(self.request.casting.rounds)})
    }

    pub fn current(&self, line: &PlannedLine, project: &Project) -> bool {
        project.get(&line.id).is_none_or(|e| {
            e.takes.is_empty()
                && e.selected.is_none()
                && revision(&e.draft) == revision(&line.draft)
        })
    }

    pub fn cast(&self, line: &PlannedLine, mood: Option<(&str, f64)>) -> Cast {
        let mut draft = line.draft.clone();
        if self.request.emotion
            && draft.zonos_style.trim().is_empty()
            && let Some((tag, confidence)) = mood
            && confidence >= 0.60
            && matches!(tag, "angry" | "happy" | "sad" | "fearful" | "surprised")
        {
            draft.zonos_style = tag.to_owned();
        }
        Cast {
            draft,
            request: self.request.casting.clone(),
            reference: self.request.reference.clone(),
            settings: self.request.settings,
        }
    }
}
