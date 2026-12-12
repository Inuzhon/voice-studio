use super::*;
use std::sync::atomic::{AtomicU8, Ordering};

fn task(n: usize) -> Task<&'static str> {
    Task {
        key: format!("{n:032x}"),
        line: String::new(),
        action: "opaque payload",
    }
}

fn analysis() -> Policy {
    Policy {
        priority: -1,
        stoppable: true,
        recover_waiting: true,
    }
}

#[test]
fn fifo_with_priority_cancel_and_running_stop() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (queue, worker) = Queue::open(tmp.path(), || "analysis")?;
    let first = queue.enqueue(task(1), "one".into(), Policy::default())?;
    let second = queue.enqueue(task(2), "two".into(), Policy::default())?;
    let third = queue.enqueue(task(3), "three".into(), analysis())?;
    let fourth = queue.enqueue(task(4), "four".into(), Policy::default())?;
    assert!(queue.prioritize(&first, 2).is_err());
    queue.prioritize(&third, 1)?;
    queue.cancel(&fourth)?;
    assert_eq!(worker.shared.next().unwrap().key, third);
    queue.cancel(&third)?;
    assert!(queue.stopping(&third));
    assert!(queue.prioritize(&third, -1).is_err());
    worker
        .shared
        .finish(&third, Ok(("stopped".into(), tmp.path().into())));
    assert_eq!(worker.shared.next().unwrap().key, first);
    assert!(queue.cancel(&first).is_err());
    worker
        .shared
        .finish(&first, Ok(("done".into(), tmp.path().into())));
    assert_eq!(worker.shared.next().unwrap().key, second);
    worker
        .shared
        .finish(&second, Ok(("done".into(), tmp.path().into())));
    assert!(worker.shared.next().is_none());
    assert_eq!(queue.history().lock().unwrap()[0].state, "cancelled");
    Ok(())
}

#[test]
fn recovery_never_replays_side_effects_or_serializes_user_material() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let provider;
    let pending;
    let started;
    {
        let (q, w) = Queue::open(tmp.path(), || "analysis")?;
        assert!(Queue::open(tmp.path(), || "analysis").is_err());
        started = q.enqueue(task(0), "running".into(), analysis())?;
        assert_eq!(w.shared.next().unwrap().key, started);
        q.progress(&started, "private progress message");
        provider = q.enqueue(task(1), "private user text".into(), Policy::default())?;
        pending = q.enqueue(task(2), "pending".into(), analysis())?;
        q.prioritize(&pending, 1)?;
        let cancelled = q.enqueue(task(3), "cancelled".into(), analysis())?;
        q.cancel(&cancelled)?;
        let text = fs::read_to_string(tmp.path().join("queue-v1.json"))?;
        assert!(!text.contains("private") && !text.contains("opaque"));
        assert!(!text.contains(&cancelled));
    }
    let (q, w) = Queue::open(tmp.path(), || "analysis")?;
    {
        let history = q.history();
        let jobs = history.lock().unwrap();
        assert_eq!(jobs.len(), 3);
        for key in [started, provider] {
            assert!(jobs.iter().any(|j| j.key == key && j.state == "failed"));
        }
        assert!(jobs.iter().any(|j| j.key == pending && j.priority == 1));
    }
    let restored = w.shared.next().unwrap();
    assert_eq!(restored.key, pending);
    assert_eq!(restored.action, "analysis");
    w.shared
        .finish(&pending, Ok(("done".into(), tmp.path().into())));
    assert!(w.shared.next().is_none());
    assert_eq!(fs::read_to_string(tmp.path().join("queue-v1.json"))?, "[]");
    Ok(())
}

#[test]
fn preflight_retries_are_bounded_and_do_not_repeat_a_failed_render() -> Result<()> {
    struct Counters {
        reads: AtomicU8,
        sends: AtomicU8,
        signal: mpsc::Sender<()>,
    }
    let tmp = tempfile::tempdir()?;
    let (q, w) = Queue::open(tmp.path(), || "analysis")?;
    let (signal, ready) = mpsc::channel();
    let owner = Arc::new(Counters {
        reads: AtomicU8::new(0),
        sends: AtomicU8::new(0),
        signal,
    });
    let first = q.enqueue(task(1), "outbound".into(), Policy::default())?;
    q.enqueue(task(2), "next".into(), Policy::default())?;
    w.start(
        Arc::downgrade(&owner),
        |c| {
            if c.reads.fetch_add(1, Ordering::SeqCst) < 2 {
                return Err(io::Error::from(io::ErrorKind::WouldBlock).into());
            }
            Ok(())
        },
        |c, task| {
            if task.key == format!("{:032x}", 1) {
                c.sends.fetch_add(1, Ordering::SeqCst);
                return Err(io::Error::from(io::ErrorKind::TimedOut).into());
            }
            c.signal.send(())?;
            Ok(("ok".into(), PathBuf::new()))
        },
    )?;
    ready.recv_timeout(Duration::from_secs(5))?;
    let history = q.history();
    let jobs = history.lock().unwrap();
    let failed = jobs.iter().find(|j| j.key == first).unwrap();
    assert_eq!(failed.state, "failed");
    assert_eq!(failed.attempts, 3);
    assert_eq!(owner.sends.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn permanent_errors_and_unavailable_worker_are_not_retried() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (q, w) = Queue::open(tmp.path(), || "analysis")?;
    drop(w);
    assert!(
        q.enqueue(task(1), "queued".into(), Policy::default())
            .is_err()
    );
    assert!(q.history().lock().unwrap().is_empty());
    let mut attempts = 0;
    assert!(
        retry_preflight(|_| {
            attempts += 1;
            Err(io::Error::from(io::ErrorKind::PermissionDenied).into())
        })
        .is_err()
    );
    assert_eq!(attempts, 1);
    Ok(())
}

#[test]
fn detached_cli_keeps_the_server_queue_intact() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (server, worker) = Queue::open(tmp.path(), || "analysis")?;
    let job = server.enqueue(task(1), "server".into(), analysis())?;
    let path = tmp.path().join("queue-v1.json");
    let before = fs::read(&path)?;
    let cli = Queue::detached();
    let error = cli.enqueue(task(2), "cli".into(), analysis()).unwrap_err();
    assert!(error.to_string().contains("очередь отключена"));
    assert!(cli.history().lock().unwrap().is_empty());
    assert_eq!(fs::read(path)?, before);
    assert_eq!(worker.shared.next().unwrap().key, job);
    Ok(())
}

#[test]
fn failed_journal_write_reverts_submission() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (q, w) = Queue::open(tmp.path(), || "analysis")?;
    fs::create_dir(tmp.path().join("queue-v1.json"))?;
    assert!(
        q.enqueue(task(1), "test".into(), Policy::default())
            .is_err()
    );
    assert!(q.history().lock().unwrap().is_empty());
    assert!(w.shared.next().is_none());
    Ok(())
}
