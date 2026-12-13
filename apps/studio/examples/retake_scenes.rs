//! Realign centre-channel dialogue one cue at a time. Never move a cue to
//! another channel, past the next speaker, or across the ends of its route.
//! Optional --import reads local Qwen takes for failed cues into a separate
//! review folder. It never overwrites the first pass or starts a generator.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
};
use voice_analysis::delivery;
use voice_core::{audio, paths::Paths};
use voice_live::{Route, Table, bounded, hex};
use voice_speech::asr;
#[path = "retake_scenes/edit.rs"]
mod edit;

const MS: usize = 48;
type Span = Range<usize>;
#[derive(Deserialize, Debug)]
struct Cue {
    id: String,
    role: String,
    text: String,
    bank: String,
    start: usize,
    end: usize,
    ratio: f64,
}
#[derive(Deserialize)]
struct Part {
    id: String,
    label: String,
    first: usize,
    last: usize,
}
struct Segment<'a> {
    route: &'a Route,
    label: &'a str,
    cues: Vec<&'a Cue>,
    span: Span,
    gaps: Vec<Span>,
    before: Vec<i16>,
}

fn power(pcm: &[i16]) -> f64 {
    pcm.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / pcm.len().max(1) as f64
}
fn active(pcm: &[i16]) -> usize {
    pcm.chunks(20 * MS)
        .filter(|s| power(s) > 327.68_f64.powi(2))
        .map(<[i16]>::len)
        .sum()
}
fn silence(route: &Route, original: &[i16]) -> Vec<Span> {
    let mut at = 0usize;
    let mut out = Vec::new();
    let offset = |n: usize| n.saturating_sub(route.skip as usize).min(original.len());
    for run in route
        .packets
        .chunk_by(|a, b| a.hash == b.hash && a.frames == b.frames)
    {
        let a = offset(at);
        at += run.len() * run[0].frames as usize;
        let b = offset(at);
        if run.len() >= 3 && b - a >= 60 * MS && power(&original[a..b]) < 80. * 80. {
            out.push(a..b);
        }
    }
    out
}
fn intersect(a: &Span, b: &Span) -> Span {
    a.start.max(b.start)..a.end.min(b.end)
}
fn input<'a>(
    studio: &Path,
    source: &Path,
    part: &'a Part,
    route: &'a Route,
    cues: &'a [Cue],
) -> Result<Segment<'a>> {
    let bank = match part.label.split('/').next().unwrap_or("") {
        "fbk_stry000_intro" => "intro",
        "int_prolo_int" => "cafe",
        "int_prolo_mcs2_interview_one" => "interview",
        "int_prolo_mcs6_robbery_fail" => "fail",
        "int_prolo_mcs4_interview" => "back",
        "int_prolo_ext" => "ext",
        _ => bail!("Нет привязки сцены"),
    };
    let (channel, _) = part.label.rsplit_once('/').context("Нет канала")?;
    let file = studio.join(format!("opening/source/{channel}.json"));
    ensure!(file.canonicalize()? == file);
    let master: Route = serde_json::from_slice(&bounded(&file, 4 << 20)?)?;
    let packets = master
        .packets
        .get(part.first..part.last)
        .context("Границы канала")?;
    ensure!(
        packets.len() == route.packets.len()
            && packets
                .iter()
                .zip(&route.packets)
                .all(|(a, b)| a.hash == b.hash && a.frames == b.frames)
    );
    let start = master.packets[..part.first]
        .iter()
        .map(|p| p.frames as usize)
        .sum::<usize>()
        .saturating_sub(master.skip as usize);
    let span = start..start + route.samples as usize;
    let before = audio::read(&source.join("before.wav"))?;
    ensure!(
        route.scene_track()
            && before.len() == span.len()
            && route.take.as_deref()
                == Some(blake3::hash(&audio::encoded(&before)?).to_hex().as_str())
    );
    let original = audio::read(&source.join("original.wav"))?;
    ensure!(original.len() == before.len());
    let gaps = silence(route, &original)
        .into_iter()
        .map(|r| r.start + start..r.end + start)
        .collect();
    let cues = cues
        .iter()
        .filter(|c| c.bank == bank && c.start * MS < span.end && c.end * MS > span.start)
        .collect();
    Ok(Segment {
        route,
        label: &part.label,
        cues,
        span,
        gaps,
        before,
    })
}
fn local(sample: &Span, origin: usize) -> Span {
    sample.start - origin..sample.end - origin
}
fn clip(studio: &Path, cue: &Cue) -> Result<Vec<i16>> {
    ensure!(hex(&cue.id, 24));
    let audio = audio::read(&studio.join(format!("opening/clips/{}.wav", cue.id)))?;
    ensure!(audio.len() == (cue.end - cue.start) * MS);
    Ok(audio)
}

fn describe(studio: &Path, s: &Segment) -> Result<Value> {
    let mut lines = Vec::new();
    println!("{} {}..{} ms", s.label, s.span.start / MS, s.span.end / MS);
    for cue in &s.cues {
        let samples = clip(studio, cue)?;
        let span = cue.start * MS..cue.end * MS;
        let part = intersect(&span, &s.span);
        let gaps = s
            .gaps
            .iter()
            .map(|g| intersect(g, &span))
            .filter(|g| !g.is_empty())
            .map(|g| local(&g, span.start))
            .collect::<Vec<_>>();
        let loss = gaps
            .iter()
            .map(|g| active(&samples[g.clone()]))
            .sum::<usize>();
        let changed = s.before[local(&part, s.span.start)]
            .iter()
            .zip(&samples[local(&part, span.start)])
            .filter(|(a, b)| a != b)
            .count();
        let formatted = gaps
            .iter()
            .map(|g| format!("{}-{}", g.start / MS, g.end / MS))
            .collect::<Vec<_>>();
        if loss > 0 {
            println!(
                "  {}..{} {} x{:.2} loss {} gaps {} shared {}ms {}",
                cue.start,
                cue.end,
                cue.role,
                cue.ratio,
                loss / MS,
                formatted.join(","),
                changed / MS,
                cue.text
            );
        }
        lines.push(
            json!({"id":cue.id,"role":cue.role,"text":cue.text,"startMs":cue.start,"endMs":cue.end,
            "lossMs":loss/MS,"gapsMs":formatted,"sharedMs":changed/MS,"ratio":cue.ratio}),
        );
    }
    Ok(
        json!({"id":s.route.id,"label":s.label,"firstSample":s.span.start,"lastSample":s.span.end,"cues":lines}),
    )
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (batch, write) = match args.as_slice() {
        [arg] if arg == "--dry-run" => ("", false),
        [arg, batch]
            if matches!(
                arg.as_str(),
                "--write" | "--check" | "--import" | "--check-import"
            ) && (1..=48).contains(&batch.len())
                && batch.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-')
                }) =>
        {
            (batch.as_str(), true)
        }
        _ => bail!(
            "retake_scenes --dry-run | --check BATCH | --write BATCH | --check-import BATCH | --import BATCH"
        ),
    };
    let paths = Paths::load()?;
    voice_live::configure_engine(&paths.inspector)?;
    let bench = paths.bench.canonicalize()?;
    let studio = bench.join("voice-studio");
    let snapshot = studio.join("pause-sync");
    let folder = studio.join("acting").join(batch);
    let report_path = if write && folder.join("source").try_exists()? {
        folder.join("source/report.json")
    } else {
        snapshot.join("report.json")
    };
    ensure!(report_path.canonicalize()? == report_path);
    let report_data = bounded(&report_path, voice_live::TABLE_BYTES)?;
    let report: Value = serde_json::from_slice(&report_data)?;
    let run = report["run"].as_str().context("Нет номера проверки")?;
    ensure!(hex(run, 16));
    let base = bench.join("voice-pause-trials").join(run);
    let (table, edition) = Table::load(&base)?;
    let receipt: Value = serde_json::from_slice(&bounded(&base.join("trial.json"), 8 << 20)?)?;
    ensure!(
        receipt["run"] == run
            && receipt["edition"] == edition
            && receipt["report"] == blake3::hash(&report_data).to_string(),
        "Снимок проверки и выбранная проба разошлись"
    );
    let active: Vec<Part> =
        serde_json::from_slice(&bounded(&studio.join("opening/active.json"), 2 << 20)?)?;
    let cues: Vec<Cue> =
        serde_json::from_slice(&bounded(&studio.join("opening/mix.json"), 4 << 20)?)?;
    let first = folder.join("scenes");
    let qwen = folder.join("scenes-qwen");
    let import = args[0].ends_with("import");
    let previous: Vec<Value> = if import {
        let rows = first.join("rows.json");
        ensure!(rows.canonicalize()? == rows && qwen.canonicalize()? == qwen);
        serde_json::from_slice(&bounded(&rows, 8 << 20)?)?
    } else {
        Vec::new()
    };
    let dest = if import { qwen.join("review") } else { first };
    let model = std::env::var_os("VOICE_SCENES_GIGAAM")
        .map_or_else(|| studio.join("gigaam"), PathBuf::from);
    let stage = if write {
        ensure!(
            folder.canonicalize()? == folder && !dest.try_exists()?,
            "Проверь каталог выпуска"
        );
        ensure!(asr::installed(&model), "Для проверки нужен GigaAM");
        let stage = tempfile::Builder::new()
            .prefix(".scenes-")
            .tempdir_in(&folder)?;
        fs::create_dir(stage.path().join("listen"))?;
        Some(stage)
    } else {
        None
    };
    let mut map = Vec::new();
    let mut rows = Vec::new();
    for row in report["rows"]
        .as_array()
        .context("Нет отчёта")?
        .iter()
        .filter(|r| r["kind"] == "scene" && r["status"] != "ready")
    {
        if import {
            let prior = previous
                .iter()
                .find(|r| r["id"] == row["id"])
                .context("Нет результата первого прохода")?;
            ensure!(prior["previous"] == row["previous"]);
            if prior["status"] == "ready" {
                continue;
            }
        }
        let route = table
            .entries
            .iter()
            .find(|r| r.id == row["id"])
            .context("Нет маршрута")?;
        let part = active
            .iter()
            .find(|r| r.id == route.id)
            .context("Нет раскадровки")?;
        let source = snapshot.join(run).join(&route.id);
        let seg = input(&studio, &source, part, route, &cues)?;
        ensure!(row["previous"] == json!(route.take));
        map.push(describe(&studio, &seg)?);
        if let Some(stage) = &stage {
            rows.push(edit::process(
                &studio,
                &model,
                stage.path(),
                &seg,
                row,
                import.then_some(qwen.as_path()),
            )?);
        }
    }
    if let Some(stage) = stage {
        voice_live::atomic(
            &stage.path().join("map.json"),
            &serde_json::to_vec_pretty(&map)?,
            false,
        )?;
        voice_live::atomic(
            &stage.path().join("rows.json"),
            &serde_json::to_vec_pretty(&rows)?,
            false,
        )?;
        println!(
            "Принято {}",
            rows.iter().filter(|v| v["status"] == "ready").count()
        );
        if matches!(args[0].as_str(), "--write" | "--import") {
            fs::rename(stage.path(), dest)?;
        }
    }
    println!("Проверено каналов {}", map.len());
    Ok(())
}
