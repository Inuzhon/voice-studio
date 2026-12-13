use super::*;
use batch::Trial;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    Police,
    Story,
}
impl Scope {
    fn allows(self, row: &voice_project::catalog::Line, t: &Trial) -> bool {
        match self {
            Self::Police => police::confirmed(row) && t.mode == "police" && row.status == "single",
            Self::Story => story::allowed(row, t),
        }
    }
}
use voice_analysis::delivery;
use voice_core::audio;
use voice_live::{TABLE_BYTES, Table, bounded, index};
use voice_live::{atomic, wav};
use voice_speech::asr;

#[cfg(test)]
mod tests;

fn data(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&bounded(path, TABLE_BYTES)?)?)
}
pub(super) fn put(path: &Path, b: &[u8]) -> Result<()> {
    if path.try_exists()? {
        ensure!(
            bounded(path, b.len() as u64)? == b,
            "Файл изменён {}",
            path.display()
        );
        Ok(())
    } else {
        atomic(path, b, false)
    }
}
fn read_set(st: &Studio, dir: &Path, scope: Scope) -> Result<BTreeMap<String, Value>> {
    let jobs = batch::jobs(dir)?;
    ensure!(
        data(&dir.join("locked-plan.json"))? == json!(jobs),
        "Изменён план"
    );
    let mut list = BTreeMap::new();
    for t in jobs {
        let row = st.catalog.get(&t.id)?;
        let v = data(&dir.join(format!("metrics/{}.json", t.key)))?;
        let receipt = data(&dir.join(format!("takes/{}.json", t.key)))?;
        ensure!(
            scope.allows(row, &t)
                && v["id"] == t.id
                && v["label"] == row.label
                && v["text"] == t.text
                && v["voice"] == t.role
                && receipt["job"] == json!(t)
                && receipt["cost"] == v["cost"]
                && !dir.join(format!("takes/{}.pending", t.key)).try_exists()?,
            "Проверь {}",
            row.label
        );
        ensure!(list.insert(t.id, v).is_none());
    }
    Ok(list)
}
fn score(v: &Value) -> Result<f64> {
    let pace = v["tempo"].as_f64().context("Нет темпа")?;
    let words = v["words"].as_f64().context("Нет расшифровки")?;
    Ok((pace - 1.10).max(0.) * 100. + (100. - words) * 0.45)
}
fn eligible(v: &Value, chase: bool) -> Result<bool> {
    let (max_tempo, min_words) = if chase { (1.25, 85.) } else { (1.35, 65.) };
    Ok(!v["transcript"].as_str().unwrap_or("").is_empty()
        && v["tempo"].as_f64().context("Нет темпа")? <= max_tempo
        && v["words"].as_f64().context("Нет оценки")? >= min_words)
}
fn story_ready(v: &Value, decision: Option<&str>) -> Result<bool> {
    if decision == Some("skip") {
        return Ok(false);
    }
    if decision == Some("original") {
        return Ok(!v["transcript"].as_str().unwrap_or("").is_empty()
            && v["tempo"].as_f64().context("Нет темпа")? <= 1.25);
    }
    eligible(v, true)
}
fn radio_pitch(st: &Studio, dir: &Path, v: &mut Value) -> Result<()> {
    let id = crate::arg(v, "id")?;
    let reference = st.original(id)?;
    let a = audio::read(&reference)?;
    let b = audio::read(&dir.join(format!("listen/{id}.wav")))?;
    let d = delivery::compare_radio(&a, &b)?;
    if let (Some(x), Some(y)) = (d.original.median_hz, d.take.median_hz)
        && d.original.active_ms >= 500
        && d.take.active_ms >= 500
        && x > 0
        && y > 0
    {
        v["hz"] = json!([x, y]);
        v["pitch_delta"] = json!(12. * (y as f64 / x as f64).log2().abs());
    }
    Ok(())
}
fn rank(v: &Value, chase: bool) -> Result<f64> {
    let penalty = if eligible(v, chase)? { 0. } else { 10000. };
    Ok(penalty + score(v)? + v["pitch_delta"].as_f64().unwrap_or(0.) * 3.)
}
pub(super) fn build(st: &Studio, dir: &Path, second: &str, scope: Scope) -> Result<()> {
    let first = read_set(st, dir, scope)?;
    let alt_dir = st.config.root.join("acting").join(second);
    let mut alt = if second.is_empty() {
        BTreeMap::new()
    } else {
        read_set(st, &alt_dir, scope)?
    };
    let target = dir.join("pack");
    let picks = dir.join("picks.json");
    let mut edits: BTreeMap<String, String> = if picks.try_exists()? {
        serde_json::from_value(data(&picks)?)?
    } else {
        BTreeMap::new()
    };
    let mut credits = 0u64;
    let mut list = vec![];
    let mut routes = vec![];
    for (id, mut v) in first {
        let row = st.catalog.get(&id)?;
        let decision = edits.remove(&row.label);
        let mut from = dir;
        credits += v["cost"].as_u64().context("Нет квитанции")?;
        let original_tempo = v["tempo"].clone();
        let other = alt.remove(&id);
        ensure!(
            matches!(
                decision.as_deref(),
                None | Some("original" | "skip" | "retake")
            ) && (decision.as_deref() != Some("retake") || other.is_some()),
            "Проверь выбор {}",
            row.label
        );
        let chase = police::chase(row);
        if let Some(mut candidate) = other {
            credits += candidate["cost"].as_u64().context("Нет квитанции")?;
            if chase && v["radio32"] == true && candidate["radio32"] == true {
                radio_pitch(st, dir, &mut v)?;
                radio_pitch(st, &alt_dir, &mut candidate)?;
                let before = v["pitch_delta"].clone();
                v["first_pitch"] = before.clone();
                candidate["first_pitch"] = before;
            }
            if decision.as_deref() == Some("retake")
                || (decision.is_none() && rank(&candidate, chase)? + 1. < rank(&v, chase)?)
            {
                v = candidate;
                from = &alt_dir;
            }
        }
        v["retake"] = json!(from != dir);
        v["before"] = original_tempo;
        // Short chase calls need intelligible numbers and directions even at speed.
        let accept = if scope == Scope::Story {
            story_ready(&v, decision.as_deref())?
        } else {
            decision.as_deref() != Some("skip")
                && !v["transcript"].as_str().unwrap_or("").is_empty()
                && (decision.is_some()
                    || (eligible(&v, chase)?
                        && v["pitch_delta"].as_f64().is_none_or(|delta| delta <= 6.)))
        };
        let mut route = index(st, &id)?;
        let sound = wav(&from.join(format!("listen/{id}.wav")), route.samples)?;
        let hash = blake3::hash(&sound).to_string();
        ensure!(v["hash"] == hash, "Изменён WAV");
        put(&target.join(format!("takes/{hash}.wav")), &sound)?;
        if v["radio32"] == true {
            // Offline audition uses the game's playback speed. Only the exact
            // decoder-sized buffer belongs in the runtime table.
            for (key, src) in [
                (&id, st.original(&id)?),
                (&hash, from.join(format!("listen/{id}.wav"))),
            ] {
                let mut bytes = std::io::Cursor::new(Vec::new());
                let spec = hound::WavSpec {
                    channels: 1,
                    sample_rate: 32000,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                };
                let mut writer = hound::WavWriter::new(&mut bytes, spec)?;
                for sample in audio::read(&src)? {
                    writer.write_sample(sample)?;
                }
                writer.finalize()?;
                put(&target.join(format!("radio/{key}.wav")), bytes.get_ref())?;
            }
        } else {
            put(
                &target.join(format!("originals/{id}.wav")),
                &wav(&st.original(&id)?, route.samples)?,
            )?;
        }
        v["accepted"] = json!(accept);
        if accept {
            route.take = Some(hash);
            routes.push(route);
        }
        list.push(v);
    }
    ensure!(
        alt.is_empty() && edits.is_empty(),
        "Есть лишние записи {edits:?}"
    );
    list.sort_by(|a, b| a["label"].as_str().cmp(&b["label"].as_str()));
    let table = Table {
        version: 1,
        entries: routes,
    };
    table.check()?;
    let body = serde_json::to_vec(&table)?;
    ensure!(body.len() as u64 <= TABLE_BYTES);
    let result = json!({"credits":credits,"count":table.entries.len(),"lines":list});
    save(&target.join("report.json"), &result)?;
    atomic(
        &target.join("index.html"),
        include_str!("police.html")
            .replacen(
                "POLICE_JSON",
                &serde_json::to_string(&result)?.replace('<', "\\u003c"),
                1,
            )
            .as_bytes(),
        true,
    )?;
    atomic(&target.join("current.json"), &body, true)?;
    println!(
        "В пакете {} из {}, потрачено {credits}",
        table.entries.len(),
        list.len()
    );
    Ok(())
}
pub(super) fn live_path(st: &Studio) -> Result<std::path::PathBuf> {
    let live = st.config.root.join("live");
    let base = st.config.root.canonicalize()?;
    for d in [&live, &live.join("takes")] {
        if d.try_exists()? {
            ensure!(
                d.canonicalize()? == base.join(d.strip_prefix(&st.config.root)?),
                "Недопустимая ссылка"
            );
        }
    }
    Ok(live)
}
pub(super) fn publish(st: &Studio, dir: &Path, mode: &str, scope: Scope) -> Result<()> {
    let live = live_path(st)?;
    let (active, rev) = Table::load(&live)?;
    let pack = dir.join("pack");
    let (delta, _) = Table::load(&pack)?;
    ensure!(!delta.entries.is_empty(), "Пакет пуст");
    let mut map: BTreeMap<_, _> = active
        .entries
        .into_iter()
        .map(|r| (r.id.clone(), r))
        .collect();
    let mut approved = if scope == Scope::Story {
        let mut jobs = read_set(st, dir, scope)?;
        let report = data(&pack.join("report.json"))?;
        let picks = dir.join("picks.json");
        let edits = if picks.try_exists()? {
            data(&picks)?
        } else {
            Value::Null
        };
        let mut approved = BTreeMap::new();
        for line in report["lines"].as_array().context("Нет отчёта")? {
            let id = crate::arg(line, "id")?;
            let metrics = jobs.remove(id).context("Неизвестная реплика")?;
            ensure!(line["hash"] == metrics["hash"] && line["key"] == metrics["key"]);
            if line["accepted"] == true {
                let choice = edits[crate::arg(&metrics, "label")?].as_str();
                ensure!(story_ready(&metrics, choice)?, "Дубль не прошёл контроль");
                approved.insert(id.to_owned(), metrics["hash"].clone());
            }
        }
        ensure!(jobs.is_empty() && approved.len() == delta.entries.len());
        approved
    } else {
        BTreeMap::new()
    };
    let mut changed = 0;
    let mut audio = Vec::new();
    let mut size = 0;
    for mut item in delta.entries {
        let id = &item.id;
        let row = st.catalog.get(id)?;
        if scope == Scope::Police {
            ensure!(police::confirmed(row), "Проверь роль");
        } else {
            ensure!(
                approved.remove(id) == Some(json!(item.take)),
                "Проверь сюжетный дубль"
            );
        }
        let mut expected = index(st, id)?;
        expected.take = item.take.clone();
        ensure!(json!(expected) == json!(item), "Изменён маршрут");
        if scope == Scope::Story {
            item.story_resume(true);
        }
        let id = &item.id;
        let hash = item.take.as_ref().context("Нет дубля")?;
        let bytes = wav(&pack.join(format!("takes/{hash}.wav")), item.samples)?;
        ensure!(blake3::hash(&bytes).to_string() == *hash);
        let dest = live.join(format!("takes/{hash}.wav"));
        let before = map.get(id);
        ensure!(
            !before.is_some_and(|b| b.scene_track()),
            "Пересечение со сценой"
        );
        if let Some(v) = before.and_then(|r| r.take.as_ref()) {
            ensure!(
                v == hash
                    && json!(before) == json!(item)
                    && bounded(&dest, bytes.len() as u64)? == bytes,
                "Конфликт {}",
                row.label
            );
            continue;
        }
        ensure!(mode != "verify", "Отсутствует {}", row.label);
        ensure!(
            st.project
                .lock()
                .unwrap()
                .get(id)
                .is_none_or(|e| !e.hidden && e.takes.is_empty() && e.trash.is_empty()),
            "В студии есть правки {}",
            row.label
        );
        size += bytes.len();
        audio.push((dest, bytes));
        changed += 1;
        map.insert(id.clone(), item);
    }
    let table = Table {
        version: 1,
        entries: map.into_values().collect(),
    };
    table.check()?;
    let bytes = serde_json::to_vec(&table)?;
    ensure!(bytes.len() as u64 <= TABLE_BYTES);
    let count = table.entries.iter().filter(|r| r.take.is_some()).count();
    println!(
        "Режим {mode} · добавить {changed} · WAV {size} байт · всего с подменой {count}, в таблице {}",
        table.entries.len()
    );
    if mode != "publish" || changed == 0 {
        return Ok(());
    }
    let backup = dir.join("backup");
    ensure!(
        !backup.join("revision.json").try_exists()?,
        "Уже есть точка отката"
    );
    let old = if rev.is_empty() {
        serde_json::to_vec(&Table {
            version: 1,
            entries: vec![],
        })?
    } else {
        let old = bounded(&live.join("current.json"), TABLE_BYTES)?;
        ensure!(blake3::hash(&old).to_string() == rev, "Изменена таблица");
        old
    };
    put(&backup.join("current.json"), &old)?;
    for (path, sound) in audio {
        put(&path, &sound)?;
    }
    let next = blake3::hash(&bytes).to_string();
    ensure!(
        Table::load(&live)?.1 == rev,
        "Таблица обновилась во время подготовки"
    );
    put(
        &backup.join("revision.json"),
        &serde_json::to_vec(&json!({"old":blake3::hash(&old).to_string(),"new":next}))?,
    )?;
    atomic(&live.join("current.json"), &bytes, true)?;
    ensure!(Table::load(&live)?.1 == next, "Сверь результат публикации");
    Ok(())
}
pub(super) fn rollback(st: &Studio, dir: &Path) -> Result<()> {
    let live = live_path(st)?;
    let backup = dir.join("backup");
    let rev = data(&backup.join("revision.json"))?;
    let old = bounded(&backup.join("current.json"), TABLE_BYTES)?;
    ensure!(
        blake3::hash(&old).to_string() == rev["old"],
        "Изменена копия"
    );
    serde_json::from_slice::<Table>(&old)?.check()?;
    ensure!(
        Table::load(&live)?.1 == rev["new"],
        "В игре уже есть более свежие правки"
    );
    atomic(&live.join("current.json"), &old, true)
}

fn one(st: &Studio, dir: &Path, t: &Trial, scope: Scope) -> Result<Value> {
    let row = st.catalog.get(&t.id)?;
    ensure!(scope.allows(row, t), "Проверь отбор");
    let base = dir.join("takes").join(&t.key);
    let meta: Value = serde_json::from_slice(&fs::read(base.with_extension("json"))?)?;
    ensure!(
        meta["job"] == json!(t)
            && meta["cost"].is_u64()
            && !base.with_extension("pending").try_exists()?,
        "Проверь списание"
    );
    let reference = st.original(&t.id)?;
    let source = audio::read(&reference)?;
    ensure!(source.len() == row.samples as usize);
    let temp = tempfile::tempdir_in(dir)?;
    let raw = temp.path().join("raw.wav");
    let radio32 = police::chase(row) && crate::chase::dispatch(&row.selector);
    let rate = if radio32 { 32 } else { 48 };
    let filter = if radio32 {
        "aresample=32000,asetrate=48000"
    } else {
        "anull"
    };
    let pcm = audio::decode(&base.with_extension("mp3"), &raw, filter, "mp3")?;
    let m = audio::measure(&pcm);
    let start = m.lead_ms.saturating_sub(35) * 48;
    let end = pcm.len() - m.tail_ms.saturating_sub(55) * 48;
    ensure!(start < end && m.peak > -50., "Пустой дубль");
    let input = &pcm[start..end];
    let span = audio::measure(&source);
    let slack = source.len().saturating_sub(input.len());
    let offset = (span.lead_ms.saturating_sub(35) * 48).min(slack);
    let room = source.len() - offset;
    let ratio = input.len() as f64 / room as f64;
    let mut fitted = input.to_vec();
    if ratio > 1.0 {
        let path = temp.path().join("trim.wav");
        audio::write(&path, input)?;
        fitted = audio::convert(
            &path,
            &temp.path().join("fit.wav"),
            &format!("atempo={ratio:.8}"),
        )?;
    }
    ensure!(!fitted.is_empty(), "Пустой звук");
    // Interpolate at most the small residual left by FFmpeg. Never truncate the tail.
    if fitted.len() > room {
        ensure!(room > 1 && fitted.len() - room <= 4800, "Проверь длину");
        let step = (fitted.len() - 1) as f64 / (room - 1) as f64;
        fitted = (0..room)
            .map(|i| {
                let p = i as f64 * step;
                let k = (p as usize).min(fitted.len() - 2);
                (fitted[k] as f64 + (fitted[k + 1] as f64 - fitted[k] as f64) * (p - k as f64))
                    .round() as i16
            })
            .collect();
    }
    let mut out = vec![0; source.len()];
    out[offset..offset + fitted.len()].copy_from_slice(&fitted);
    let levels = audio::measure(&out);
    let gain = (span.rms - levels.rms)
        .clamp(-18., 18.)
        .min(-1. - levels.peak);
    let factor = 10f64.powf(gain / 20.);
    for s in &mut out {
        *s = (f64::from(*s) * factor).round() as i16;
    }
    let path = temp.path().join("ready.wav");
    audio::write(&path, &out)?;
    let ready = wav(&path, row.samples)?;
    let hash = blake3::hash(&ready).to_string();
    let audition = if radio32 {
        let out = temp.path().join("audition.wav");
        audio::convert(&path, &out, "asetrate=32000,aresample=48000")?;
        out
    } else {
        path
    };
    let transcript = match asr::transcribe(&st.config.root.join("gigaam"), &audition, &t.text) {
        Ok(x) => x.text,
        Err(e) if e.to_string() == "GigaAM не обнаружил речь" => String::new(),
        Err(e) => return Err(e),
    };
    let words = delivery::word_match(&t.text, &transcript) * 100.;
    let after = audio::measure(&out);
    ensure!(after.peak > -50. && after.peak <= -0.8, "Проверь уровень");
    let folder = dir.join("listen");
    atomic(&folder.join(format!("{}.wav", t.id)), &ready, true)?;
    atomic(
        &folder.join(format!("{}-original.wav", t.id)),
        &fs::read(reference)?,
        true,
    )?;
    Ok(
        json!({"id":t.id,"label":row.label,"key":t.key,"voice":t.role,"kind":if scope==Scope::Story{"story"}else{police::category(row)},"tag":t.tag,"text":t.text,"ru":Draft::new(row).text,"en":row.en,"radio32":radio32,"ms":row.samples/rate,"input_ms":input.len()/rate as usize,"tempo":ratio.max(1.),"offset_ms":offset/rate as usize,"peak":after.peak,"words":words,"transcript":transcript,"hash":hash,"cost":meta["cost"]}),
    )
}
pub(super) fn mix(st: &Studio, dir: &Path, scope: Scope) -> Result<()> {
    let lock = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join("mix.lock"))?;
    lock.try_lock().context("Уже идёт сборка")?;
    let jobs = batch::jobs(dir)?;
    ensure!(
        serde_json::from_slice::<Value>(&fs::read(dir.join("locked-plan.json"))?)? == json!(jobs),
        "Изменён план"
    );
    let folder = dir.join("metrics");
    fs::create_dir_all(&folder)?;
    let mut count = 0;
    for t in jobs {
        let file = folder.join(format!("{}.json", t.key));
        if file.try_exists()? {
            continue;
        }
        let base = dir.join("takes").join(&t.key);
        if base.with_extension("pending").try_exists()?
            || !base.with_extension("json").try_exists()?
        {
            continue;
        }
        let value = one(st, dir, &t, scope).with_context(|| t.key.clone())?;
        save(&file, &value)?;
        count += 1;
        if count % 20 == 0 {
            println!("Сведено {count}");
        }
    }
    println!("Готово {count}");
    Ok(())
}
