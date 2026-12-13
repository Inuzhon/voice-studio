//! Keep the last complete report available while the worker prepares a new one.
use super::{Action, Studio};
use crate::{arg, audio};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};
use voice_live::hex;

#[derive(Default)]
pub(super) struct Pauses {
    job: Mutex<Option<String>>,
    // Audio requests reuse the validated ID index, without parsing thousands
    // of rows or hashing the entire live catalogue on each click.
    cache: Mutex<Option<Arc<Snapshot>>>,
}

#[derive(Deserialize)]
struct Report {
    version: u32,
    run: String,
    revision: String,
    scanned: usize,
    rows: Vec<Value>,
}

struct Snapshot {
    stamp: (SystemTime, u64),
    report: Report,
    index: HashMap<String, usize>,
}

fn revision(root: &Path) -> Result<String> {
    let path = root.canonicalize()?.join("live").join("current.json");
    ensure!(path.canonicalize()? == path, "Неверный каталог подмены");
    let file = fs::File::open(path)?;
    ensure!(
        file.metadata()?.len() <= voice_live::TABLE_BYTES,
        "Пакет слишком большой"
    );
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(file)?;
    Ok(hasher.finalize().to_hex().to_string())
}

impl Pauses {
    fn snapshot(&self, root: &Path) -> Result<Option<Arc<Snapshot>>> {
        let path = root.canonicalize()?.join("pause-sync").join("report.json");
        let mut cache = self.cache.lock().unwrap();
        if !path.try_exists()? {
            *cache = None;
            return Ok(None);
        }
        ensure!(path.canonicalize()? == path, "Неверный каталог отчёта");
        let file = fs::File::open(path)?;
        let info = file.metadata()?;
        let stamp = (info.modified()?, info.len());
        if let Some(snapshot) = cache.as_ref()
            && snapshot.stamp == stamp
        {
            return Ok(Some(snapshot.clone()));
        }
        ensure!(
            info.is_file() && info.len() <= 64 * 1024 * 1024,
            "Неверный размер отчёта по паузам"
        );
        let report: Report = serde_json::from_reader(std::io::BufReader::new(file))?;
        ensure!(
            report.version == 1 && hex(&report.run, 16) && hex(&report.revision, 64),
            "Неизвестный формат отчёта по паузам"
        );
        let mut index = HashMap::with_capacity(report.rows.len());
        for (i, row) in report.rows.iter().enumerate() {
            let id = arg(row, "id")?;
            ensure!(
                hex(id, 24) && index.insert(id.to_owned(), i).is_none(),
                "Неверный или повторный ID в отчёте"
            );
        }
        let snapshot = Arc::new(Snapshot {
            stamp,
            report,
            index,
        });
        *cache = Some(snapshot.clone());
        Ok(Some(snapshot))
    }

    fn report(&self, root: &Path, v: &Value) -> Result<Value> {
        let id = v.get("id").map(|_| arg(v, "id")).transpose()?;
        ensure!(id.is_none_or(|id| hex(id, 24)), "Неверный ID реплики");
        let Some(snapshot) = self.snapshot(root)? else {
            return Ok(
                json!({"version":1,"run":"","revision":"","scanned":0,"rows":[],"stale":false}),
            );
        };
        let report = &snapshot.report;
        // Even when the report hasn't changed the game package can be replaced
        // independently. Missing or unreadable manifests never count as current.
        let stale = revision(root).ok().as_ref() != Some(&report.revision);
        let mut value = json!({
            "version":report.version, "run":report.run, "revision":report.revision,
            "scanned":report.scanned, "stale":stale,
        });
        value["rows"] = Value::Array(match id {
            Some(id) => snapshot
                .index
                .get(id)
                .map(|&i| vec![report.rows[i].clone()])
                .unwrap_or_default(),
            None => report.rows.clone(),
        });
        Ok(value)
    }

    fn audio(&self, root: &Path, v: &Value) -> Result<Vec<u8>> {
        let run = arg(v, "run")?;
        let id = arg(v, "id")?;
        let variant = arg(v, "variant")?;
        ensure!(
            hex(run, 16)
                && hex(id, 24)
                && matches!(
                    variant,
                    "original" | "before" | "beforeGame" | "after" | "afterGame"
                ),
            "Неверные параметры прослушивания"
        );
        let snapshot = self.snapshot(root)?.context("Сначала проверь паузы")?;
        ensure!(run == snapshot.report.run, "Отчёт изменился, обнови список");
        let row = &snapshot.report.rows[*snapshot.index.get(id).context("Нет реплики в отчёте")?];
        let expected = match variant {
            "before" => Some(arg(row, "previous")?),
            "after" => Some(arg(row, "hash")?),
            "afterGame" => {
                ensure!(row["hash"].is_string(), "Нет нового дубля");
                None
            }
            _ => None,
        };
        let path = root
            .canonicalize()?
            .join("pause-sync")
            .join(run)
            .join(id)
            .join(format!("{variant}.wav"));
        ensure!(
            path.is_file()
                && path.canonicalize()? == path
                && path.metadata()?.len() <= u64::from(voice_live::MAX_SAMPLES) * 2 + 1024 * 1024,
            "Вариант недоступен"
        );
        // Return only validated mono PCM, never arbitrary file bytes or WAV metadata.
        let bytes = audio::encoded(&audio::read(&path)?)?;
        if let Some(hash) = expected {
            ensure!(
                blake3::hash(&bytes).to_hex().as_str() == hash,
                "Дубль изменился после проверки"
            );
        }
        Ok(bytes)
    }
}

impl Studio {
    pub fn pause_report(&self, v: &Value) -> Result<Value> {
        self.pauses.report(&self.config.root, v)
    }

    pub fn pause_audio(&self, v: &Value) -> Result<Vec<u8>> {
        self.pauses.audio(&self.config.root, v)
    }

    pub fn queue_pauses(&self) -> Result<String> {
        // A refresh, double-click or second tab should attach to the same job.
        let mut current = self.pauses.job.lock().unwrap();
        if let Some(key) = current.as_ref()
            && self
                .jobs
                .lock()
                .unwrap()
                .iter()
                .any(|j| j.key == *key && matches!(j.state.as_str(), "waiting" | "running"))
        {
            return Ok(key.clone());
        }
        let key = self.enqueue("", "Синхронизация по паузам".into(), Action::PauseSync)?;
        *current = Some(key.clone());
        Ok(key)
    }

    pub(super) fn run_pauses(
        &self,
        key: &str,
        progress: &dyn Fn(&str),
    ) -> Result<(String, PathBuf)> {
        let dir = self.config.root.join("pause-sync");
        let result = crate::acting::sync::run(self, progress, &|| self.stopping(key));
        if self.stopping(key) {
            return Ok(("Синхронизация остановлена".into(), dir));
        }
        result?;
        let snapshot = self
            .pauses
            .snapshot(&self.config.root)?
            .context("Нет отчёта по паузам")?;
        Ok((
            format!(
                "Проверено дублей · {} · в отчёте {}",
                snapshot.report.scanned,
                snapshot.report.rows.len()
            ),
            dir,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::team;

    const ID: &str = "0123456789abcdef01234567";
    const OTHER: &str = "ffffffffffffffffffffffff";
    const RUN: &str = "12abcd3456789abc";

    fn write_report(root: &Path, rows: Value) -> Result<()> {
        fs::create_dir_all(root.join("live"))?;
        fs::create_dir_all(root.join("pause-sync"))?;
        fs::write(root.join("live/current.json"), b"current")?;
        let data = json!({
            "version":1,"run":RUN, "scanned":4000,
            "rows":rows, "revision":revision(root)?,
        });
        fs::write(
            root.join("pause-sync/report.json"),
            serde_json::to_vec(&data)?,
        )?;
        Ok(())
    }

    #[test]
    fn pause_report_tracks_live_changes_and_indexes_large_reports() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let pauses = Pauses::default();
        let empty = pauses.report(root, &json!({}))?;
        assert_eq!(empty["rows"], json!([]));
        assert_eq!(empty["run"], "");
        assert_eq!(empty["stale"], false);
        let rows: Vec<_> = (0..4000)
            .map(|i| json!({"id":format!("{i:024x}"),"label":format!("Линия {i}")}))
            .collect();
        write_report(root, json!(rows))?;
        let report = pauses.report(root, &json!({}))?;
        assert_eq!(report["rows"].as_array().unwrap().len(), 4000);
        assert_eq!(report["stale"], false);
        let one = json!({"id":rows[3999]["id"]});
        assert_eq!(pauses.report(root, &one)?["rows"], json!([rows[3999]]));
        assert_eq!(pauses.report(root, &json!({"id":ID}))?["rows"], json!([]));
        assert!(pauses.report(root, &json!({"id":".."})).is_err());
        fs::write(root.join("live/current.json"), b"changed")?;
        assert_eq!(pauses.report(root, &one)?["stale"], true);
        write_report(root, json!([{"id":ID},{"id":ID}]))?;
        assert!(pauses.report(root, &one).is_err());
        Ok(())
    }

    #[test]
    fn pause_audio_validates_run_membership_variant_and_wave() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let pauses = Pauses::default();
        let bytes = audio::encoded(&[1, 2, 3, 4])?;
        let hash = blake3::hash(&bytes).to_string();
        write_report(root, json!([{"id":ID,"previous":hash,"hash":hash}]))?;
        let base = root.join("pause-sync").join(RUN);
        fs::create_dir_all(base.join(ID))?;
        fs::create_dir_all(base.join(OTHER))?;
        fs::write(base.join(OTHER).join("before.wav"), &bytes)?;
        let get = |run: &str, id: &str, variant: &str| {
            pauses.audio(root, &json!({"id":id,"run":run,"variant":variant}))
        };
        for variant in ["before", "after", "beforeGame", "afterGame", "original"] {
            fs::write(base.join(ID).join(format!("{variant}.wav")), &bytes)?;
            assert_eq!(get(RUN, ID, variant)?, bytes);
        }
        assert!(get(RUN, OTHER, "before").is_err());
        assert!(get("1122334455667788", ID, "before").is_err());
        assert!(get(RUN, ID, "../before").is_err());
        assert!(get(RUN, "..", "before").is_err());
        audio::write(&base.join(ID).join("after.wav"), &[5, 6, 7, 8])?;
        assert!(get(RUN, ID, "after").is_err());
        fs::write(base.join(ID).join("after.wav"), b"invalid")?;
        assert!(get(RUN, ID, "after").is_err());
        // A report change must invalidate the audio index even if old files remain.
        write_report(root, json!([{"id":OTHER,"previous":hash}]))?;
        assert!(get(RUN, ID, "before").is_err());
        assert_eq!(get(RUN, OTHER, "before")?, bytes);
        Ok(())
    }

    #[test]
    fn pause_http_routes_return_audio_and_deduplicate_pending_jobs() -> Result<()> {
        use tiny_http::{Header, Method, TestRequest};
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let index = root.join("voices.tsv");
        fs::write(
            &index,
            concat!(
                "status\twave\tstream\tlabel\tspeaker_hint\tru\ten\tarchive\tbank\tcontainer\tselector\tstreams\tformat\tsamples48k\n",
                "single\tTEST_01\t00000001\tTEST_A\tA\tТест\tTest\taudio.rpf\tbank\ta.awc\t0x01/0x02\t1\tOpus-mono\t24000\n",
            ),
        )?;
        let mut studio = Studio::for_cli(crate::catalog::Config {
            index,
            root: root.to_owned(),
            tools: voice_core::archive::Tools {
                cli: root.join("unused-cli.exe"),
                game: root.join("absent-game"),
                inspector: root.join("unused-victory.exe"),
            },
        })?;
        // Keep the worker suspended. No real catalogue, models or GPU needed.
        let st = Arc::get_mut(&mut studio).unwrap();
        let (queue, _worker) = voice_jobs::Queue::open(root, || Action::PauseSync)?;
        st.jobs = queue.history();
        st.queue = queue;
        let access = team::Access::new(root, false, 7642)?;
        let host = "127.0.0.1:7642";
        let token = access.page_token(host.parse()?, host)?;
        let post = |body: &'static str| {
            let mut request = TestRequest::new()
                .with_method(Method::Post)
                .with_path("/api")
                .with_header(Header::from_bytes("Host", host).unwrap())
                .with_header(Header::from_bytes("X-Session", token).unwrap())
                .with_body(body)
                .into();
            crate::handle(&mut request, st, &access)
        };
        let bytes = audio::encoded(&[1, 2, 3, 4])?;
        write_report(
            root,
            json!([{"id":ID,"previous":blake3::hash(&bytes).to_string()}]),
        )?;
        let dir = root.join("pause-sync").join(RUN).join(ID);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("before.wav"), &bytes)?;
        let (mime, report) = post(r#"{"op":"pauses"}"#)?;
        assert_eq!(mime, "application/json");
        assert_eq!(serde_json::from_slice::<Value>(&report)?["run"], RUN);
        let (mime, wav) = post(
            r#"{"op":"pauseAudio","id":"0123456789abcdef01234567","run":"12abcd3456789abc","variant":"before"}"#,
        )?;
        assert_eq!(mime, "audio/wav");
        assert_eq!(wav, bytes);
        let enqueue = || -> Result<String> {
            let (_, bytes) = post(r#"{"op":"pauseRun"}"#)?;
            Ok(serde_json::from_slice(&bytes)?)
        };
        let first = enqueue()?;
        assert_eq!(enqueue()?, first);
        {
            let jobs = st.jobs.lock().unwrap();
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs[0].priority, -1);
            assert!(jobs[0].stoppable);
        }
        st.cancel_job(&first)?;
        assert_ne!(enqueue()?, first);
        Ok(())
    }

    #[test]
    fn pause_permissions_limit_local_compute_to_owner() {
        for role in ["reviewer", "editor", "owner"] {
            let author = team::Author {
                role: role.into(),
                name: "Тест".into(),
                id: role.into(),
            };
            for op in ["pauses", "pauseAudio"] {
                assert!(team::allow(&author, &json!({"op":op})).is_ok());
            }
            assert_eq!(
                team::allow(&author, &json!({"op":"pauseRun"})).is_ok(),
                role == "owner"
            );
        }
    }
}
