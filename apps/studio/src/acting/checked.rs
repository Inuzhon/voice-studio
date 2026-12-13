//! A draft stays out of the game until the exact, fitted Russian waveform
//! has been checked against the text and against silent Opus intervals.
use super::*;
use std::path::PathBuf;
use voice_analysis::{delivery, similarity};
use voice_core::audio;
use voice_live::{Table, atomic, index};
use voice_speech::asr;

pub(super) fn fit(
    st: &Studio,
    dir: &Path,
    id: &str,
    text: &str,
    raw: &Path,
    kind: &str,
) -> Result<Value> {
    let original = st.original(id)?;
    let source = audio::read(&original)?;
    let route = index(st, id)?;
    ensure!(route.samples as usize == source.len());
    let windows = pauses::windows(&route, &source);
    let work = tempfile::tempdir_in(dir)?;
    let tmp = work.path();
    let inp = tmp.join("pcm.wav");
    let pcm = audio::decode(raw, &inp, "anull", kind)?;
    let len = source.len();
    let mut row =
        json!({"id":id,"text":text,"ok":false,"windows":windows,"raw_ms":pcm.len()/48,"ms":len/48});
    if windows.is_empty() || pcm.len() > 30 * 48000 || audio::measure(&pcm).peak < -45. {
        row["reason"] = json!("source");
        return Ok(row);
    }
    let model = st.config.root.join("gigaam");
    let mut before = asr::transcribe(&model, &inp, text)?;
    row["before"] = json!(before.text);
    let mut src = pauses::compact(&pcm, &mut before.words);
    src.resize(src.len().max(len), 0);
    let Some(pieces) = pauses::plan(&src, &before.words, &windows, 1.25) else {
        row["reason"] = json!("pace");
        return Ok(row);
    };
    let Some((mut out, rate)) = pauses::render(tmp, &src, pieces, 1.25)? else {
        row["reason"] = json!("length");
        return Ok(row);
    };
    ensure!(out[len..].iter().all(|&s| s == 0));
    out.truncate(len);
    let levels = audio::measure(&out);
    let gain = 10f64.powf(
        (audio::measure(&source).rms - levels.rms)
            .clamp(-12., 12.)
            .min(-1. - levels.peak)
            / 20.,
    );
    for s in &mut out {
        *s = (*s as f64 * gain).round() as i16;
    }
    let ready = tmp.join("ready.wav");
    audio::write(&ready, &out)?;
    let after = asr::transcribe(&model, &ready, text)?;
    let score = delivery::word_match(text, &after.text);
    let hash = blake3::hash(&voice_live::wav(&ready, route.samples)?).to_string();
    let peak = audio::measure(&out).peak;
    let active = similarity::active(&out).unwrap_or_default();
    let ok = after.exact && before.exact && active >= 240 && peak <= -0.8;
    row["after"] = json!(after.text);
    row["score"] = json!(score);
    row["speed"] = json!(rate);
    row["active_ms"] = json!(active);
    row["peak"] = json!(peak);
    row["hash"] = json!(hash);
    row["ok"] = json!(ok);
    row["reason"] = json!(if ok {
        "pass"
    } else if !after.exact || !before.exact {
        "words"
    } else {
        "signal"
    });
    atomic(
        &dir.join(format!("listen/{id}.wav")),
        &fs::read(ready)?,
        true,
    )?;
    Ok(row)
}

pub(super) fn check(st: &Studio, dir: &Path) -> Result<()> {
    let list = batch::jobs(dir)?;
    ensure!(
        serde_json::from_slice::<Value>(&fs::read(dir.join("locked-plan.json"))?)? == json!(list)
    );
    let mut seen = HashSet::new();
    let folder = dir.join("checks");
    fs::create_dir_all(&folder)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join("mix.lock"))?;
    lock.try_lock().context("Уже идёт проверка")?;
    let mut accepted = 0;
    let mut checked = 0;
    for (i, t) in list.iter().enumerate() {
        let id = &t.id;
        ensure!(seen.insert(id));
        let row = st.catalog.get(id)?;
        if t.mode == "street" {
            let receipt: Value = serde_json::from_slice(&fs::read(
                st.config
                    .root
                    .join("chase/jobs")
                    .join(&t.role)
                    .join("voice.json"),
            )?)?;
            ensure!(
                row.ambient.is_some()
                    && receipt["source"] == row.selector
                    && receipt["id"] == t.voice
                    && receipt["profile"] == t.profile
            );
        } else {
            ensure!(story::allowed(row, t));
        }
        let base = dir.join("takes").join(&t.key);
        if base.with_extension("pending").try_exists()?
            || !base.with_extension("json").try_exists()?
        {
            continue;
        }
        let meta: Value = serde_json::from_slice(&fs::read(base.with_extension("json"))?)?;
        ensure!(meta["job"] == json!(t) && meta["cost"].is_u64());
        let file = folder.join(format!("{id}.json"));
        let src = base.with_extension("mp3");
        let digest = blake3::hash(&fs::read(&src)?).to_string();
        let data = if file.try_exists()? {
            let prev: Value = serde_json::from_slice(&fs::read(&file)?)?;
            ensure!(prev["source"] == digest && prev["text"] == t.text);
            prev
        } else {
            if !voice_live::index_path(st, id)?.try_exists()? {
                continue;
            }
            let mut item = match fit(st, dir, id, &t.text, &src, "mp3") {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("{id} {err:#}");
                    continue;
                }
            };
            item["source"] = json!(digest);
            item["role"] = json!(t.role);
            item["label"] = json!(row.label);
            save(&file, &item)?;
            item
        };
        checked += 1;
        if data["ok"] == true {
            accepted += 1;
        }
        if i % 20 == 19 {
            println!("{} · принято {accepted}", i + 1);
        }
    }
    println!("Проверено {checked} из {}, принято {accepted}", list.len());
    ensure!(
        checked == list.len(),
        "Проверь наличие квитанций, аудио и индексов Opus. Повторный запуск продолжит проверку."
    );
    Ok(())
}

pub(super) fn install(st: &Studio, dir: &Path, apply: bool) -> Result<()> {
    let live = super::police_pack::live_path(st)?;
    let (mut table, rev) = Table::load(&live)?;
    let jobs = batch::jobs(dir)?;
    ensure!(
        json!(jobs) == serde_json::from_slice::<Value>(&fs::read(dir.join("locked-plan.json"))?)?
    );
    let backup = dir.join("backup");
    ensure!(!backup.join("revision.json").try_exists()?);
    let mut hashes = HashSet::new();
    let signature =
        |r: &voice_live::Route| -> Result<_> { Ok(blake3::hash(&serde_json::to_vec(&r.packets)?)) };
    for r in &table.entries {
        hashes.insert(signature(r)?);
    }
    let mut files: Vec<(PathBuf, PathBuf)> = vec![];
    let mut count = 0;
    let mut duplicate = 0;
    for job in &jobs {
        let id = &job.id;
        let path = dir.join(format!("checks/{id}.json"));
        let v: Value = serde_json::from_slice(
            &fs::read(&path).with_context(|| format!("Нет проверки {id}"))?,
        )?;
        if v["ok"] != true {
            continue;
        }
        ensure!(v["text"] == job.text && v["id"] == *id && v["role"] == job.role);
        ensure!(
            v["source"]
                == blake3::hash(&fs::read(dir.join(format!("takes/{}.mp3", job.key)))?).to_string()
        );
        ensure!(
            asr::words(crate::arg(&v, "after")?) == asr::words(&job.text)
                && asr::words(crate::arg(&v, "before")?) == asr::words(&job.text)
        );
        let row = st.catalog.get(id)?;
        ensure!(v["label"] == row.label && !st.project.lock().unwrap().contains_key(id));
        if table.entries.iter().any(|r| r.id == *id) {
            duplicate += 1;
            continue;
        }
        let mut r = index(st, id)?;
        if !hashes.insert(signature(&r)?) {
            duplicate += 1;
            continue;
        }
        let path = dir.join(format!("listen/{id}.wav"));
        let hash = blake3::hash(&voice_live::wav(&path, r.samples)?).to_string();
        ensure!(v["hash"] == hash);
        let mut pcm = audio::read(&path)?;
        let orig = audio::read(&st.original(id)?)?;
        ensure!(orig.len() == pcm.len());
        for win in pauses::windows(&r, &orig) {
            pcm[win].fill(0);
        }
        ensure!(pcm.iter().all(|&x| x == 0));
        files.push((path, live.join(format!("takes/{hash}.wav"))));
        r.take = Some(hash);
        r.story_resume(true);
        table.entries.push(r);
        count += 1;
    }
    table.check()?;
    let bytes = serde_json::to_vec(&table)?;
    ensure!(bytes.len() as u64 <= voice_live::TABLE_BYTES);
    println!(
        "Проверено {count} новых, совпадений {duplicate}, всего {} маршрутов",
        table.entries.len()
    );
    if !apply || count == 0 {
        return Ok(());
    }
    let path = live.join("current.json");
    let prior = voice_live::bounded(&path, voice_live::TABLE_BYTES)?;
    ensure!(blake3::hash(&prior).to_string() == rev);
    for (from, to) in files {
        let data = fs::read(from)?;
        ensure!(
            to.file_stem().and_then(|v| v.to_str()) == Some(blake3::hash(&data).to_hex().as_str())
        );
        super::police_pack::put(&to, &data)?;
    }
    let next = blake3::hash(&bytes).to_string();
    super::police_pack::put(&backup.join("current.json"), &prior)?;
    super::police_pack::put(
        &backup.join("revision.json"),
        &serde_json::to_vec(&json!({"old":rev,"new":next}))?,
    )?;
    ensure!(Table::load(&live)?.1 == rev);
    atomic(&path, &bytes, true)?;
    ensure!(Table::load(&live)?.1 == next);
    Ok(())
}
