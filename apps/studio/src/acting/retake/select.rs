//! Evaluate both archived and newly generated takes. A candidate is eligible
//! only after speech recognition on its final game-clock waveform.
use super::sync::transcript as recognition;
use super::*;
use std::ops::Range;
use voice_analysis::{delivery, similarity};
use voice_core::audio;
use voice_live::Route;

struct Take {
    path: PathBuf,
    script: String,
    provider: &'static str,
}
type Choices = HashMap<String, Vec<Take>>;

fn candidates(s: &Session) -> Result<Choices> {
    let mut list = Choices::new();
    let ids: HashMap<_, _> = s
        .lines
        .iter()
        .filter(|l| l.kind != "scene" && (!l.neighbour || !l.speaker.is_empty()))
        .map(|l| (l.id.as_str(), l))
        .collect();
    let data = &s.st.config.root;
    let mut add = |id: &str, path: PathBuf, script: &str, provider| {
        if ids.contains_key(id) && path.is_file() && valid_text(script) {
            list.entry(id.to_string()).or_default().push(Take {
                path,
                script: script.into(),
                provider,
            });
        }
    };
    let mut folders = fs::read_dir(data.join("acting"))?.collect::<Result<Vec<_>, _>>()?;
    folders.sort_by_key(|f| f.file_name());
    for sub in folders {
        let dir = sub.path();
        if !dir.join("takes").is_dir() {
            continue;
        }
        for job in read_trials(&dir) {
            if let Some(l) = ids.get(job.id.as_str())
                && l.speaker.eq_ignore_ascii_case(&job.role)
            {
                let Some(key) = Path::new(&job.key)
                    .file_name()
                    .and_then(|v| v.to_str())
                    .filter(|v| *v == job.key)
                else {
                    continue;
                };
                let base = dir.join("takes").join(key);
                if let Ok(receipt) = read(&base.with_extension("json"))
                    && receipt["job"] == json!(job)
                {
                    add(
                        &job.id,
                        base.with_extension("mp3"),
                        &job.text,
                        "Архив ElevenLabs",
                    );
                }
            }
        }
    }
    if let Ok(mix) = read(&data.join("opening/mix.json")) {
        for cue in mix.as_array().into_iter().flatten() {
            let id = text(cue, "id");
            if hex(id, 24) && cue["start"] == 0 {
                add(
                    text(cue, "bank"),
                    data.join(format!("opening/raw/{id}.wav")),
                    text(cue, "text"),
                    "Архив пролога",
                );
            }
        }
    }
    if let Ok(items) = read(&s.dir.join("reuse.json")) {
        let base = data.canonicalize()?;
        for item in items.as_array().into_iter().flatten() {
            let Ok(file) = base.join(text(item, "relative")).canonicalize() else {
                continue;
            };
            if file.starts_with(&base) && file.extension().is_some_and(|e| e == "wav" || e == "mp3")
            {
                let provider = if item["provider"] == "Qwen" {
                    "Qwen"
                } else {
                    "Повтор фразы"
                };
                add(text(item, "id"), file, text(item, "text"), provider);
            }
        }
    }
    for id in ids.keys() {
        for n in 1..=8 {
            let path = s.dir.join(format!("takes/{id}-r{n}"));
            if let Ok(v) = read(&path.with_extension("json"))
                && v["job"]["id"] == *id
                && v["cost"].is_number()
            {
                add(
                    id,
                    path.with_extension("mp3"),
                    text(&v["job"], "text"),
                    "ElevenLabs",
                );
            }
            let path = s.dir.join(format!("local/{id}-q{n}"));
            if let Ok(v) = read(&path.with_extension("json")) {
                add(id, path.with_extension("wav"), text(&v, "text"), "Qwen");
            }
        }
    }
    Ok(list)
}

fn percent(score: f64) -> f64 {
    (score.clamp(0., 1.) * 1000.).round() / 10.
}

fn score(words: f64, voice: f64, emotion: f64, speed: f64, pace: f64) -> f64 {
    let rate = 1. - ((speed - 1.) / 0.25).clamp(0., 1.);
    percent(0.42 * words + 0.29 * voice + 0.12 * emotion + 0.10 * rate + 0.07 * pace)
}

struct Check<'a> {
    root: &'a Path,
    st: &'a Studio,
    reference: PathBuf,
    route: &'a Route,
    original: Vec<i16>,
    slots: Vec<Range<usize>>,
    folder: PathBuf,
    line: &'a Line,
}

// WeSpeaker pools the entire input. Long empty stretches of the Opus clock
// must not dominate its statistics. Only the encoder gets this shorter copy.
pub(super) fn speaker_audio(pcm: &[i16]) -> Vec<i16> {
    const FRAME: usize = 960;
    let power = pcm
        .chunks(FRAME)
        .map(|p| p.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / p.len() as f64)
        .collect::<Vec<_>>();
    let cutoff =
        (power.iter().copied().fold(0., f64::max) * 0.00031623).max(32768f64.powi(2) * 1e-5);
    let mut out = Vec::with_capacity(pcm.len());
    let (mut begin, mut end) = (0, 0);
    for (i, p) in power.iter().enumerate() {
        if *p < cutoff {
            continue;
        }
        let next = i * FRAME;
        if next.saturating_sub(end) >= 15 * FRAME {
            if end > 0 {
                out.extend_from_slice(&pcm[begin..end + 4 * FRAME]);
            }
            begin = next - 4 * FRAME;
        }
        end = next + FRAME;
    }
    if end == 0 {
        return Vec::new();
    }
    let tail = if pcm.len().saturating_sub(end) >= 15 * FRAME {
        end + 4 * FRAME
    } else {
        pcm.len()
    };
    out.extend_from_slice(&pcm[begin..tail]);
    out
}

fn voice(root: &Path, path: &Path, pcm: &[i16]) -> Result<Vec<f32>> {
    similarity::active(pcm)?;
    let speech = speaker_audio(pcm);
    if speech.len() == pcm.len() {
        return Ok(similarity::embedding(root, path)?.0);
    }
    let dir = tempfile::tempdir_in(root.join("pause-sync"))?;
    let sample = dir.path().join("speech.wav");
    audio::write(&sample, &speech)?;
    Ok(similarity::embedding(root, &sample)?.0)
}

impl Check<'_> {
    fn measure(&self, wav: &Path, take: &Take, rate: f64) -> Result<Value> {
        let expected = &take.script;
        let pcm = audio::read(wav)?;
        ensure!(pcm.len() == self.original.len() && (1.0..=1.250001).contains(&rate));
        let muted = pauses::silence(self.route, &self.original);
        ensure!(
            muted.iter().all(|r| pcm[r.clone()].iter().all(|x| *x == 0)),
            "Звук в паузе"
        );
        let levels = audio::measure(&pcm);
        ensure!(levels.peak <= -0.5 && levels.peak > -45.);
        let heard = recognition(self.root, wav)?;
        let matching = super::words::equivalent(expected, &heard.text);
        let words = if matching {
            1.0
        } else {
            delivery::word_match(expected, &heard.text)
        };
        let speaker = || -> Result<f64> {
            let a = voice(self.root, &self.reference, &self.original)?;
            let b = voice(self.root, wav, &pcm)?;
            Ok(similarity::cosine(&a, &b)?.max(0.))
        };
        let mood = || -> Result<f64> {
            let a = emotion::detect(self.st, &self.reference)?;
            let b = emotion::detect(self.st, wav)?;
            Ok(measure::overlap(&a, &b)? / 100.)
        };
        let vs = speaker().ok();
        let es = mood().ok();
        let active = similarity::active(&pcm).unwrap_or_default();
        let reference_ms = similarity::active(&self.original).unwrap_or(active);
        let pace = active.min(reference_ms) as f64 / active.max(reference_ms).max(1) as f64;
        let rank = score(words, vs.unwrap_or(0.), es.unwrap_or(0.), rate, pace);
        let (status, reason) = if !matching {
            ("review", "Сверить распознанные слова")
        } else if active < 240
            || pace < 0.24
            || (levels.rms - audio::measure(&self.original).rms).abs() > 7.
        {
            ("review", "Проверить длительность или громкость речи")
        } else if vs.is_none() || es.is_none() {
            ("review", "Неполная проверка голоса")
        } else if take.provider == "Qwen" && vs.unwrap_or_default() < 0.25 {
            ("review", "Проверить сходство голоса")
        } else {
            ("ready", "Текст проверен, речь вне пауз")
        };
        Ok(
            json!({"status":status,"reason":reason,"after":heard.text,"text":expected,
            "speed":rate,"score":rank,"voiceScore":vs.map(percent),"emotionScore":es.map(percent),"wordScore":percent(words),
            "speechWindow":1,"afterLossMs":0,"hash":blake3::hash(&fs::read(wav)?).to_string()}),
        )
    }

    fn fit(&self, take: &Take, temp: &Path, mode: u8) -> Result<Option<(Vec<i16>, f64)>> {
        let input = temp.join("input.wav");
        if !input.exists() {
            let format = if take.path.extension().is_some_and(|x| x == "mp3") {
                "mp3"
            } else {
                "wav"
            };
            audio::decode(&take.path, &input, "anull", format)?;
        }
        let pcm = audio::read(&input)?;
        if pcm.len() > 30 * 48000 || self.slots.is_empty() {
            return Ok(None);
        }
        let mut words = recognition(self.root, &input)?.words;
        let (mut src, pieces) = if mode == 0 {
            let src = pauses::compact(&pcm, &mut words);
            let plan = pauses::plan(&src, &words, &self.slots, 1.25);
            (src, plan)
        } else {
            let (src, cuts) = sync::tight_cuts(&pcm, &words);
            let plan = pauses::fit_cuts(&src, &cuts, &self.slots, 1.25);
            (src, plan)
        };
        let Some(pieces) = pieces else {
            return Ok(None);
        };
        let n = self.original.len();
        src.resize(src.len().max(n), 0);
        let Some((mut out, rate)) = pauses::render(temp, &src, pieces, 1.25)? else {
            return Ok(None);
        };
        ensure!(out[n..].iter().all(|&x| x == 0));
        out.truncate(n);
        let levels = audio::measure(&out);
        let db = (audio::measure(&self.original).rms - levels.rms)
            .clamp(-12., 12.)
            .min(-1. - levels.peak);
        let gain = 10f64.powf(db / 20.);
        for x in &mut out {
            *x = (f64::from(*x) * gain).round() as i16;
        }
        Ok(Some((out, rate)))
    }

    fn one(&self, take: &Take) -> Result<Value> {
        let mut h = blake3::Hasher::new();
        h.update(b"fit-retake-2");
        h.update(take.provider.as_bytes());
        h.update(&blake3::hash(&voice_live::bounded(&self.reference, 4 << 20)?).as_bytes()[..]);
        h.update(&voice_live::bounded(&take.path, 16 << 20)?);
        h.update(take.script.as_bytes());
        h.update(self.line.id.as_bytes());
        h.update(&serde_json::to_vec(self.route)?);
        let key = h.finalize();
        let saved = self.folder.join(format!("{key}.json"));
        if let Ok(data) = read(&saved) {
            let hash = text(&data, "hash");
            let matches = super::words::equivalent(&take.script, text(&data, "after"));
            if hash.is_empty()
                || hex(hash, 64)
                    && self.folder.join(format!("{hash}.wav")).is_file()
                    && (data["wordScore"] == 100.) == matches
                    && data["voiceScore"].is_number()
                    && data["emotionScore"].is_number()
            {
                if hash.is_empty() || data["speechWindow"] == 1 {
                    return Ok(data);
                }
                let file = self.folder.join(format!("{hash}.wav"));
                ensure!(blake3::hash(&voice_live::bounded(&file, 4 << 20)?).to_string() == hash);
                let mut value =
                    self.measure(&file, take, data["speed"].as_f64().context("Нет темпа")?)?;
                value["provider"] = json!(take.provider);
                save(&saved, &value)?;
                return Ok(value);
            }
        }
        let temp = tempfile::tempdir_in(&self.folder)?;
        let mut best =
            json!({"status":"blocked","reason":"Нужна более короткая запись","text":take.script});
        for mode in 0..=1 {
            let Some((out, speed)) = self.fit(take, temp.path(), mode)? else {
                continue;
            };
            let file = temp.path().join("fitted.wav");
            audio::write(&file, &out)?;
            let item = self.measure(&file, take, speed)?;
            if better(&item, &best) {
                let target = self
                    .folder
                    .join(format!("{}.wav", crate::arg(&item, "hash")?));
                if !target.is_file() {
                    fs::copy(&file, &target)?;
                }
                best = item;
            }
            if best["status"] == "ready" && best["wordScore"] == 100. && speed <= 1.12 {
                break;
            }
        }
        best["provider"] = json!(take.provider);
        save(&saved, &best)?;
        Ok(best)
    }
}
fn rank(v: &Value) -> u8 {
    match text(v, "status") {
        "ready" => 2,
        "review" => 1,
        _ => 0,
    }
}
fn better(a: &Value, b: &Value) -> bool {
    rank(a) > rank(b)
        || (rank(a) == rank(b)
            && a["score"].as_f64().unwrap_or(-1.) > b["score"].as_f64().unwrap_or(-1.))
}
fn route(s: &Session, line: &Line, prior: &mut HashMap<String, Route>) -> Result<Route> {
    let id = &line.id;
    let r: Route = if !line.neighbour {
        prior.remove(id).context("Нет исходного маршрута")?
    } else {
        let explicit = s.dir.join(format!("routes/{id}.json"));
        if explicit.exists() {
            serde_json::from_slice(&voice_live::bounded(&explicit, 2 << 20)?)?
        } else {
            voice_live::index(s.st, id)?
        }
    };
    r.check()?;
    ensure!(
        r.id == *id && r.take == line.previous,
        "Дорожка не из этой подборки"
    );
    Ok(r)
}

fn evaluate(
    s: &Session,
    line: &Line,
    takes: &[Take],
    routes: &mut HashMap<String, Route>,
) -> Result<Value> {
    let id = &line.id;
    let root = &s.st.config.root;
    let route = route(s, line, routes)?;
    let reference = if line.neighbour {
        root.join("clips").join(id).join("original.wav")
    } else {
        root.join("pause-sync")
            .join(&s.base)
            .join(id)
            .join("original.wav")
    };
    let original = audio::read(&reference)?;
    ensure!(original.len() == route.samples as usize);
    let slots = pauses::windows(&route, &original);
    let folder = s.dir.join("checks").join(id);
    fs::create_dir_all(&folder)?;
    let judge = Check {
        st: s.st,
        root,
        route: &route,
        original,
        reference,
        slots,
        folder,
        line,
    };
    let mut best = None;
    let mut seen = HashSet::new();
    let mut variants = vec![];
    for t in takes {
        let Ok(raw) = voice_live::bounded(&t.path, 16 << 20) else {
            continue;
        };
        if !seen.insert((blake3::hash(&raw), t.script.as_str())) {
            continue;
        }
        let mut item = match judge.one(t) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("{id} · {} · {e:#}", t.provider);
                continue;
            }
        };
        if let Some(old) = line.previous.as_deref()
            && old == text(&item, "hash")
        {
            item["status"] = json!("blocked");
            item["reason"] = json!("Повтор текущей записи");
        }
        if best.as_ref().is_none_or(|v| better(&item, v)) {
            best = Some(item.clone())
        }
        variants.push(item);
    }
    let mut best = best.context("Проверка всех записей завершилась ошибкой")?;
    best["attempts"] = json!(seen.len());
    best["variants"] = json!(variants);
    Ok(best)
}

fn publish_wave(s: &Session, l: &Line, item: &Value) -> Result<()> {
    if item["hash"].is_null() {
        ensure!(item["status"] != "ready");
        return Ok(());
    }
    let h = crate::arg(item, "hash")?;
    ensure!(hex(h, 64));
    let name = format!("{}.wav", l.id);
    let from = if l.kind == "scene" {
        if item["newScene"] == true {
            s.dir.join("scenes-qwen/review/listen").join(&name)
        } else {
            s.dir.join("scenes/listen").join(&name)
        }
    } else {
        s.dir.join("checks").join(&l.id).join(format!("{h}.wav"))
    };
    let bytes = voice_live::bounded(&from, 128 << 20)?;
    ensure!(
        blake3::hash(&bytes).to_string() == h,
        "Изменён проверенный звук"
    );
    let to = s.dir.join("listen").join(name);
    if !to.exists() || blake3::hash(&voice_live::bounded(&to, 128 << 20)?).to_string() != h {
        voice_live::atomic(&to, &bytes, true)?;
    }
    Ok(())
}

pub(super) fn run(s: &Session) -> Result<()> {
    check(s, &|| false, &|_| {})
}
pub(super) fn check(s: &Session, stop: &dyn Fn() -> bool, progress: &dyn Fn(&str)) -> Result<()> {
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(s.dir.join("judge.lock"))?;
    lock.try_lock().context("Уже проверяем дубли")?;
    let source = s.dir.join("source");
    let live = if source.is_dir() {
        source
    } else {
        police_pack::live_path(s.st)?
    };
    let mut routes = voice_live::Table::load(&live)?
        .0
        .entries
        .into_iter()
        .map(|r| (r.id.clone(), r))
        .collect();
    let choices = candidates(s)?;
    let mut scenes = HashMap::new();
    let file = s.dir.join("scenes/rows.json");
    if file.exists() {
        for value in read(&file)?.as_array().context("Неверный список сцен")? {
            scenes.insert(crate::arg(value, "id")?.to_owned(), value.clone());
        }
    }
    let imported = s.dir.join("scenes-qwen/review/rows.json");
    if imported.is_file() {
        for value in read(&imported)?
            .as_array()
            .context("Неверный список новых сцен")?
        {
            let key = crate::arg(value, "id")?;
            if value["status"] == "ready" && scenes.get(key).is_none_or(|old| better(value, old)) {
                let mut row = value.clone();
                row["newScene"] = json!(true);
                scenes.insert(key.to_owned(), row);
            }
        }
    }
    let reasons = s.dir.join("neighbour-status.json");
    let reasons = if reasons.exists() {
        read(&reasons)?
    } else {
        Value::Null
    };
    fs::create_dir_all(s.dir.join("listen"))?;
    let mut rows = vec![];
    let mut ready = 0;
    for line in &s.lines {
        ensure!(!stop(), "Проверка остановлена");
        let id = &line.id;
        let mut row = json!({"status":"blocked","reason":"Ещё нет нового дубля","attempts":0,"hash":null,"text":line.text});
        if line.kind == "scene" {
            if let Some(v) = scenes.remove(id) {
                ensure!(v["previous"] == json!(line.previous));
                row = v;
                if row["provider"].is_null() {
                    row["provider"] = if row["newScene"] == true {
                        json!("Qwen · сцена")
                    } else {
                        json!("Монтаж сцены")
                    };
                }
                if row["attempts"].is_null() {
                    row["attempts"] = json!(1)
                }
                if row["text"].is_null() {
                    row["text"] = json!(line.text)
                }
            } else {
                row["reason"] = json!("Разбор голосов внутри сцены");
            }
        } else if line.neighbour && line.speaker.is_empty() {
            row["reason"] = json!(
                reasons[id]
                    .as_str()
                    .unwrap_or("Нужно подтвердить персонажа или дорожку")
            );
        } else if let Some(takes) = choices.get(id) {
            match evaluate(s, line, takes, &mut routes) {
                Ok(item) => row = item,
                Err(e) => {
                    eprintln!("{id} · {e:#}");
                    row["reason"] = json!("Не удалось проверить аудио");
                }
            }
        }
        if let Err(e) = publish_wave(s, line, &row) {
            eprintln!("{id} · {e:#}");
            row["hash"] = Value::Null;
            row["status"] = json!("blocked");
            row["reason"] = json!("Файл не прошёл проверку целостности");
        }
        row["id"] = json!(id);
        row["label"] = json!(line.label);
        row["kind"] = json!(line.kind);
        row["speaker"] = json!(line.speaker);
        row["neighbour"] = json!(line.neighbour);
        row["originalText"] = json!(line.text);
        row["before"] = json!(line.before);
        row["previous"] = json!(line.previous);
        if row["status"] == "ready" {
            ready += 1;
        }
        rows.push(row);
        if rows.len() % 10 == 0 || rows.len() == s.lines.len() {
            let msg = format!(
                "Проверено {}/{} · готовы {ready}",
                rows.len(),
                s.lines.len()
            );
            progress(&msg);
            println!("{msg}");
        }
    }
    save(
        &s.dir.join("results.json"),
        &json!({"version":1,"base":s.base,"run":s.run,"rows":rows}),
    )?;
    preview::publish(s)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn padding_changes_only_the_encoder_copy() {
        let mut pcm = vec![0; 960 * 95 + 13];
        pcm[960 * 25..960 * 40].fill(2000);
        pcm[960 * 60..960 * 70].fill(-2100);
        let encoded = speaker_audio(&pcm);
        assert_eq!(encoded.len(), 960 * (15 + 10 + 16));
        assert_eq!(encoded.iter().filter(|x| **x != 0).count(), 960 * 25);
        assert_eq!(pcm.len(), 960 * 95 + 13);
        assert!(speaker_audio(&[0; 960]).is_empty());
        assert_eq!(speaker_audio(&[800; 6500]), vec![800; 6500]);
    }
    #[test]
    fn word_loss_beats_no_speaker_threshold() {
        let clean = json!({"status":"ready","score":53.});
        let wrong = json!({"status":"review","score":99.});
        let cut = json!({"status":"blocked","score":100.});
        assert!(better(&clean, &wrong));
        assert!(better(&wrong, &cut));
        assert!(!better(&cut, &clean));
        assert!(!better(&clean, &clean));
        assert!(!words::equivalent(
            "Я уверен, он сегодня уже не вернётся домой",
            "я уверен он сегодня уже точно вернется домой"
        ));
    }
    #[test]
    fn scoring_prefers_actor_and_natural_tempo() {
        let good = score(1., 0.8, 0.7, 1., 1.);
        assert!(good > score(1., 0.6, 0.7, 1., 1.));
        assert!(good > score(1., 0.8, 0.7, 1.25, 1.));
        assert!(good > score(1., 0.8, 0.7, 1., 0.6));
        assert!(good > score(1., 0.8, 0.3, 1., 1.));
        assert_eq!(score(1., 1., 1., 1., 1.), 100.);
    }
}
