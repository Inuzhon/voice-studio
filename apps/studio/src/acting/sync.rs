//! Pause checks operate on an immutable snapshot. The live manifest and its WAVs
//! are never modified. Decoding and time stretching are strictly offline.
use super::{Studio, pauses, police_pack};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
};
use voice_analysis::{delivery, similarity};
use voice_core::audio;
use voice_live::{Route, Table};
use voice_speech::asr;
mod boundaries;
mod edit;
mod source;
#[cfg(test)]
mod tests;

type Span = Range<usize>;
const MS: usize = 48;
const LIMIT: usize = 100 * MS;

fn active(pcm: &[i16]) -> usize {
    pcm.chunks(20 * MS)
        .filter(|s| {
            let power = s.iter().map(|&x| i64::from(x).pow(2)).sum::<i64>();
            // -40 dBFS in PCM16
            power * 10000 > s.len() as i64 * 32768 * 32768
        })
        .map(|s| s.len())
        .sum()
}

fn lost(pcm: &[i16], gaps: &[Span]) -> usize {
    gaps.iter().map(|r| active(&pcm[r.clone()])).sum()
}

fn simulate(pcm: &[i16], gaps: &[Span]) -> Vec<i16> {
    let mut out = pcm.to_vec();
    for r in gaps {
        out[r.clone()].fill(0);
    }
    out
}

fn directory(parent: &Path, name: &str) -> Result<PathBuf> {
    let path = parent.join(name);
    if !path.try_exists()? {
        fs::create_dir(&path)?;
    }
    ensure!(
        path.canonicalize()? == parent.canonicalize()?.join(name),
        "Ссылка вместо рабочего каталога"
    );
    Ok(path)
}

pub(super) fn tight_cuts(pcm: &[i16], words: &[asr::Word]) -> (Vec<i16>, Vec<usize>) {
    boundaries::tighter(pcm, words)
}

pub(super) fn transcript(root: &Path, path: &Path) -> Result<asr::Transcript> {
    let key = blake3::hash(&voice_live::bounded(
        path,
        u64::from(voice_live::MAX_SAMPLES) * 2 + 44,
    )?);
    let cache = directory(&root.join("pause-sync"), "gigaam-v4-ctc")?.join(format!("{key}.json"));
    if let Ok(bytes) = voice_live::bounded(&cache, 1 << 20)
        && let Ok(v) = serde_json::from_slice::<asr::Transcript>(&bytes)
    {
        return Ok(v);
    }
    // Only the words and timestamps are cached. Scores are always recomputed
    // against the current script, not against the text of an earlier take.
    let result = asr::transcribe(&root.join("gigaam"), path, "")?;
    voice_live::atomic(&cache, &serde_json::to_vec(&result)?, true)?;
    Ok(result)
}

fn take(live: &Path, route: &Route) -> Result<PathBuf> {
    let hash = route.take.as_deref().context("Нет подмены")?;
    let path = live.join("takes").join(format!("{hash}.wav"));
    let data = voice_live::bounded(&path, u64::from(route.samples) * 2 + 44)?;
    ensure!(
        data.len() == route.samples as usize * 2 + 44
            && blake3::hash(&data).to_hex().as_str() == hash,
        "Изменено содержимое WAV"
    );
    Ok(path)
}

fn shortlist<'a>(
    table: &'a Table,
    live: &Path,
    stopping: &dyn Fn() -> bool,
) -> Result<Vec<(&'a Route, usize)>> {
    let mut rows = vec![];
    for route in &table.entries {
        if route.take.is_none() {
            continue;
        }
        ensure!(!stopping(), "Анализ остановлен");
        let repeats = pauses::repeats(route);
        if repeats.iter().map(|r| r.len()).sum::<usize>() < LIMIT {
            continue;
        }
        let pcm = audio::read(&take(live, route)?)?;
        ensure!(pcm.len() == route.samples as usize);
        let risk = lost(&pcm, &repeats);
        if risk >= LIMIT {
            rows.push((route, risk))
        }
    }
    rows.sort_by_key(|(_, risk)| std::cmp::Reverse(*risk));
    Ok(rows)
}

/// Optional preflight. Cache recognition of the unchanged takes and pessimistic
/// previews before a long editing run. No report or edition is published.
pub(crate) fn cache(st: &Studio) -> Result<()> {
    let root = &st.config.root;
    ensure!(
        asr::installed(&root.join("gigaam")),
        "Установи GigaAM в студии"
    );
    let dir = directory(root, "pause-sync")?;
    let live = police_pack::live_path(st)?;
    let (book, _) = Table::load(&live)?;
    let mut list = shortlist(&book, &live, &|| false)?;
    list.sort_by_key(|(r, _)| !st.catalog.get(&r.id).is_ok_and(|x| x.story.is_some()));
    let tmp = tempfile::tempdir_in(dir)?;
    let preview = tmp.path().join("preview.wav");
    let mut errors = 0;
    println!("К проверке {}", list.len());
    for (i, (route, _)) in list.iter().enumerate() {
        let path = take(&live, route)?;
        let pcm = audio::read(&path)?;
        audio::write(&preview, &simulate(&pcm, &pauses::repeats(route)))?;
        for wav in [&path, &preview] {
            if let Err(e) = transcript(root, wav) {
                if errors < 4 {
                    eprintln!("{} {e}", route.id);
                }
                errors += 1;
            }
        }
        if i % 10 == 0 {
            println!("{} / {} · ошибок {}", i + 1, list.len(), errors);
        }
    }
    println!("Обработано {}, не распознано дорожек {errors}", list.len());
    Ok(())
}

fn pct(v: f64) -> f64 {
    (v.clamp(0., 1.) * 1000.).round() / 10.
}

fn similarity_scores(st: &Studio, original: &Path, chosen: &Path) -> (Option<f64>, Option<f64>) {
    let voice = || -> Result<f64> {
        let a = similarity::embedding(&st.config.root, original)?.0;
        let b = similarity::embedding(&st.config.root, chosen)?.0;
        Ok(pct(similarity::cosine(&a, &b)?))
    };
    let emotion = || -> Result<f64> {
        let a = crate::emotion::detect(st, original)?;
        let b = crate::emotion::detect(st, chosen)?;
        Ok(pct(super::measure::overlap(&a, &b)? / 100.))
    };
    (voice().ok(), emotion().ok())
}

fn check_line(
    st: &Studio,
    live: &Path,
    output: &Path,
    route: &Route,
    src: &source::Source,
) -> Result<Option<Value>> {
    let root = &st.config.root;
    let original = src.original(st, route)?;
    let gaps = pauses::silence(route, &original);
    let path = take(live, route)?;
    let pcm = audio::read(&path)?;
    ensure!(pcm.len() == original.len());
    let loss = lost(&pcm, &gaps);
    if loss < LIMIT {
        return Ok(None);
    }
    let dir = directory(output, &route.id)?;
    let reference = dir.join("original.wav");
    let before = dir.join("before.wav");
    let preview = dir.join("beforeGame.wav");
    audio::write(&reference, &original)?;
    fs::copy(path, &before)?;
    let game = simulate(&pcm, &gaps);
    audio::write(&preview, &game)?;
    let safe = active(&game);
    let mut row = json!({
        "id":route.id, "label":src.label, "kind":src.kind, "speaker":src.speaker, "text":src.text,
        "previous":route.take, "durationMs":pcm.len()/MS, "lossMs":loss/MS,
        "pauseScore":pct(safe as f64/(safe+loss) as f64),
        "neighbours":src.neighbours,
        "pauses":gaps.iter().map(|g|json!({"startMs":g.start/MS,"endMs":g.end/MS})).collect::<Vec<_>>(),
        "status":"blocked","reason":"Нет распознавания исходного дубля"
    });
    let first = transcript(root, &before).ok();
    let target = if !src.text.trim().is_empty() {
        src.text.as_str()
    } else {
        first.as_ref().map_or("", |t| &t.text)
    };
    if let Some(t) = &first {
        row["before"] = json!(t.text);
        if !src.text.trim().is_empty() {
            row["wordScore"] = json!(pct(delivery::word_match(target, &t.text)));
        }
    }
    if let Ok(t) = transcript(root, &preview) {
        row["beforeGame"] = json!(t.text);
        if !target.is_empty() {
            row["gameScore"] = json!(pct(delivery::word_match(target, &t.text)));
        }
    }
    if let Some(t) = &first {
        let slots = pauses::windows(route, &original);
        let task = edit::Task {
            root,
            dir: &dir,
            src,
            pcm: &pcm,
            gaps: &gaps,
            slots: &slots,
            first: t,
            target,
        };
        if let Err(e) = task.fit(&mut row) {
            eprintln!("{}: {e}", route.id);
            row["status"] = json!("blocked");
            row["reason"] = json!("Не удалось проверить монтаж");
        }
    } else if pcm.len() > 30 * 48000 {
        row["reason"] = json!("Для GigaAM фраза длиннее 30 секунд");
    }
    let chosen = if row["hash"].is_string() {
        dir.join("after.wav")
    } else {
        before
    };
    let (voice, emotion) = similarity_scores(st, &reference, &chosen);
    row["voiceScore"] = json!(voice);
    row["emotionScore"] = json!(emotion);
    Ok(Some(row))
}

pub(crate) fn run(st: &Studio, progress: &dyn Fn(&str), stopping: &dyn Fn() -> bool) -> Result<()> {
    let root = &st.config.root;
    ensure!(
        asr::installed(&root.join("gigaam")),
        "Для проверки установи GigaAM в студии"
    );
    let dir = directory(root, "pause-sync")?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("run.lock"))?;
    lock.try_lock().context("Уже идёт синхронизация")?;
    let live = police_pack::live_path(st)?;
    progress("Ищу звук в пропускаемых паузах оригинала");
    let (book, revision) = Table::load(&live)?;
    ensure!(!revision.is_empty(), "Нет активного пакета озвучки");
    let scanned = book.entries.iter().filter(|r| r.take.is_some()).count();
    let mut list = shortlist(&book, &live, stopping)?;
    let meta = source::resolve(st, &book, &list)?;
    list.sort_by_key(|(r, _)| match meta[&r.id].kind.as_str() {
        "story" => 0,
        "catalog" | "scene" => 1,
        _ => 2,
    });
    let bytes = list
        .iter()
        .map(|(r, _)| 10 * u64::from(r.samples) + 1024)
        .sum::<u64>();
    ensure!(
        fs2::available_space(&dir)? > bytes + 150_000_000,
        "Не хватает места для прослушивания"
    );
    let temp = tempfile::tempdir_in(&dir)?;
    let run = format!("{:016x}", rand::random::<u64>());
    let mut rows = Vec::new();
    let mut ready = 0;
    for (i, (r, _)) in list.iter().enumerate() {
        ensure!(!stopping(), "Проверка остановлена");
        let src = &meta[&r.id];
        progress(&format!(
            "Реплика {} из {} · готово {} · {}",
            i + 1,
            list.len(),
            ready,
            src.label
        ));
        if let Some(row) = check_line(st, &live, temp.path(), r, src)
            .with_context(|| format!("Не удалось сверить оригинал {}", src.label))?
        {
            ready += usize::from(row["status"] == "ready");
            rows.push(row);
        }
    }
    ensure!(!stopping(), "Проверка остановлена");
    ensure!(
        Table::load(&live)?.1 == revision,
        "Пакет изменился, повтори проверку"
    );
    let data = serde_json::to_vec(
        &json!({"version":1,"run":run,"revision":revision,"scanned":scanned,"rows":rows}),
    )?;
    fs::rename(temp.path(), dir.join(&run))?;
    voice_live::atomic(&dir.join("report.json"), &data, true)?;
    progress(&format!(
        "Проверено {scanned} дублей · в очереди {} · готово {ready}",
        rows.len()
    ));
    Ok(())
}
