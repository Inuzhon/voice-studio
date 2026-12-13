//! Read-only listening and explicit, local-owner retakes of verified selections.
use super::{Action, Studio};
use crate::{acting::retake, arg, audio, story_cast::valid_role};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use voice_live::{bounded, hex};

const LIMIT: u32 = 25_000;
pub(super) type Pending = Mutex<Option<(String, Arc<Order>)>>;

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Order {
    op: String,
    key: String,
    provider: String,
    scope: String,
    cap: u32,
    base: String,
    prepared: String,
    confirm: bool,
}

fn selection(root: &Path, key: &str) -> Result<PathBuf> {
    ensure!(valid_role(key), "Недопустимое имя подборки");
    let acting = root.canonicalize()?.join("acting");
    if acting.try_exists()? {
        ensure!(
            acting.is_dir() && acting.canonicalize()? == acting,
            "Неверная папка подборок"
        );
    }
    let path = acting.join(key);
    if path.try_exists()? {
        ensure!(
            path.is_dir() && path.canonicalize()? == path,
            "Неверный каталог подборки"
        );
    }
    Ok(path)
}

fn safe(path: &Path) -> Result<()> {
    ensure!(
        path.is_file() && path.canonicalize()? == path,
        "Файл подборки недоступен"
    );
    Ok(())
}

fn read(path: &Path) -> Result<Value> {
    safe(path)?;
    Ok(serde_json::from_slice(&bounded(path, 32 << 20)?)?)
}

// Never switch silently from a frozen selection to a newer live catalogue.
fn frozen(dir: &Path) -> Result<Option<Value>> {
    let source = dir.join("source");
    if !source.try_exists()? {
        return Ok(None);
    }
    ensure!(
        source.is_dir() && source.canonicalize()? == source,
        "Неверная папка исходного пакета"
    );
    let session = read(&dir.join("session.json"))?;
    let original = read(&source.join("report.json"))?;
    let base = arg(&session, "base")?;
    let revision = arg(&session, "revision")?;
    ensure!(
        hex(base, 16)
            && hex(arg(&session, "run")?, 16)
            && hex(revision, 64)
            && original["version"] == 1
            && original["run"] == base
            && original["revision"] == revision
            && original["rows"].is_array(),
        "Исходная проверка не совпадает с подборкой"
    );
    let path = source.join("current.json");
    safe(&path)?;
    let file = std::fs::File::open(path)?;
    ensure!(
        file.metadata()?.len() <= voice_live::TABLE_BYTES,
        "Слишком большой исходный пакет"
    );
    let mut digest = blake3::Hasher::new();
    digest.update_reader(file)?;
    ensure!(
        digest.finalize().to_hex().as_str() == revision,
        "Исходный пакет изменился"
    );
    Ok(Some(original))
}

struct Plan {
    digest: String,
    base: String,
    frozen: bool,
    counts: Option<(usize, usize)>,
    near: bool,
}

impl Plan {
    fn allows(&self, scope: &str) -> bool {
        if scope == "near" {
            return self.near;
        }
        self.counts.is_none_or(|(story, other)| match scope {
            "story" => story > 0,
            "other" => other > 0,
            "all" => story + other > 0,
            _ => false,
        })
    }
}

// Preview and launch use the same validated snapshot. Merely opening a new key
// must not create a directory, spend credits or alter an existing acting task.
fn plan(st: &Studio, dir: &Path) -> Result<Plan> {
    let source = frozen(dir)?;
    let frozen = source.is_some();
    let report = match source {
        Some(report) => report,
        None => {
            let current = st.pause_report(&json!({}))?;
            ensure!(current["stale"] == false, "Отчёт по паузам устарел");
            current
        }
    };
    let base = arg(&report, "run")?;
    ensure!(hex(base, 16), "Сначала проверь паузы");
    let bind = dir.join("session.json");
    let scripted = dir.join("alternatives.json").try_exists()?;
    let near = dir.join("neighbours.json").try_exists()?;
    if bind.try_exists()? {
        let session = read(&bind)?;
        ensure!(
            hex(arg(&session, "run")?, 16)
                && session["base"] == base
                && session["revision"] == report["revision"],
            "Подборка привязана к другому отчёту"
        );
    } else if !scripted && dir.try_exists()? {
        ensure!(
            std::fs::read_dir(dir)?.next().is_none(),
            "Имя подборки уже занято"
        );
    }
    let counts = if scripted {
        None
    } else {
        ensure!(!near, "Соседние реплики требуют подготовленной подборки");
        let mut story = 0;
        let mut other = 0;
        for row in report["rows"].as_array().context("Нет реплик")? {
            if row["status"] == "ready"
                || row["kind"] == "scene"
                || !row["speaker"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
                || !row["text"]
                    .as_str()
                    .is_some_and(|s| retake::valid_text(s.trim()))
            {
                continue;
            }
            if row["kind"] == "story" {
                story += 1
            } else {
                other += 1
            }
        }
        Some((story, other))
    };
    // Include the complete report, even when run and revision are unchanged.
    let mut digest = blake3::Hasher::new();
    digest.update(dir.file_name().unwrap().as_encoded_bytes());
    digest.update(&serde_json::to_vec(&report)?);
    for file in ["alternatives.json", "neighbours.json", "session.json"] {
        let path = dir.join(file);
        if path.try_exists()? {
            safe(&path)?;
            let bytes = bounded(&path, 32 << 20)?;
            digest.update(file.as_bytes());
            digest.update(&(bytes.len() as u64).to_le_bytes());
            digest.update(&bytes);
        }
    }
    Ok(Plan {
        digest: digest.finalize().to_string(),
        base: base.to_owned(),
        frozen,
        counts,
        near,
    })
}

fn spent(dir: &Path) -> Result<u32> {
    let path = dir.join("takes");
    if !path.try_exists()? {
        return Ok(0);
    }
    ensure!(
        path.is_dir() && path.canonicalize()? == path,
        "Неверная папка квитанций"
    );
    retake::total(&path)
}

fn report(dir: &Path) -> Result<Value> {
    let path = dir.join("results.json");
    if !path.try_exists()? {
        return Ok(json!({"version":1,"base":"","run":"","rows":[]}));
    }
    let mut report = read(&path)?;
    ensure!(
        report["version"] == 1 && hex(arg(&report, "base")?, 16) && hex(arg(&report, "run")?, 16),
        "Неверный отчёт перезаписи"
    );
    let session = read(&dir.join("session.json"))?;
    ensure!(
        report["run"] == session["run"] && report["base"] == session["base"],
        "Отчёт другой подборки"
    );
    let mut ids = HashSet::new();
    let rows = report["rows"].as_array_mut().context("Нет списка дублей")?;
    for row in rows.iter_mut() {
        let id = arg(row, "id")?;
        ensure!(
            hex(id, 24) && ids.insert(id.to_owned()),
            "Неверный или повторный ID"
        );
        ensure!(
            matches!(arg(row, "status")?, "ready" | "review" | "blocked"),
            "Неверный статус"
        );
        ensure!(
            if row["neighbour"] == true {
                row["previous"].is_null()
            } else {
                hex(arg(row, "previous")?, 64)
            },
            "Неверная версия дубля"
        );
        ensure!(
            row["hash"].is_null() || hex(arg(row, "hash")?, 64),
            "Неверный хеш дубля"
        );
        // Never expose local paths or provider receipts from a richer CLI report.
        if let Some(variants) = row.get_mut("variants").and_then(Value::as_array_mut) {
            variants.retain_mut(|v| {
                let Some(fields) = v.as_object_mut() else {
                    return false;
                };
                fields.retain(|field, value| {
                    matches!(
                        field.as_str(),
                        "provider"
                            | "score"
                            | "status"
                            | "reason"
                            | "text"
                            | "wordScore"
                            | "voiceScore"
                            | "emotionScore"
                    ) && (value.is_string() || value.is_number() || value.is_null())
                });
                !fields.is_empty()
            });
        }
        row.as_object_mut().unwrap().retain(|field, value| {
            if field == "variants" {
                return value.is_array();
            }
            !value.is_array()
                && !value.is_object()
                && matches!(
                    field.as_str(),
                    "id" | "label"
                        | "speaker"
                        | "kind"
                        | "previous"
                        | "status"
                        | "reason"
                        | "hash"
                        | "text"
                        | "originalText"
                        | "provider"
                        | "wordScore"
                        | "voiceScore"
                        | "emotionScore"
                        | "speed"
                        | "afterLossMs"
                        | "score"
                        | "attempts"
                        | "neighbour"
                        | "before"
                        | "after"
                )
        });
    }
    report
        .as_object_mut()
        .unwrap()
        .retain(|field, _| matches!(field.as_str(), "version" | "base" | "run" | "rows"));
    Ok(report)
}

fn listen(root: &Path, v: &Value) -> Result<Vec<u8>> {
    let dir = selection(root, arg(v, "key")?)?;
    let report = report(&dir)?;
    let id = arg(v, "id")?;
    let run = arg(v, "run")?;
    ensure!(
        hex(id, 24) && hex(run, 16) && report["run"] == run,
        "Отчёт изменился, обнови список"
    );
    let row = report["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id)
        .context("Нет реплики в подборке")?;
    let (path, expected) = match arg(v, "variant")? {
        "before" if row["neighbour"] == true => (
            root.canonicalize()?
                .join("clips")
                .join(id)
                .join("original.wav"),
            None,
        ),
        "before" => (
            root.canonicalize()?
                .join("pause-sync")
                .join(arg(&report, "base")?)
                .join(id)
                .join("before.wav"),
            Some(arg(row, "previous")?),
        ),
        "after" => (
            dir.join("listen").join(format!("{id}.wav")),
            Some(arg(row, "hash")?),
        ),
        _ => anyhow::bail!("Неизвестная дорожка"),
    };
    ensure!(
        v.get("hash").is_some_and(|hash| hash == &json!(expected)),
        "Дубль изменился, обнови список"
    );
    safe(&path)?;
    ensure!(
        path.metadata()?.len() <= u64::from(voice_live::MAX_SAMPLES) * 2 + 1024 * 1024,
        "Слишком длинная запись"
    );
    let bytes = audio::encoded(&audio::read(&path)?)?;
    if let Some(hash) = expected {
        ensure!(
            blake3::hash(&bytes).to_hex().as_str() == hash,
            "Запись изменилась после проверки"
        );
    }
    Ok(bytes)
}

impl Order {
    fn validate(&self, studio: &Studio) -> Result<PathBuf> {
        ensure!(
            self.op == "retakeRun" && self.confirm,
            "Подтверди параметры перезаписи"
        );
        ensure!(
            matches!(self.scope.as_str(), "story" | "near" | "other" | "all"),
            "Выбери группу реплик"
        );
        ensure!(
            matches!(self.provider.as_str(), "eleven" | "qwen"),
            "Выбери провайдера"
        );
        let dir = selection(&studio.config.root, &self.key)?;
        let plan = plan(studio, &dir)?;
        ensure!(
            plan.base == self.base && plan.digest == self.prepared,
            "Подборка изменилась, обнови список"
        );
        ensure!(plan.allows(&self.scope), "В группе нет подходящих реплик");
        if self.provider == "eleven" {
            ensure!(
                (1..=LIMIT).contains(&self.cap),
                "Укажи общий лимит от 1 до 25 000 кредитов"
            );
            ensure!(spent(&dir)? < self.cap, "Общий лимит кредитов уже исчерпан");
        } else {
            ensure!(self.cap == 0, "Локальная запись не требует кредитов");
        }
        Ok(dir)
    }
}

impl Studio {
    pub fn retake_report(&self, v: &Value, owner: bool) -> Result<Value> {
        let dir = selection(&self.config.root, arg(v, "key")?)?;
        let mut data = report(&dir)?;
        if owner {
            match plan(self, &dir) {
                Ok(plan) => {
                    if plan.frozen {
                        data["frozen"] = json!(plan.base);
                    }
                    data["sourceBase"] = json!(plan.base);
                    data["near"] = json!(plan.near);
                    if let Some((story, other)) = plan.counts {
                        data["counts"] = json!({"story":story, "other":other});
                        data["newSelection"] = json!(!dir.join("session.json").try_exists()?);
                    }
                    if plan.allows("all") {
                        data["prepared"] = json!(plan.digest);
                    }
                }
                Err(_) => data["blocked"] = json!(true),
            }
            data["spent"] = json!(spent(&dir).ok());
            data["limit"] = json!(LIMIT);
        }
        Ok(data)
    }

    pub fn retake_audio(&self, v: &Value) -> Result<Vec<u8>> {
        listen(&self.config.root, v)
    }

    pub fn queue_retake(&self, v: &Value) -> Result<String> {
        let order: Order =
            serde_json::from_value(v.clone()).context("Неверные параметры перезаписи")?;
        let mut current = self.retake_job.lock().unwrap();
        if let Some((key, existing)) = current.as_ref()
            && self
                .jobs
                .lock()
                .unwrap()
                .iter()
                .any(|j| j.key == *key && matches!(j.state.as_str(), "waiting" | "running"))
        {
            ensure!(
                existing.as_ref() == &order,
                "Уже идёт перезапись. Дождись завершения."
            );
            return Ok(key.clone());
        }
        order.validate(self)?;
        let provider = if order.provider == "eleven" {
            "ElevenLabs"
        } else {
            "Qwen"
        };
        let title = format!("Перезапись · {} · {provider}", order.key);
        let order = Arc::new(order);
        let key = self.enqueue("", title, Action::Retake(order.clone()))?;
        *current = Some((key.clone(), order));
        Ok(key)
    }

    pub(super) fn run_retake(
        &self,
        key: &str,
        order: &Order,
        progress: &dyn Fn(&str),
    ) -> Result<(String, PathBuf)> {
        let dir = order.validate(self)?;
        if !dir.try_exists()? {
            let parent = dir.parent().unwrap();
            std::fs::create_dir_all(parent)?;
            ensure!(parent.canonicalize()? == parent, "Неверная папка подборок");
            std::fs::create_dir(&dir)?;
        }
        let result = retake::automatic(
            self,
            &order.key,
            &order.provider,
            &order.scope,
            order.cap,
            progress,
            &|| self.stopping(key),
        );
        if self.stopping(key) {
            return Ok(("Перезапись остановлена".into(), dir));
        }
        result?;
        Ok((
            "Перезапись завершена. Сравни дубли в разделе пауз.".into(),
            dir,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::team;
    use std::fs;

    const BASE: &str = "0123456789abcdef";
    const RUN: &str = "aa11223344556677";
    const ID: &str = "1234567890abcdefabcdef01";
    const NEAR: &str = "1234567890abcdefabcdef02";
    const KEY: &str = "retake-01";

    #[test]
    fn listens_only_to_a_verified_report_and_known_variants() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let dir = selection(root, KEY)?;
        assert!(selection(root, "../bad").is_err());
        assert_eq!(report(&dir)?["rows"], json!([]));
        let before = root.join("pause-sync").join(BASE).join(ID);
        let original = root.join("clips").join(NEAR);
        fs::create_dir_all(&before)?;
        fs::create_dir_all(&original)?;
        fs::create_dir_all(dir.join("listen"))?;
        let old = audio::encoded(&[100, 200])?;
        let next = audio::encoded(&[300, 400])?;
        let previous = blake3::hash(&old).to_string();
        let hash = blake3::hash(&next).to_string();
        let wav = dir.join("listen").join(format!("{ID}.wav"));
        fs::write(&wav, &next)?;
        fs::write(before.join("before.wav"), &old)?;
        fs::write(original.join("original.wav"), &old)?;
        let row = json!({"id":ID,"status":"ready","previous":previous,"hash":hash,"receipt":"private","variants":[{"score":77,"file":"private"}]});
        let neighbour =
            json!({"id":NEAR,"status":"blocked","neighbour":true,"previous":null,"hash":null});
        let mut data =
            json!({"version":1,"base":BASE,"run":RUN,"rows":[row,neighbour],"path":"private"});
        fs::write(
            dir.join("session.json"),
            json!({"base":BASE,"run":RUN}).to_string(),
        )?;
        fs::write(dir.join("results.json"), data.to_string())?;
        assert!(!report(&dir)?.to_string().contains("private"));
        assert_eq!(report(&dir)?["rows"][0]["variants"], json!([{"score":77}]));
        let get = |id: &str, variant: &str, hash: Option<&str>| {
            listen(
                root,
                &json!({
                    "key":KEY,"run":RUN,"id":id,"variant":variant,"hash":hash,
                }),
            )
        };
        assert_eq!(get(ID, "before", Some(&previous))?, old);
        assert_eq!(get(ID, "after", Some(&hash))?, next);
        assert_eq!(get(NEAR, "before", None)?, old);
        assert!(get(NEAR, "after", None).is_err());
        assert!(get(ID, "after", Some(&previous)).is_err());
        assert!(get(ID, "../other", Some(&hash)).is_err());
        assert!(get("ffffffffffffffffffffffff", "before", None).is_err());
        fs::write(&wav, &old)?;
        assert!(get(ID, "after", Some(&hash)).is_err());
        data["rows"][1] = row;
        fs::write(dir.join("results.json"), data.to_string())?;
        assert!(report(&dir).is_err());
        Ok(())
    }

    #[test]
    fn retake_orders_are_explicit_deduplicated_and_checked_before_dispatch() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let dir = selection(root, KEY)?;
        fs::create_dir_all(dir.join("takes"))?;
        fs::create_dir_all(root.join("pause-sync"))?;
        fs::create_dir_all(root.join("live"))?;
        fs::write(root.join("live/current.json"), b"current")?;
        let revision = blake3::hash(b"current").to_string();
        fs::write(
            root.join("pause-sync/report.json"),
            json!({
                "version":1,"run":BASE,"revision":revision,"scanned":5,"rows":[
                    {"id":ID,"kind":"story","speaker":"lucia","text":"Пойдём!","status":"review"},
                    {"id":NEAR,"kind":"story","speaker":"lucia","text":"   ","status":"blocked"},
                    {"id":"000000000000000000000003","kind":"scene","speaker":"lucia","text":"Хорошо.","status":"blocked"},
                    {"id":"000000000000000000000004","kind":"catalog","speaker":"","text":"Хорошо.","status":"blocked"},
                    {"id":"000000000000000000000005","kind":"catalog","speaker":"dank","text":"Хорошо.","status":"ready"}
                ]
            })
            .to_string(),
        )?;
        let index = root.join("voices.tsv");
        fs::write(
            &index,
            concat!(
                "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k\n",
                "single\tTEST_01\t00000001\tTEST_A\tA\tТест\tTest\taudio.rpf\tbank\ta.awc\t0x01/0x02\t1\tOpus-mono\t24000\n"
            ),
        )?;
        let mut studio = Studio::for_cli(crate::catalog::Config {
            index,
            root: root.to_owned(),
            tools: voice_core::archive::Tools {
                cli: root.join("unused-cli.exe"),
                game: root.join("absent-game"),
                inspector: root.join("unused.exe"),
            },
        })?;
        // The worker is deliberately never started. No local or paid inference.
        let st = Arc::get_mut(&mut studio).unwrap();
        let (queue, _worker) = voice_jobs::Queue::open(root, || Action::PauseSync)?;
        st.jobs = queue.history();
        st.queue = queue;
        let fresh = selection(root, "retake-02")?;
        let preview = st.retake_report(&json!({"key":"retake-02"}), true)?;
        assert_eq!(preview["newSelection"], true);
        assert_eq!(preview["counts"], json!({"story":1,"other":0}));
        let mut order = json!({
            "op":"retakeRun","provider":"qwen","key":"retake-02","scope":"other","base":BASE,
            "cap":0,"confirm":true,"prepared":preview["prepared"]
        });
        assert!(st.queue_retake(&order).is_err());
        order["scope"] = json!("story");
        let job = st.queue_retake(&order)?;
        assert!(!fresh.try_exists()?);
        fs::create_dir(&fresh)?;
        fs::write(fresh.join("alternatives.json"), "{}")?;
        let changed: Order = serde_json::from_value(order)?;
        assert!(changed.validate(st).is_err());
        st.cancel_job(&job)?;
        let params = json!({"key":KEY});
        assert!(st.retake_report(&params, true)?["prepared"].is_null());
        fs::write(dir.join("alternatives.json"), "{}")?;
        let visible = st.retake_report(&params, true)?;
        assert_eq!(visible["spent"], 0);
        assert!(st.retake_report(&params, false)?.get("spent").is_none());
        let local = json!({
            "op":"retakeRun","provider":"qwen","key":KEY,"scope":"story","base":BASE,
            "cap":0,"confirm":true,"prepared":visible["prepared"]
        });
        for (k, v) in [
            ("confirm", json!(false)),
            ("cap", json!(1)),
            ("provider", json!("eleven")),
            ("scope", json!("near")),
            ("scope", json!("unknown")),
            ("text", json!("test")),
            ("key", json!("../other")),
            ("base", json!(RUN)),
            ("path", json!("forbidden")),
        ] {
            let mut bad = local.clone();
            bad[k] = v;
            assert!(st.queue_retake(&bad).is_err());
        }
        let mut paid = local.clone();
        paid["provider"] = json!("eleven");
        paid["cap"] = json!(25001);
        assert!(st.queue_retake(&paid).is_err());
        fs::write(dir.join("takes/one.mp3"), b"fixture")?;
        fs::write(dir.join("takes/one.json"), r#"{"cost":35}"#)?;
        paid["cap"] = json!(35);
        assert!(st.queue_retake(&paid).is_err());
        paid["cap"] = json!(100);
        let job = st.queue_retake(&paid)?;
        assert_eq!(st.queue_retake(&paid)?, job);
        assert!(st.queue_retake(&local).is_err());
        assert!(
            st.jobs
                .lock()
                .unwrap()
                .iter()
                .any(|j| j.key == job && j.stoppable && j.priority == -1)
        );
        st.cancel_job(&job)?;
        fs::write(dir.join("takes/two.pending"), b"fixture")?;
        assert!(st.queue_retake(&paid).is_err());
        let job = st.queue_retake(&local)?;
        fs::write(dir.join("alternatives.json"), r#"{"other":[]}"#)?;
        let order: Order = serde_json::from_value(local)?;
        assert!(order.validate(st).is_err());
        st.cancel_job(&job)?;
        Ok(())
    }

    #[test]
    fn frozen_inputs_must_match_their_bound_report_and_table() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = selection(tmp.path(), KEY)?;
        assert!(frozen(&dir)?.is_none());
        let source = dir.join("source");
        fs::create_dir_all(&source)?;
        let revision = blake3::hash(b"current").to_string();
        fs::write(source.join("current.json"), b"current")?;
        fs::write(
            source.join("report.json"),
            json!({"version":1,"run":BASE,"revision":revision,"rows":[]}).to_string(),
        )?;
        assert!(frozen(&dir).is_err());
        fs::write(
            dir.join("session.json"),
            json!({"base":BASE,"run":RUN,"revision":revision}).to_string(),
        )?;
        assert_eq!(frozen(&dir)?.unwrap()["run"], BASE);
        fs::write(source.join("current.json"), b"changed")?;
        assert!(frozen(&dir).is_err());
        Ok(())
    }

    #[test]
    fn invited_roles_can_listen_but_cannot_queue() {
        for role in ["reviewer", "editor"] {
            let author = team::Author {
                role: role.into(),
                name: "Тест".into(),
                id: role.into(),
            };
            for op in ["retakes", "retakeAudio"] {
                assert!(team::allow(&author, &json!({"op":op})).is_ok());
            }
            assert!(team::allow(&author, &json!({"op":"retakeRun"})).is_err());
        }
    }
}
