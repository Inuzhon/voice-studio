//! Single-worker scheduling and restart-safe job history.
//! Payloads never leave memory. Only queued background analysis can be reconstructed.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak, mpsc},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const CAPACITY: usize = 100;
const HISTORY: usize = CAPACITY * 2;

#[derive(Serialize, Clone)]
pub struct Job {
    pub winner: Option<String>,
    pub stoppable: bool,
    pub stop_requested: bool,
    pub key: String,
    pub line: String,
    pub title: String,
    pub state: String,
    pub message: String,
    pub path: Option<PathBuf>,
    pub created: u64,
    pub priority: i8,
    pub attempts: u8,
    #[serde(skip)]
    recover: bool,
}

impl Job {
    fn active(&self) -> bool {
        matches!(self.state.as_str(), "waiting" | "running")
    }
}

pub struct Task<T> {
    pub key: String,
    pub line: String,
    pub action: T,
}

#[derive(Clone, Copy, Default)]
pub struct Policy {
    pub priority: i8,
    pub stoppable: bool,
    /// Only for the single, local, parameterless analysis operation.
    pub recover_waiting: bool,
}

// Journal fields are deliberately separate from Job: no presenter text, paths,
// opaque request data, credentials, model parameters or uploaded files.
#[derive(Serialize, Deserialize)]
struct Pending {
    key: String,
    line: String,
    created: u64,
    priority: i8,
    recover: bool,
}

impl Pending {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.key.len() == 32
                && self.key.bytes().all(|c| c.is_ascii_hexdigit())
                && self.line.len() <= 64
                && self.line.bytes().all(|c| c.is_ascii_hexdigit())
                && (!self.recover || self.line.is_empty())
                && (-1..=1).contains(&self.priority),
            "Неверные данные задания"
        );
        Ok(())
    }

    fn job(self, title: String, stoppable: bool) -> Job {
        Job {
            winner: None,
            stoppable,
            stop_requested: false,
            key: self.key,
            title,
            line: self.line,
            state: "waiting".into(),
            message: "В очереди".into(),
            path: None,
            created: self.created,
            priority: self.priority,
            attempts: 0,
            recover: self.recover,
        }
    }
}

pub type History = Arc<Mutex<VecDeque<Job>>>;
type Execute<S, T> = fn(&S, Task<T>) -> Result<(String, PathBuf)>;

struct Shared<T> {
    history: History,
    // Lock history first whenever both are needed.
    tasks: Mutex<VecDeque<Task<T>>>,
    journal: Option<Journal>,
}

struct Journal {
    path: PathBuf,
    _lock: fs::File,
}

pub struct Queue<T> {
    shared: Arc<Shared<T>>,
    wake: mpsc::SyncSender<()>,
}

pub struct Worker<T> {
    shared: Arc<Shared<T>>,
    wake: mpsc::Receiver<()>,
}

impl<T> Shared<T> {
    fn save(&self, jobs: &VecDeque<Job>) -> Result<()> {
        let journal = self.journal.as_ref().context("Фоновая очередь отключена")?;
        let rows: Vec<_> = jobs
            .iter()
            .filter(|j| j.active())
            .map(|j| Pending {
                key: j.key.clone(),
                line: j.line.clone(),
                priority: j.priority,
                created: j.created,
                recover: j.recover && j.state == "waiting",
            })
            .collect();
        let tmp = tempfile::NamedTempFile::new_in(journal.path.parent().unwrap())?;
        serde_json::to_writer(tmp.as_file(), &rows)?;
        tmp.as_file().sync_all()?;
        tmp.persist(&journal.path)?;
        Ok(())
    }

    fn next(&self) -> Option<Task<T>> {
        let mut jobs = self.history.lock().unwrap();
        let mut tasks = self.tasks.lock().unwrap();
        loop {
            let job = jobs
                .iter_mut()
                .enumerate()
                .filter(|(_, j)| j.state == "waiting")
                .max_by_key(|(index, j)| (j.priority, *index))?
                .1;
            let index = tasks.iter().position(|t| t.key == job.key)?;
            let task = tasks.remove(index)?;
            job.state = "running".into();
            job.message = "Подготовка".into();
            // A crash from here on must never resubmit a job to a provider.
            if self.save(&jobs).is_ok() {
                return Some(task);
            }
            let job = jobs.iter_mut().find(|j| j.key == task.key).unwrap();
            job.state = "failed".into();
            job.message = "Не удалось записать состояние очереди".into();
        }
    }

    fn finish(&self, key: &str, result: Result<(String, PathBuf)>) {
        let mut jobs = self.history.lock().unwrap();
        let Some(job) = jobs.iter_mut().find(|j| j.key == key) else {
            return;
        };
        match result {
            Ok((message, path)) => {
                job.state = "done".into();
                job.message = message;
                job.path = Some(path);
            }
            Err(error) => {
                job.state = "failed".into();
                job.message = format!("{error:#}").chars().take(1800).collect();
            }
        }
        if let Err(e) = self.save(&jobs) {
            eprintln!("Не удалось обновить журнал очереди: {e}");
        }
    }
}

impl<T> Queue<T> {
    /// CLI commands operate independently of the server's journal and worker.
    pub fn detached() -> Self {
        let (wake, _) = mpsc::sync_channel(0);
        Self {
            shared: Arc::new(Shared {
                history: History::default(),
                tasks: Mutex::default(),
                journal: None,
            }),
            wake,
        }
    }

    pub fn open(root: &Path, analysis: impl Fn() -> T) -> Result<(Self, Worker<T>)> {
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join("queue.lock"))?;
        lock.try_lock()
            .context("Очередь уже используется другим экземпляром студии")?;
        let journal = root.join("queue-v1.json");
        let mut jobs = VecDeque::new();
        let mut tasks = VecDeque::new();
        if journal.try_exists()? {
            ensure!(
                journal.metadata()?.len() <= 128 * 1024,
                "Слишком большой журнал очереди"
            );
            let rows: Vec<Pending> = serde_json::from_slice(&fs::read(&journal)?)
                .context("Не удалось прочитать журнал очереди")?;
            ensure!(rows.len() <= CAPACITY, "Слишком много заданий в журнале");
            for row in rows {
                row.validate()?;
                ensure!(
                    !jobs.iter().any(|j: &Job| j.key == row.key),
                    "Повтор задания в журнале"
                );
                let job = if row.recover {
                    tasks.push_back(Task {
                        key: row.key.clone(),
                        line: String::new(),
                        action: analysis(),
                    });
                    row.job("Сходство голосов".into(), true)
                } else {
                    let mut job = row.job("Прерванное задание".into(), false);
                    job.state = "failed".into();
                    job.message =
                        "Студия закрылась до завершения. Проверь результат перед повтором.".into();
                    job
                };
                jobs.push_back(job);
            }
        }
        let (wake, rx) = mpsc::sync_channel(1);
        if !tasks.is_empty() {
            wake.send(())?;
        }
        let shared = Arc::new(Shared {
            history: Arc::new(Mutex::new(jobs)),
            tasks: Mutex::new(tasks),
            journal: Some(Journal {
                path: journal,
                _lock: lock,
            }),
        });
        Ok((
            Self {
                shared: shared.clone(),
                wake,
            },
            Worker { shared, wake: rx },
        ))
    }

    pub fn history(&self) -> History {
        self.shared.history.clone()
    }

    pub fn enqueue(&self, task: Task<T>, title: String, policy: Policy) -> Result<String> {
        ensure!(
            self.shared.journal.is_some(),
            "В этом режиме фоновая очередь отключена"
        );
        let row = Pending {
            key: task.key.clone(),
            line: task.line.clone(),
            created: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            priority: policy.priority,
            recover: policy.recover_waiting,
        };
        row.validate()?;
        let mut jobs = self.shared.history.lock().unwrap();
        ensure!(
            jobs.iter().filter(|j| j.active()).count() < CAPACITY,
            "Очередь заполнена"
        );
        ensure!(
            !jobs.iter().any(|j| j.key == row.key),
            "Задание уже есть в очереди"
        );
        jobs.push_front(row.job(title, policy.stoppable));
        if let Err(e) = self.shared.save(&jobs) {
            jobs.pop_front();
            return Err(e);
        }
        // The worker needs the same history lock before it can consume a task.
        if let Err(mpsc::TrySendError::Disconnected(_)) = self.wake.try_send(()) {
            jobs.pop_front();
            self.shared.save(&jobs)?;
            anyhow::bail!("Обработчик очереди недоступен");
        }
        if jobs.len() > HISTORY
            && let Some(i) = jobs.iter().rposition(|j| !j.active())
        {
            jobs.remove(i);
        }
        let key = task.key.clone();
        self.shared.tasks.lock().unwrap().push_back(task);
        Ok(key)
    }

    pub fn prioritize(&self, key: &str, priority: i8) -> Result<()> {
        ensure!((-1..=1).contains(&priority), "Неверный приоритет");
        let mut jobs = self.shared.history.lock().unwrap();
        let i = jobs
            .iter()
            .position(|j| j.key == key && j.state == "waiting")
            .context("Задание уже не в очереди")?;
        let previous = std::mem::replace(&mut jobs[i].priority, priority);
        if let Err(e) = self.shared.save(&jobs) {
            jobs[i].priority = previous;
            return Err(e);
        }
        Ok(())
    }

    pub fn cancel(&self, key: &str) -> Result<()> {
        let mut jobs = self.shared.history.lock().unwrap();
        let i = jobs
            .iter()
            .position(|j| {
                j.key == key && (j.state == "waiting" || j.state == "running" && j.stoppable)
            })
            .context("Задание нельзя остановить")?;
        if jobs[i].state == "running" {
            jobs[i].stop_requested = true;
            return Ok(());
        }
        let previous = jobs[i].clone();
        jobs[i].state = "cancelled".into();
        jobs[i].message = "Отменено".into();
        if let Err(e) = self.shared.save(&jobs) {
            jobs[i] = previous;
            return Err(e);
        }
        self.shared.tasks.lock().unwrap().retain(|t| t.key != key);
        Ok(())
    }

    pub fn progress(&self, key: &str, message: &str) {
        if let Some(j) = self
            .shared
            .history
            .lock()
            .unwrap()
            .iter_mut()
            .find(|j| j.key == key)
        {
            j.message = message.into();
        }
    }

    pub fn stopping(&self, key: &str) -> bool {
        self.shared
            .history
            .lock()
            .unwrap()
            .iter()
            .any(|j| j.key == key && j.stop_requested)
    }
}

impl<T: Send + 'static> Worker<T> {
    /// Only a read-only preflight can be retried. The payload is consumed exactly
    /// once, even if a provider times out or writing the result fails.
    pub fn start<S: Send + Sync + 'static>(
        self,
        owner: Weak<S>,
        preflight: fn(&S) -> Result<()>,
        execute: Execute<S, T>,
    ) -> Result<()> {
        thread::Builder::new()
            .name("voice-render".into())
            .spawn(move || {
                while self.wake.recv().is_ok() {
                    while let Some(owner) = owner.upgrade() {
                        let Some(task) = self.shared.next() else {
                            break;
                        };
                        let key = task.key.clone();
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            retry_preflight(|attempt| {
                                if let Some(job) = self
                                    .shared
                                    .history
                                    .lock()
                                    .unwrap()
                                    .iter_mut()
                                    .find(|j| j.key == key)
                                {
                                    job.attempts = attempt;
                                }
                                preflight(&owner)
                            })?;
                            execute(&owner, task)
                        }))
                        .unwrap_or_else(|_| Err(anyhow::anyhow!("Обработка прервалась")));
                        self.shared.finish(&key, result);
                    }
                }
            })?;
        Ok(())
    }
}

fn retry_preflight(mut read: impl FnMut(u8) -> Result<()>) -> Result<()> {
    for attempt in 1..=3 {
        let Err(error) = read(attempt) else {
            return Ok(());
        };
        let temporary = error.downcast_ref::<io::Error>().is_some_and(|e| {
            matches!(
                e.kind(),
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) || cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33))
        });
        if !temporary || attempt == 3 {
            return Err(error);
        }
        thread::sleep(Duration::from_millis(50 * u64::from(attempt)));
    }
    unreachable!()
}

#[cfg(test)]
mod tests;
