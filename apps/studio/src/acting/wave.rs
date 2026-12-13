//! Offline recording passes. Keep paid samples tied to their receipts.
//! Placement and recognition happen before a live manifest can change.
use super::*;
use std::io::Write;
use voice_core::audio;
use voice_live::{Table, atomic};
use voice_speech::asr;

pub(super) fn inventory(st: &Studio, dir: &Path) -> Result<()> {
    let project = st.project.lock().unwrap();
    let view = st.speakers.lock().unwrap().view(&project);
    let roster = roster(st, &view)?;
    let (book, _) = Table::load(&st.config.root.join("live"))?;
    let installed = book
        .entries
        .iter()
        .filter(|r| r.take.is_some())
        .map(|r| r.id.as_str())
        .collect::<HashSet<_>>();
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    let mut writer = std::io::BufWriter::new(tmp.as_file_mut());
    let mut count = 0;
    for r in &st.catalog.rows {
        if r.status != "single" || installed.contains(r.id.as_str()) || project.contains_key(&r.id)
        {
            continue;
        }
        let draft = Draft::new(r);
        let speaker = view.labels.get(&r.id);
        let name = speaker.map_or("", |s| s.name.as_str());
        let meta = &roster[name];
        let row = json!({"id":r.id,"label":r.label,"role":meta["slug"],"eleven":meta["eleven"],"name":name,"score":speaker.and_then(|s|s.percent),"margin":speaker.and_then(|s|s.margin),"hint":r.hint,"story":r.story,"text":draft.text,"samples":r.samples,"bank":r.bank});
        serde_json::to_writer(&mut writer, &row)?;
        writeln!(writer)?;
        count += 1;
    }
    writer.flush()?;
    drop(writer);
    tmp.persist(dir.join("inventory.jsonl"))?;
    println!("{count} строк");
    Ok(())
}

#[derive(Deserialize)]
struct Scene {
    id: String,
    label: String,
    voice: String,
    prior: String,
    loss: u64,
    parts: Vec<Piece>,
}
#[derive(Deserialize)]
struct Piece {
    key: String,
    start: usize,
    end: usize,
    text: String,
}

pub(super) fn splice(st: &Studio, dir: &Path, prefix: &str) -> Result<()> {
    ensure!(!prefix.is_empty() && prefix.bytes().all(|c| c.is_ascii_uppercase() || c == b'_'));
    let folder = dir.join("timing");
    ensure!(!folder.join("backup/revision.json").try_exists()?);
    fs::create_dir_all(&folder)?;
    let (book, _) = Table::load(&st.config.root.join("live"))?;
    let jobs = batch::jobs(dir)?;
    ensure!(
        serde_json::from_slice::<Value>(&fs::read(dir.join("locked-plan.json"))?)? == json!(jobs)
    );
    let jobs: BTreeMap<_, _> = jobs.iter().map(|j| (j.key.as_str(), j)).collect();
    let scenes: Vec<Scene> = serde_json::from_slice(&fs::read(dir.join("parts.json"))?)?;
    let mut report = vec![];
    for s in scenes {
        let r = book
            .entries
            .iter()
            .find(|r| r.id == s.id)
            .context("Нет подмены")?;
        let row = st.catalog.get(&s.id)?;
        ensure!(
            row.label == s.label
                && s.label.starts_with(prefix)
                && r.take.as_ref() == Some(&s.prior)
                && !s.parts.is_empty()
        );
        let reference = st.original(&s.id)?;
        let orig = audio::read(&reference)?;
        ensure!(orig.len() == r.samples as usize);
        let slots = pauses::windows(r, &orig);
        let mut out = vec![0; orig.len()];
        let mut end = 0;
        let mut speed = 1f64;
        let text = s
            .parts
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let mut audit = vec![];
        for p in &s.parts {
            let job = jobs.get(p.key.as_str()).context("Нет пробы")?;
            ensure!(
                job.role == s.voice
                    && job.text == p.text
                    && p.start >= end
                    && slots.contains(&(p.start..p.end))
            );
            let base = dir.join("takes").join(&p.key);
            let meta: Value = serde_json::from_slice(&fs::read(base.with_extension("json"))?)?;
            ensure!(
                meta["job"] == json!(job)
                    && meta["cost"].is_u64()
                    && !base.with_extension("pending").try_exists()?
            );
            let tmp = tempfile::tempdir_in(dir)?;
            let raw = audio::decode(
                &base.with_extension("mp3"),
                &tmp.path().join("raw.wav"),
                "anull",
                "mp3",
            )?;
            let levels = audio::measure(&raw);
            ensure!(levels.peak > -50.);
            let mut pcm = raw[levels.lead_ms.saturating_sub(14) * 48
                ..raw.len() - levels.tail_ms.saturating_sub(20) * 48]
                .to_vec();
            let room = p.end - p.start;
            let ratio = pcm.len() as f64 / (room - 10 * 48) as f64;
            speed = speed.max(ratio);
            audit.push(json!({"key":p.key,"speed":ratio,"text":p.text}));
            end = p.end;
            if ratio > 1.25 {
                continue;
            }
            if ratio > 1. {
                let input = tmp.path().join("in.wav");
                audio::write(&input, &pcm)?;
                pcm = audio::convert(
                    &input,
                    &tmp.path().join("out.wav"),
                    &format!("atempo={ratio:.7}"),
                )?;
                if pcm.len() > room {
                    // WSOLA can overshoot short slots. Retry the original without clipping it.
                    if let Ok(alternate) = audio::convert(
                        &input,
                        &tmp.path().join("alt.wav"),
                        &format!("rubberband=tempo={ratio:.7}:pitchq=quality"),
                    ) {
                        pcm = alternate;
                    }
                }
            }
            if pcm.len() > room {
                speed = speed.max(1.26);
                continue;
            }
            let gain = 10f64.powf(
                (-19. - audio::measure(&pcm).rms)
                    .clamp(-12., 12.)
                    .min(-2. - audio::measure(&pcm).peak)
                    / 20.,
            );
            let at = p.start + ((room - pcm.len()) / 2).min(2400);
            for (i, &sample) in pcm.iter().enumerate() {
                let fade = (pcm.len() - 1 - i).min(i).min(144) as f64 / 144.;
                out[at + i] = (sample as f64 * gain * fade).round() as i16;
            }
        }
        let mut v = json!({"id":s.id,"label":s.label,"previous":s.prior,"text":text,"loss_ms":s.loss,"ok":false,"speed":speed,"audit":audit});
        if speed <= 1.25 {
            let path = folder.join(format!("{}.wav", s.id));
            let levels = audio::measure(&out);
            let factor = 10f64.powf(
                (audio::measure(&orig).rms - levels.rms)
                    .clamp(-12., 12.)
                    .min(-1. - levels.peak)
                    / 20.,
            );
            for x in &mut out {
                *x = (*x as f64 * factor).round() as i16;
            }
            audio::write(&path, &out)?;
            let result = asr::transcribe(&st.config.root.join("gigaam"), &path, &text)?;
            v["after"] = json!(result.text);
            v["ok"] = json!(result.exact);
            v["hash"] = json!(blake3::hash(&fs::read(path)?).to_string());
            atomic(
                &dir.join(format!("pack/originals/{}.wav", s.id)),
                &fs::read(reference)?,
                true,
            )?;
        }
        println!("{} {:.2} {}", s.label, speed, v["ok"]);
        report.push(v);
    }
    save(&folder.join(format!("{prefix}.json")), &report)
}
