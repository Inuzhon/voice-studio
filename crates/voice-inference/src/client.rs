use super::Request;
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    env,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};

fn sibling(file: &str) -> PathBuf {
    env::current_exe()
        .expect("Executable path")
        .with_file_name(file)
}

// A new portable archive opts in by shipping the worker. Source builds never
// pick up a stale executable in target unless explicitly requested.
pub fn enabled() -> bool {
    match env::var("VOICE_STUDIO_INFERENCE").as_deref() {
        Ok("native") => true,
        Ok("legacy") => false,
        _ => sibling("workers").join("voice-inference.exe").is_file(),
    }
}

pub fn worker(cuda: bool) -> PathBuf {
    let name = if cuda {
        "voice-inference-cuda.exe"
    } else {
        "voice-inference.exe"
    };
    let bundled = sibling("workers").join(name);
    if bundled.is_file() || env::var("VOICE_STUDIO_INFERENCE").as_deref() != Ok("native") {
        bundled
    } else {
        sibling(name)
    }
}

pub fn command(root: &Path, cuda: bool) -> Result<Command> {
    let exe = worker(cuda);
    ensure!(exe.is_file(), "Нет модуля {}", exe.display());
    let mut cmd = Command::new(exe);
    cmd.arg(std::path::absolute(root)?)
        .env("RAYON_NUM_THREADS", "4")
        .env("OMP_NUM_THREADS", "4");
    if cuda {
        cmd.env("CUDA_VISIBLE_DEVICES", "0");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    Ok(cmd)
}

struct Client {
    root: PathBuf,
    cuda: bool,
    child: Child,
    replies: mpsc::Receiver<String>,
    last_reply: Instant,
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    fn start(root: &Path, cuda: bool) -> Result<Self> {
        let mut child = command(root, cuda)?
            .arg("--serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let out = child.stdout.take().context("Нет вывода voice-inference")?;
        let (tx, replies) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Some(json) = line.strip_prefix("VOICE1\t")
                    && tx.send(json.to_owned()).is_err()
                {
                    break;
                }
            }
        });
        Ok(Self {
            root: root.to_path_buf(),
            cuda,
            child,
            replies,
            last_reply: Instant::now(),
        })
    }
    fn exchange(&mut self, req: &Request, seconds: u64) -> Result<Value> {
        let input = self
            .child
            .stdin
            .as_mut()
            .context("Нет входа voice-inference")?;
        serde_json::to_writer(&mut *input, req)?;
        input.write_all(b"\n")?;
        input.flush()?;
        let line = self
            .replies
            .recv_timeout(Duration::from_secs(seconds))
            .context("Нет ответа voice-inference")?;
        self.last_reply = Instant::now();
        Ok(serde_json::from_str(&line)?)
    }
}

// CPU verification of the previous take may overlap the next synthesis.
// Each child frees its weights after inactivity and exits on stdin EOF.
static ANALYSIS: Mutex<Option<Client>> = Mutex::new(None);
static SYNTHESIS: Mutex<Option<Client>> = Mutex::new(None);

pub fn execute(root: &Path, req: Request) -> Result<Value> {
    let (slot, cuda, timeout) = match &req {
        Request::Synth { cuda, .. } => (&SYNTHESIS, *cuda, 600),
        _ => (&ANALYSIS, false, 120),
    };
    let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = slot.as_mut()
        && (c.root != root || c.cuda != cuda
            // Replace an expiring child before writing. Retrying after a lost
            // response could duplicate a synthesis that already reached disk.
            || c.last_reply.elapsed() >= super::IDLE_TIMEOUT - Duration::from_secs(5)
            || c.child.try_wait()?.is_some())
    {
        *slot = None;
    }
    if slot.is_none() {
        *slot = Some(Client::start(root, cuda)?);
    }
    let result = slot
        .as_mut()
        .context("Нет процесса инференса")?
        .exchange(&req, timeout);
    if result.is_err() {
        *slot = None;
    }
    let reply = result?;
    if let Some(msg) = reply.get("error").and_then(Value::as_str) {
        bail!("{msg}");
    }
    Ok(reply)
}
