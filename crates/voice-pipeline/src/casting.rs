use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use voice_analysis::{delivery, similarity};
use voice_core::audio::{self, Settings};
use voice_project::{
    catalog::{Draft, Take},
    profiles,
};
use voice_speech::asr;

pub fn id() -> String {
    format!("{:032x}", rand::random::<u128>())
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn new_take(
    id: String,
    source: String,
    draft: Draft,
    reference: String,
    result: audio::ResultAudio,
    offset: u32,
) -> Take {
    Take {
        imported: None,
        id,
        source,
        draft,
        reference,
        metrics: result.metrics,
        created: now(),
        raw_ms: result.raw_ms,
        ratio: result.ratio,
        gain: result.gain,
        offset,
        transcript: None,
        similarity: None,
        delivery: None,
        profile: None,
        montage: None,
        series: None,
    }
}
#[derive(Clone, Deserialize, Serialize)]
pub struct CastRequest {
    pub engines: Vec<String>,
    pub rounds: u8,
    /// Zero means try all requested variants.
    pub target: f64,
    pub voice_min: f64,
}
impl CastRequest {
    pub fn check(&self) -> Result<()> {
        ensure!(
            (1..=3).contains(&self.engines.len())
                && self.engines.iter().all(|e| voice_engine::is_local(e))
                && self
                    .engines
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == self.engines.len(),
            "Выбери от одной до трёх разных моделей"
        );
        ensure!(
            (1..=6).contains(&self.rounds)
                && (0.0..=100.0).contains(&self.target)
                && (0.0..=100.0).contains(&self.voice_min),
            "Проверь число проб и порог"
        );
        Ok(())
    }
}
#[derive(Clone)]
pub struct Cast {
    pub request: CastRequest,
    pub draft: Draft,
    pub settings: Settings,
    pub reference: String,
}
fn next_seed(style: &str, round: u8) -> String {
    if round == 0 {
        return style.to_owned();
    }
    let mut parts: Vec<String> = style
        .split([',', ';', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let mut seed = 1;
    parts.retain(|p| {
        if let Some(Ok(s)) = p
            .to_lowercase()
            .strip_prefix("seed=")
            .map(|v| v.parse::<i32>())
        {
            seed = s;
            false
        } else {
            true
        }
    });
    let updated = seed.wrapping_add(round as i32) & i32::MAX;
    parts.push(format!("seed={updated}"));
    parts.join(", ")
}
pub fn assess(
    root: &Path,
    wav: &Path,
    ready: &Path,
    take: &mut Take,
    progress: &dyn Fn(&str),
) -> String {
    progress("Проверяю слова через GigaAM v4");
    let mut message = "Дубль готов".to_string();
    match asr::transcribe(&root.join("gigaam"), ready, &take.draft.text) {
        Ok(t) => take.transcript = Some(t),
        Err(e) => message.push_str(&format!(" · без проверки слов · {e:#}")),
    }
    progress("Сравниваю голоса");
    match similarity::compare(root, wav, ready) {
        Ok(s) => {
            message.push_str(&format!(" · сходство {:.1}%", s.percent()));
            take.similarity = Some(s);
        }
        Err(e) => message.push_str(&format!(" · без оценки тембра · {e:#}")),
    }
    if take.reference.starts_with("profile:") {
        match profiles::assess(root, &take.reference, ready) {
            Ok(p) => take.profile = Some(p),
            Err(e) => message.push_str(&format!(" · профиль не оценён · {e:#}")),
        }
    }
    progress("Сопоставляю темп и интонацию");
    match delivery::compare(wav, ready) {
        Ok(d) => take.delivery = Some(d),
        Err(e) => message.push_str(&format!(" · без оценки подачи · {e:#}")),
    }
    message
}

pub struct Session<'a> {
    pub root: &'a Path,
    pub original: &'a Path,
    pub folder: &'a Path,
    pub sample: Option<&'a Path>,
}

#[derive(Serialize)]
pub struct Outcome {
    pub winner: String,
    pub summary: String,
    pub review: bool,
    pub completed: usize,
}

impl Session<'_> {
    pub fn cast(
        &self,
        key: &str,
        cast: Cast,
        stop: impl Fn() -> bool,
        mut save: impl FnMut(&Take) -> Result<()>,
        progress: &dyn Fn(&str),
    ) -> Result<Outcome> {
        cast.request.check()?;
        cast.draft.check()?;
        ensure!(!cast.draft.text.trim().is_empty(), "Укажи текст реплики");
        let original = self.original;
        let sample = self.sample;
        let request = cast.request;
        let total = request.rounds as usize * request.engines.len();
        let mut best: Option<(bool, bool, f64, String)> = None;
        let mut errors = Vec::new();
        let mut completed = 0;
        let mut passed = false;
        let mut stopped = false;
        'rounds: for round in 0..request.rounds {
            for engine in &request.engines {
                if stop() {
                    stopped = true;
                    break 'rounds;
                }
                let num = completed + errors.len() + 1;
                let show = |s: &str| progress(&format!("Проба {num}/{total} · {engine} · {s}"));
                let mut run = || -> Result<Take> {
                    ensure!(
                        fs2::available_space(self.root)? > 100_000_000,
                        "Недостаточно места"
                    );
                    let mut draft = cast.draft.clone();
                    draft.zonos_style = next_seed(
                        &draft.zonos_style,
                        if engine == "ZONOS3-Mini" { round } else { 0 },
                    );
                    let renderer = voice_engine::Engine::new(engine, None)?;
                    let style = renderer.style(&draft.style, &draft.zonos_style);
                    let uid = id();
                    let dir = self.folder.join(&uid);
                    fs::create_dir(&dir)?;
                    let raw = dir.join("raw.wav");
                    show("Синтез речи");
                    let default_voice = voice_engine::qwen::is_qwen(engine) && sample.is_none();
                    renderer.render(
                        self.root,
                        &draft.text,
                        style,
                        if default_voice {
                            Some(original)
                        } else {
                            sample
                        },
                        &raw,
                    )?;
                    show("Подгоняю длительность");
                    let result = audio::align(&dir, &raw, original, cast.settings)?;
                    let mut take = new_take(
                        uid,
                        engine.clone(),
                        draft,
                        if default_voice {
                            "original".to_owned()
                        } else {
                            cast.reference.clone()
                        },
                        result,
                        cast.settings.offset,
                    );
                    take.series = Some(key.to_owned());
                    assess(
                        self.root,
                        original,
                        &dir.join("ready.wav"),
                        &mut take,
                        &show,
                    );
                    save(&take)?;
                    Ok(take)
                };
                match run() {
                    Ok(t) => {
                        completed += 1;
                        let exact = t.transcript.as_ref().is_some_and(|s| s.exact);
                        let rank = voice_project::ranking::rank(&t);
                        let voice = if cast.reference.starts_with("profile:") {
                            t.profile.as_ref().map(|p| p.percent)
                        } else {
                            t.similarity.as_ref().map(|s| s.percent())
                        };
                        let meets = exact
                            && voice.is_some_and(|v| v >= request.voice_min)
                            && t.delivery.is_some();
                        let candidate = (meets, exact, rank, t.id);
                        if best
                            .as_ref()
                            .is_none_or(|b| (meets, exact, rank) > (b.0, b.1, b.2))
                        {
                            best = Some(candidate)
                        }
                        if request.target > 0. && rank >= request.target && meets {
                            passed = true
                        }
                    }
                    Err(e) => errors.push(format!("{engine} · {e:#}")),
                }
            }
            if passed {
                break;
            }
        }
        let Some((ok, _, points, winner)) = best else {
            bail!(
                "{}",
                errors.first().map_or("Кастинг остановлен", String::as_str)
            )
        };
        let mut summary = format!("Дублей {completed} · лучший {points:.1} из 100");
        if stopped {
            summary.push_str(" · остановлено")
        } else if passed {
            summary.push_str(" · цель достигнута")
        } else if !ok || request.target > 0. {
            summary.push_str(" · нужна проверка")
        }
        if let Some(err) = errors.first() {
            summary.push_str(&format!(" · ошибок {} · {err}", errors.len()));
        }
        Ok(Outcome {
            summary: summary.chars().take(900).collect(),
            winner,
            completed,
            review: stopped || !ok || (request.target > 0. && !passed),
        })
    }
}
#[test]
fn casting_seeds() {
    assert_eq!(next_seed("seed=7, радость", 2), "радость, seed=9");
    assert_eq!(next_seed("", 1), "seed=2");
    assert_eq!(next_seed("seed=2147483647", 1), "seed=0");
}
