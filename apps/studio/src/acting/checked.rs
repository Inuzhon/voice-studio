//! A draft stays out of the game until the exact, fitted Russian waveform
//! has been checked against the text and against silent Opus intervals.
use super::*;
use std::path::PathBuf;
use voice_analysis::{delivery, similarity};
use voice_core::audio;
use voice_live::{Table, atomic, index};
use voice_speech::asr;

pub(super) fn ranges(dir: &Path, id: &str, digest: &str) -> Result<Value> {
    let path = dir.join(format!("cuts/{id}.json"));
    if !path.try_exists()? {
        return Ok(Value::Null);
    }
    let edit: Value = serde_json::from_slice(&voice_live::bounded(&path, 32 << 10)?)?;
    ensure!(
        edit["source"] == digest,
        "Монтаж относится к другому дублю {id}"
    );
    let spans: Vec<[usize; 2]> = serde_json::from_value(edit["ranges"].clone())?;
    ensure!(!spans.is_empty(), "Пустой монтаж {id}");
    Ok(json!(spans))
}

pub(super) fn fit(
    st: &Studio,
    dir: &Path,
    id: &str,
    text: &str,
    raw: &Path,
    kind: &str,
) -> Result<Value> {
    align(st, dir, id, text, raw, kind, false)
}

fn align(
    st: &Studio,
    dir: &Path,
    id: &str,
    text: &str,
    raw: &Path,
    kind: &str,
    tight: bool,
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
    if tight {
        row["tight"] = json!(true);
    }
    if windows.is_empty() || pcm.len() > 30 * 48000 || audio::measure(&pcm).peak < -45. {
        row["reason"] = json!("source");
        return Ok(row);
    }
    let model = st.config.root.join("gigaam");
    let mut before = asr::transcribe(&model, &inp, text)?;
    row["before"] = json!(before.text);
    let edits = dir.join(format!("cuts/{id}.json"));
    let (mut src, pieces) = if kind == "mp3" && edits.try_exists()? {
        let hash = blake3::hash(&fs::read(raw)?).to_string();
        let marks: Vec<[usize; 2]> = serde_json::from_value(ranges(dir, id, &hash)?)?;
        let pieces = pauses::manual(&marks, pcm.len(), &windows, 1.25)?;
        row["ranges"] = json!(marks);
        (pcm, pieces)
    } else if tight {
        // A separate offline pass on the raw recording. No cumulative
        // acceleration and no guessing split positions from the text length.
        let (src, cuts) = super::sync::tight_cuts(&pcm, &before.words);
        let Some(pieces) = pauses::fit_cuts(&src, &cuts, &windows, 1.25) else {
            row["reason"] = json!("pace");
            return Ok(row);
        };
        (src, pieces)
    } else {
        let src = pauses::compact(&pcm, &mut before.words);
        let Some(pieces) = pauses::plan(&src, &before.words, &windows, 1.25) else {
            row["reason"] = json!("pace");
            return Ok(row);
        };
        (src, pieces)
    };
    src.resize(src.len().max(len), 0);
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

pub(super) fn check(st: &Studio, dir: &Path, tight: bool) -> Result<()> {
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
            ensure!(
                story::recorded(row, t),
                "Нет сюжетной привязки {}",
                row.label
            );
        }
        let base = dir.join("takes").join(&t.key);
        if base.with_extension("pending").try_exists()?
            || !base.with_extension("json").try_exists()?
        {
            continue;
        }
        let meta: Value = serde_json::from_slice(&fs::read(base.with_extension("json"))?)?;
        ensure!(story::receipt_matches(t, &meta["job"]) && meta["cost"].is_u64());
        let file = folder.join(format!("{id}.json"));
        let src = base.with_extension("mp3");
        let digest = blake3::hash(&fs::read(&src)?).to_string();
        let desired = ranges(dir, id, &digest)?;
        let cached = if file.try_exists()? {
            let prev: Value = serde_json::from_slice(&fs::read(&file)?)?;
            ensure!(prev["source"] == digest && prev["text"] == t.text);
            ensure!(
                (prev["tight"] == true) == tight,
                "Для другого монтажа нужна отдельная подборка"
            );
            (prev["ranges"] == desired).then_some(prev)
        } else {
            None
        };
        let data = if let Some(report) = cached {
            report
        } else {
            if !voice_live::index_path(st, id)?.try_exists()? {
                continue;
            }
            let mut item = match align(st, dir, id, &t.text, &src, "mp3", tight) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("{id} {err:#}");
                    continue;
                }
            };
            ensure!(
                item["ranges"] == desired,
                "Монтаж изменился во время проверки {id}"
            );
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

// Keep the same acceptance rules for a live update and a standalone pack.
// Only retain signatures when adding batches to a large streaming index.
#[derive(Default)]
struct Seen {
    ids: HashSet<String>,
    hashes: HashSet<blake3::Hash>,
}

impl Seen {
    fn new(table: &Table) -> Result<Self> {
        let mut seen = Self::default();
        for r in &table.entries {
            seen.ids.insert(r.id.clone());
            seen.hashes.insert(Self::signature(r)?);
        }
        Ok(seen)
    }

    fn signature(r: &voice_live::Route) -> Result<blake3::Hash> {
        Ok(blake3::hash(&serde_json::to_vec(&r.packets)?))
    }
}

fn accepted(
    st: &Studio,
    dir: &Path,
    seen: &mut Seen,
    mut add: impl FnMut(voice_live::Route, PathBuf) -> Result<()>,
) -> Result<(usize, usize)> {
    let jobs = batch::jobs(dir)?;
    ensure!(
        json!(jobs) == serde_json::from_slice::<Value>(&fs::read(dir.join("locked-plan.json"))?)?
    );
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
        if seen.ids.contains(id) {
            duplicate += 1;
            continue;
        }
        let mut r = index(st, id)?;
        if !seen.hashes.insert(Seen::signature(&r)?) {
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
        r.take = Some(hash);
        r.story_resume(true);
        seen.ids.insert(id.clone());
        add(r, path)?;
        count += 1;
    }
    Ok((count, duplicate))
}

// An ASR pass is only a candidate. The owner pins the exact fitted audio
// they listened to. A new render for the same line cannot inherit approval.
fn approvals(input: &str) -> Result<Vec<(&str, &str)>> {
    let mut rows = input.trim_start_matches('\u{feff}').lines();
    ensure!(
        rows.next() == Some("id\thash"),
        "В approved.tsv нужны колонки id и hash"
    );
    let mut seen = HashSet::new();
    let mut out = vec![];
    for row in rows {
        let (id, hash) = row
            .split_once('\t')
            .context("Нужны идентификатор и хеш дубля")?;
        ensure!(
            voice_live::hex(id, 24) && voice_live::hex(hash, 64) && seen.insert(id),
            "Проверь идентификаторы и хеши в approved.tsv"
        );
        out.push((id, hash));
    }
    ensure!(!out.is_empty(), "Отметь прослушанные дубли в approved.tsv");
    Ok(out)
}

fn approved_report(v: &Value, id: &str, text: &str, key: &str, hash: &str) -> Result<()> {
    ensure!(voice_live::hex(key, 64));
    ensure!(
        v["ok"] == true
            && v["reason"] == "pass"
            && v["id"] == id
            && v["key"] == key
            && v["hash"] == hash
            && v["engine"] == voice_engine::qwen::Variant::LargeCuda.name()
            && v["seed"] == u32::from_str_radix(&key[..8], 16)?
            && v["text"] == text,
        "Черновик {id} изменился или не прошёл проверку"
    );
    let expected = asr::words(text);
    ensure!(
        !expected.is_empty()
            && asr::words(crate::arg(v, "before")?) == expected
            && asr::words(crate::arg(v, "after")?) == expected,
        "Текст {id} не совпадает с проверкой GigaAM"
    );
    let score: similarity::Score = serde_json::from_value(v["similarity"].clone())?;
    ensure!(
        score.active_ms >= 900
            && (0.45..=1.).contains(&score.cosine)
            && score.second.is_none_or(|s| (0.30..=1.).contains(&s))
            && v["speed"]
                .as_f64()
                .is_some_and(|s| (1.0..=1.25).contains(&s)),
        "Проверь голос и темп {id}"
    );
    Ok(())
}

fn approved_drafts(
    st: &Studio,
    folder: &Path,
    seen: &mut Seen,
    pack: &mut voice_live::stream::Export,
) -> Result<(usize, usize)> {
    let dir = folder.join("drafts");
    ensure!(dir.canonicalize()? == dir, "Подмена каталога черновиков");
    let approvals_path = dir.join("approved.tsv");
    let input = voice_live::bounded(&approvals_path, 20 << 20)
        .context("Укажи вручную одобренные дубли в drafts/approved.tsv")?;
    let choices = approvals(std::str::from_utf8(&input)?)?;
    let queue = folder.join("local.tsv");
    let local = if queue.try_exists()? {
        Some(fs::read_to_string(queue)?)
    } else {
        None
    };
    let imports = local
        .as_deref()
        .map(drafts::replacements)
        .transpose()?
        .unwrap_or_default();
    let project = st.project.lock().unwrap();
    let view = st.speakers.lock().unwrap().view(&project);
    let cast = roster(st, &view)?;
    let mut added = 0;
    for &(id, hash) in &choices {
        let row = st.catalog.get(id)?;
        let name = view.labels.get(id).map_or("", |s| s.name.as_str());
        let text = Draft::new(row).text;
        let text = text.trim();
        ensure!(
            row.status == "single"
                && drafts::current(project.get(id), imports.get(id), text)
                && cast[name]["eleven"] != true,
            "Для {id} есть другие правки или назначен голос ElevenLabs"
        );
        let original = st.folder(id)?.join("original.wav");
        let orig_hash = blake3::hash(&voice_live::bounded(&original, 32 << 20)?);
        let key =
            blake3::hash(format!("qwen-17-v1:{id}:{orig_hash}:{text}").as_bytes()).to_string();
        let done: String =
            serde_json::from_slice(&voice_live::bounded(&dir.join(format!("{id}.done")), 1024)?)?;
        ensure!(done == key, "Образец или текст {id} изменился");
        let v: Value = serde_json::from_slice(&voice_live::bounded(
            &dir.join(format!("{key}.json")),
            2 << 20,
        )?)?;
        approved_report(&v, id, text, &key, hash)?;
        let raw = voice_live::bounded(&dir.join(format!("{key}.wav")), 32 << 20)?;
        ensure!(
            v["source"] == blake3::hash(&raw).to_string(),
            "Изменился исходный дубль {id}"
        );
        let mut r = index(st, id)?;
        let path = dir.join(format!("listen/{id}.wav"));
        let mut pcm = audio::read(&path)?;
        ensure!(
            pcm.len() == r.samples as usize
                && similarity::active(&pcm)? >= 900
                && audio::measure(&pcm).peak <= -0.8,
            "Проверь сигнал {id}"
        );
        let orig = audio::read(&original)?;
        ensure!(orig.len() == pcm.len());
        for win in pauses::windows(&r, &orig) {
            pcm[win].fill(0);
        }
        ensure!(pcm.iter().all(|&x| x == 0), "Речь попала в паузу {id}");
        if seen.ids.contains(id) || !seen.hashes.insert(Seen::signature(&r)?) {
            continue;
        }
        r.take = Some(hash.to_owned());
        r.story_resume(true);
        pack.append(&r, Some(&path))?;
        seen.ids.insert(id.to_owned());
        added += 1;
    }
    ensure!(
        voice_live::bounded(&approvals_path, 20 << 20)? == input,
        "Список одобренных дублей изменился"
    );
    Ok((added, choices.len() - added))
}

fn selected_import(entry: &crate::catalog::Entry) -> Option<&crate::catalog::Take> {
    let id = entry.selected.as_deref()?;
    if entry.hidden || !entry.takes.iter().any(|t| t.imported.is_some()) {
        return None;
    }
    entry.takes.iter().find(|t| t.id == id)
}

/// Keep published voices and approved batches ahead of the import. Use the
/// current selection, including a subsequently approved studio replacement.
fn append_imports(
    st: &Studio,
    seen: &mut Seen,
    pack: &mut voice_live::stream::Export,
) -> Result<()> {
    let project = st.project.lock().unwrap();
    let (mut added, mut skipped) = (0, 0);
    for (id, entry) in project.iter() {
        let Some(take) = selected_import(entry) else {
            continue;
        };
        if seen.ids.contains(id) {
            skipped += 1;
            continue;
        }
        let mut route = index(st, id).with_context(|| format!("Проверь индекс оригинала {id}"))?;
        if !seen.hashes.insert(Seen::signature(&route)?) {
            skipped += 1;
            continue;
        }
        let path = st.take_path(id, &take.id, false)?;
        let bytes = voice_live::bounded(&path, u64::from(route.samples) * 2 + 44)?;
        let hash = blake3::hash(&bytes).to_string();
        if let Some(marker) = &take.imported {
            let row = st.catalog.get(id)?;
            ensure!(
                marker.archive == row.archive
                    && marker.selector == row.selector
                    && marker.stream == row.stream
                    && take.id == hash[..32],
                "Импортированный дубль {id} изменился"
            );
        }
        route.take = Some(hash);
        route.story_resume(true);
        pack.append(&route, Some(&path))?;
        seen.ids.insert(id.clone());
        added += 1;
    }
    println!("Импорт · добавлено {added}, совпадений {skipped}");
    Ok(())
}

pub(super) fn export(st: &Studio, dir: &Path, args: &[String]) -> Result<()> {
    let cache = matches!(args, [only] if only == "--cache");
    let write = cache || args.last().is_some_and(|s| s == "--write");
    let batches = &args[..args.len() - usize::from(write)];
    let acting = st.config.root.canonicalize()?.join("acting");
    ensure!(
        dir.canonicalize()? == acting.join(dir.file_name().context("Нет имени выпуска")?),
        "Подмена каталога выпуска"
    );
    let staging = if cache {
        Some(tempfile::tempdir_in(dir)?)
    } else {
        None
    };
    let dest = staging
        .as_ref()
        .map_or(dir, tempfile::TempDir::path)
        .join("stream");
    let live = super::police_pack::live_path(st)?;
    let (mut table, rev) = Table::load(&live)?;
    let imports = batches.iter().any(|arg| arg == "--imports");
    if imports {
        let project = st.project.lock().unwrap();
        table.entries.retain(|route| {
            route.take.is_some() || project.get(&route.id).and_then(selected_import).is_none()
        });
    }
    let mut pack = voice_live::stream::Export::new(write.then_some(dest.as_path()))?;
    pack.table(&table, &live)?;
    if !batches.is_empty() {
        let mut seen = Seen::new(&table)?;
        let mut args = batches.iter();
        while let Some(arg) = args.next() {
            if arg == "--imports" {
                continue;
            }
            let drafts = arg == "--drafts";
            let batch = if drafts {
                args.next().context("Укажи подборку после --drafts")?
            } else {
                arg
            };
            ensure!(
                valid_role(batch) && !batch.starts_with("--"),
                "Укажи название проверенной подборки, затем --write для выпуска"
            );
            let folder = acting.join(batch);
            ensure!(
                folder.canonicalize()? == folder,
                "Подмена каталога подборки"
            );
            let (n, d) = if drafts {
                approved_drafts(st, &folder, &mut seen, &mut pack)?
            } else {
                accepted(st, &folder, &mut seen, |r, path| {
                    pack.append(&r, Some(&path))
                })?
            };
            println!("{batch} · добавлено {n}, совпадений {d}");
        }
        if imports {
            append_imports(st, &mut seen, &mut pack)?;
        }
    }
    ensure!(
        Table::load(&live)?.1 == rev,
        "Исходный пакет изменился во время проверки"
    );
    let stats = pack.finish()?;
    println!(
        "Маршрутов {}, дублей {}, пакетов Opus {} · PCM {} байт, префиксы {} байт, индекс {} байт",
        stats.routes,
        stats.takes,
        stats.packets,
        stats.pcm_bytes,
        stats.prefix_bytes,
        stats.index_bytes
    );
    if let Some(hash) = stats.index {
        if cache {
            let name = format!("{hash}.bin");
            let index = dest.join("indices").join(&name);
            let persisted = live.join("indices").join(name);
            fs::create_dir_all(live.join("indices"))?;
            if !persisted.try_exists()? {
                fs::hard_link(&index, &persisted)?;
            }
            ensure!(
                blake3::Hasher::new()
                    .update_reader(fs::File::open(&persisted)?)?
                    .finalize()
                    .to_string()
                    == hash
            );
            ensure!(
                blake3::hash(&voice_live::bounded(
                    &live.join("current.json"),
                    voice_live::TABLE_BYTES
                )?)
                .to_string()
                    == rev
            );
            let marker = json!({"version":2,"index":hash,"source":rev});
            atomic(
                &live.join("stream.json"),
                &serde_json::to_vec(&marker)?,
                true,
            )?;
            println!("Индекс подключён к редакции {rev}");
            return Ok(());
        }
        println!(
            "{} · индекс {hash}, жёстких ссылок {}",
            dest.display(),
            stats.linked
        );
    } else {
        println!("Проверка завершена. Для выпуска добавь --write");
    }
    Ok(())
}

pub(super) fn install(st: &Studio, dir: &Path, apply: bool) -> Result<()> {
    let live = super::police_pack::live_path(st)?;
    let (mut table, rev) = Table::load(&live)?;
    let backup = dir.join("backup");
    ensure!(!backup.join("revision.json").try_exists()?);
    let mut files: Vec<(PathBuf, PathBuf)> = vec![];
    let (count, duplicate) = accepted(st, dir, &mut Seen::new(&table)?, |r, path| {
        let hash = r.take.as_ref().context("Нет контрольной суммы WAV")?;
        files.push((path, live.join(format!("takes/{hash}.wav"))));
        table.entries.push(r);
        Ok(())
    })?;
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_cut_belongs_only_to_its_original_recording() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let id = "a".repeat(24);
        let hash = "b".repeat(64);
        let spans = json!([[17, 325]]);
        assert!(ranges(root, &id, &hash)?.is_null());
        fs::create_dir(root.join("cuts"))?;
        let file = root.join(format!("cuts/{id}.json"));
        save(&file, &json!({"source":hash,"ranges":spans}))?;
        assert_eq!(ranges(root, &id, &hash)?, spans);
        assert!(ranges(root, &id, &"c".repeat(64)).is_err());
        save(&file, &json!({"source":hash,"ranges":[]}))?;
        assert!(ranges(root, &id, &hash).is_err());
        Ok(())
    }

    #[test]
    fn approval_is_explicit_and_versioned() -> Result<()> {
        let id = "d".repeat(24);
        let hash = "c".repeat(64);
        let row = format!("{id}\t{hash}");
        let header = "id\thash\n";
        for bad in [
            String::new(),
            header.to_owned(),
            row.clone(),
            format!("{header}{row}\n{row}"),
            format!("{header}../x\t{hash}"),
            format!("{header}{id}\tok"),
        ] {
            assert!(approvals(&bad).is_err());
        }
        let data = format!("\u{feff}id\thash\r\n{row}\r\n");
        assert_eq!(approvals(&data)?, vec![(id.as_str(), hash.as_str())]);
        Ok(())
    }
    #[test]
    fn stale_or_failed_candidate_stays_out() -> Result<()> {
        let id = "a".repeat(24);
        let hash = "b".repeat(64);
        let key = "0".repeat(64);
        let text = "Хорошая погода";
        let v = json!({"ok":true,"reason":"pass","id":id,"hash":hash,"key":key,"seed":0,
            "engine":voice_engine::qwen::Variant::LargeCuda.name(),
            "before":text,"after":text,"text":text,"speed":1.1,
            "similarity":{"version":"sample","cosine":0.55,"second":0.45,"active_ms":1800}});
        let check = |v: &Value| approved_report(v, &id, text, &key, &hash);
        check(&v)?;
        for (path, bad) in [
            ("/ok", json!(false)),
            ("/reason", json!("voice")),
            ("/hash", json!("0".repeat(64))),
            ("/before", json!("Привет")),
            ("/after", json!("Погода")),
            ("/speed", json!(1.26)),
            ("/similarity/cosine", json!(0.42)),
            ("/similarity/second", json!(0.2)),
            ("/similarity/active_ms", json!(200)),
        ] {
            let mut item = v.clone();
            *item.pointer_mut(path).unwrap() = bad;
            assert!(check(&item).is_err(), "{path}");
        }
        Ok(())
    }
}
