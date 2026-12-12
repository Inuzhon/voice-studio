//! Edits always target a timeline of 48 kHz samples. Source files are immutable.
//! Preview and publish render the same recipe. Only the latter registers a new take.
use crate::{
    asr, audio,
    catalog::Draft,
    splice,
    studio::{self, Studio},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    pub edit: splice::Edit,
    #[serde(default)]
    pub note: String,
    /// Empty for transforms, otherwise "take:<id>" or "part:<id>".
    #[serde(default)]
    pub donor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recipe {
    pub base: String,
    pub steps: Vec<Step>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Montage {
    pub recipe: Recipe,
    pub reports: Vec<splice::Report>,
    pub digest: String,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Publish {
    pub recipe: Recipe,
    pub digest: String,
    pub text: String,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Fragment {
    /// Word range to use from a contextual synthesis, end exclusive.
    #[serde(default)]
    pub context: Option<[usize; 2]>,
    pub base: String,
    pub engine: String,
    pub text: String,
    pub style: String,
    pub reference: String,
    pub start: usize,
    pub end: usize,
}
fn take_path(st: &Studio, line: &str, take: &str) -> Result<PathBuf> {
    let path = st.take_path(line, take, false)?;
    ensure!(
        st.project
            .lock()
            .unwrap()
            .get(line)
            .is_some_and(|e| e.takes.iter().any(|t| t.id == take)),
        "Нет такого дубля в этой реплике"
    );
    ensure!(path.is_file(), "Недоступен WAV дубля");
    Ok(path)
}
pub fn part_path(st: &Studio, line: &str, part: &str) -> Result<PathBuf> {
    ensure!(
        part.len() == 32 && part.bytes().all(|c| c.is_ascii_hexdigit()),
        "Неверный номер фрагмента"
    );
    let dir = st.folder(line)?.join("parts").join(part);
    ensure!(
        dir.join("part.json").is_file() && dir.join("part.wav").is_file(),
        "Нет такого фрагмента"
    );
    Ok(dir.join("part.wav"))
}
fn donor(st: &Studio, line: &str, step: &Step) -> Result<Option<PathBuf>> {
    if step.edit.mode != "replace" {
        ensure!(
            matches!(step.edit.mode.as_str(), "move" | "adjust" | "mute") && step.donor.is_empty(),
            "Неизвестная операция"
        );
        return Ok(None);
    }
    let file = if let Some(id) = step.donor.strip_prefix("take:") {
        take_path(st, line, id)?
    } else if let Some(id) = step.donor.strip_prefix("part:") {
        part_path(st, line, id)?
    } else {
        bail!("Выбери фрагмент или исходный дубль")
    };
    Ok(Some(file))
}
pub fn parts(st: &Studio, line: &str) -> Result<Value> {
    let dir = st.folder(line)?.join("parts");
    let mut list = Vec::new();
    if dir.is_dir() {
        for file in fs::read_dir(dir)? {
            let path = file?.path().join("part.json");
            if path.is_file() {
                let meta: Value = serde_json::from_slice(&fs::read(path)?)?;
                list.push(meta);
            }
        }
        list.sort_by_key(|e| std::cmp::Reverse(e["created"].as_u64().unwrap_or_default()));
    }
    Ok(Value::Array(list))
}
impl Fragment {
    pub fn check(&self, st: &Studio, line: &str) -> Result<()> {
        take_path(st, line, &self.base)?;
        let samples = st.catalog.get(line)?.samples as usize;
        ensure!(
            self.start < self.end && self.end <= samples,
            "Некорректное выделение"
        );
        ensure!(
            matches!(
                self.engine.as_str(),
                "VoxCPM2" | "ZONOS3-Mini" | "Qwen3-TTS"
            ),
            "Выбери модель"
        );
        ensure!(
            !self.text.trim().is_empty() && self.text.chars().count() <= 500,
            "Нужно от 1 до 500 символов"
        );
        ensure!(
            self.style.chars().count() <= 500,
            "Слишком длинное описание"
        );
        if let Some([a, b]) = self.context {
            ensure!(
                a < b && b <= self.text.split_whitespace().count(),
                "Некорректная граница слов"
            );
        }
        if !matches!(self.reference.as_str(), "" | "base" | "original") {
            st.reference(&self.reference)?;
        }
        Ok(())
    }
    pub fn generate(
        &self,
        st: &Studio,
        line: &str,
        key: &str,
        progress: &dyn Fn(&str),
        input: Option<&Path>,
    ) -> Result<(String, PathBuf)> {
        if input.is_none() {
            self.check(st, line)?;
        }
        let root = &st.config.root;
        let sample = match self.reference.as_str() {
            "" if self.engine == "Qwen3-TTS" && input.is_none() => Some(st.original(line)?),
            "" => None,
            "original" => Some(st.original(line)?),
            "base" => Some(take_path(st, line, &self.base)?),
            s => Some(st.reference(s)?),
        };
        let dir = st.folder(line)?.join("parts");
        fs::create_dir_all(&dir)?;
        let tmp = tempfile::tempdir_in(&dir)?;
        let wav = tmp.path().join("part.wav");
        if let Some(input) = input {
            progress("Подготавливаю WAV для вставки");
            let pcm = audio::convert(input, &wav, "anull")?;
            ensure!(
                audio::measure(&pcm).peak > -50.,
                "В записи почти полная тишина"
            );
        } else {
            progress("Записываю выделенный фрагмент");
            synth(
                root,
                &self.engine,
                &self.text,
                &self.style,
                sample.as_deref(),
                &wav,
            )?;
        }
        progress("Сверяю слова фрагмента");
        let transcript = asr::transcribe(&root.join("gigaam"), &wav, &self.text).ok();
        let reader = hound::WavReader::open(&wav)?;
        let seconds = reader.duration() as f64 / reader.spec().sample_rate as f64;
        drop(reader);
        let meta = json!({"id":key,"created":studio::now(),"request":self,"seconds":seconds,"transcript":transcript});
        fs::write(tmp.path().join("part.json"), serde_json::to_vec(&meta)?)?;
        let dest = dir.join(key);
        fs::rename(tmp.path(), &dest)?;
        Ok((format!("Фрагмент готов · {seconds:.2} с"), dest))
    }
}
pub fn synth(
    root: &Path,
    engine: &str,
    text: &str,
    style: &str,
    sample: Option<&Path>,
    out: &Path,
) -> Result<()> {
    match engine {
        "VoxCPM2" => crate::vox::synth(&root.join("vox"), text, style, sample, out),
        "Qwen3-TTS" => {
            crate::night::synth(root, text, sample.context("Нужен образец голоса")?, out)
        }
        "ZONOS3-Mini" => crate::zonos::synth(&root.join("zonos"), text, style, sample, out),
        _ => bail!("Неизвестная модель"),
    }
}
impl Recipe {
    pub fn validate(&self, st: &Studio, line: &str) -> Result<PathBuf> {
        let base = take_path(st, line, &self.base)?;
        let samples = st.catalog.get(line)?.samples as usize;
        ensure!(
            (1..=64).contains(&self.steps.len()),
            "Нужно от 1 до 64 правок. При большом числе правок сохрани промежуточный дубль."
        );
        for step in &self.steps {
            ensure!(step.note.len() <= 2500, "Слишком длинная подпись");
            ensure!(
                step.edit.start < step.edit.end && step.edit.end <= samples,
                "Границы выделения за пределами реплики"
            );
            donor(st, line, step)?;
        }
        Ok(base)
    }
    pub fn render(&self, st: &Studio, line: &str, out: &Path) -> Result<Montage> {
        let mut current = self.validate(st, line)?;
        let tmp = tempfile::tempdir_in(&st.config.root)?;
        let mut reports = Vec::new();
        for (i, step) in self.steps.iter().enumerate() {
            let patch = donor(st, line, step)?;
            let workspace = tempfile::tempdir_in(tmp.path())?;
            let next = tmp.path().join(format!("{i}.wav"));
            let report = splice::render(
                workspace.path(),
                &current,
                patch.as_deref(),
                &next,
                &step.edit,
            )
            .with_context(|| format!("Правка {}", i + 1))?;
            if i > 0 {
                fs::remove_file(&current)?;
            }
            current = next;
            reports.push(report);
        }
        let pcm = audio::read(&current)?;
        ensure!(
            pcm.len() == st.catalog.get(line)?.samples as usize,
            "Изменилась длительность реплики"
        );
        let digest = blake3::hash(&fs::read(&current)?).to_hex().to_string();
        ensure!(!out.try_exists()?, "Файл результата уже существует");
        fs::rename(current, out)?;
        Ok(Montage {
            recipe: self.clone(),
            reports,
            digest,
        })
    }
}
impl Publish {
    pub fn draft(&self, st: &Studio, line: &str) -> Result<(Draft, String)> {
        let project = st.project.lock().unwrap();
        let t = project
            .get(line)
            .and_then(|e| e.takes.iter().find(|t| t.id == self.recipe.base))
            .context("Не найден исходный дубль")?;
        let mut draft = t.draft.clone();
        draft.text = self.text.trim().to_owned();
        draft.check()?;
        ensure!(!draft.text.is_empty(), "Укажи полный текст результата");
        ensure!(
            self.digest.len() == 64 && self.digest.bytes().all(|c| c.is_ascii_hexdigit()),
            "Сначала прослушай монтаж"
        );
        Ok((draft, t.reference.clone()))
    }
}
// Preview renders are serialized to bound the number of short-lived FFmpeg processes.
static PREVIEW: Mutex<()> = Mutex::new(());
pub fn preview(st: &Studio, line: &str, v: &Value) -> Result<Vec<u8>> {
    let _guard = PREVIEW.lock().unwrap_or_else(|e| e.into_inner());
    let recipe: Recipe = serde_json::from_value(v["recipe"].clone())?;
    let tmp = tempfile::tempdir_in(&st.config.root)?;
    let dest = tmp.path().join("preview.wav");
    let montage = recipe.render(st, line, &dest)?;
    let meta = serde_json::to_vec(&montage)?;
    let mut packet = (meta.len() as u32).to_le_bytes().to_vec();
    packet.extend(meta);
    packet.extend(fs::read(dest)?);
    Ok(packet)
}
#[derive(Serialize, Deserialize)]
struct Scratch {
    steps: Vec<Step>,
    index: usize,
    text: String,
    selection: [usize; 2],
}
/// Drafts are deliberately independent of the approved take and the render queue.
/// One atomic file per source take, also available after a new local server port.
pub fn draft(st: &Studio, line: &str, v: &Value) -> Result<Value> {
    draft_for(st, line, v, "owner")
}
pub fn draft_for(st: &Studio, line: &str, v: &Value, author: &str) -> Result<Value> {
    let id = v["base"].as_str().context("Укажи дубль")?;
    let dir = take_path(st, line, id)?
        .parent()
        .context("Нет папки")?
        .to_owned();
    let dest = if author == "owner" {
        dir.join("edit.json")
    } else {
        ensure!(
            author.len() == 32 && author.bytes().all(|c| c.is_ascii_hexdigit()),
            "Неверный автор"
        );
        dir.join(format!("edit-{author}.json"))
    };
    match v.get("data") {
        None => {
            if dest.try_exists()? {
                Ok(serde_json::to_value(serde_json::from_slice::<Scratch>(
                    &fs::read(dest)?,
                )?)?)
            } else {
                Ok(Value::Null)
            }
        }
        Some(data) => {
            let s: Scratch = serde_json::from_value(data.clone())?;
            ensure!(
                s.index <= s.steps.len() && s.steps.len() <= 64 && s.text.len() <= 8000,
                "Некорректный черновик"
            );
            let [a, b] = s.selection;
            ensure!(
                a < b && b <= st.catalog.get(line)?.samples as usize,
                "Проверь выделение"
            );
            if !s.steps.is_empty() {
                Recipe {
                    base: id.into(),
                    steps: s.steps.clone(),
                }
                .validate(st, line)?;
            }
            let tmp = tempfile::NamedTempFile::new_in(&dir)?;
            std::io::Write::write_all(&mut tmp.as_file(), &serde_json::to_vec(&s)?)?;
            tmp.as_file().sync_all()?;
            tmp.persist(dest)?;
            Ok(json!(true))
        }
    }
}
