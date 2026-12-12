//! The journal remains authoritative across server restarts. This loopback
//! stream carries immediate hints and counters only. It cannot change a take.
use super::*;
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Weak};

#[derive(Default, Serialize)]
pub struct Session {
    connected: bool,
    pid: u32,
    session_ms: Option<u64>,
    global_lines: Option<u32>,
    global_pairs: Option<u32>,
    at_ms: u64,
    misses: u64,
    last_miss: Option<String>,
    anchors: u64,
    mono: u64,
    dual: u64,
    stereo: u64,
    dub_frames: u64,
    starts: u64,
    last_route: Option<String>,
}

#[derive(Deserialize)]
struct Report {
    pid: u32,
    session_ms: Option<u64>,
    global_lines: Option<u32>,
    global_pairs: Option<u32>,
    at_ms: u64,
    anchors: u64,
    mono: u64,
    dual: u64,
    stereo: u64,
    routes: Vec<Stats>,
}
#[derive(Deserialize)]
struct Stats {
    id: String,
    starts: u64,
    dub_frames: u64,
}

impl Session {
    fn receive(&mut self, data: &str) -> Result<()> {
        if let Ok(hit) = serde_json::from_str::<Miss>(data) {
            ensure!(hit.pid == self.pid && hex(&hit.id, 24));
            self.session_ms = hit.session_ms.or(self.session_ms);
            self.at_ms = hit.at_ms;
            self.misses = self.misses.saturating_add(1);
            self.last_miss = Some(hit.id);
        } else {
            let frame: Report = serde_json::from_str(data)?;
            ensure!(frame.pid == self.pid && frame.routes.iter().all(|r| hex(&r.id, 24)));
            self.session_ms = frame.session_ms;
            self.global_lines = frame.global_lines;
            self.global_pairs = frame.global_pairs;
            self.at_ms = frame.at_ms;
            self.anchors = frame.anchors;
            self.mono = self.mono.saturating_add(frame.mono);
            self.dual = self.dual.saturating_add(frame.dual);
            self.stereo = self.stereo.saturating_add(frame.stereo);
            for route in frame.routes {
                self.starts = self.starts.saturating_add(route.starts);
                self.dub_frames = self.dub_frames.saturating_add(route.dub_frames);
                self.last_route = Some(route.id);
            }
        }
        Ok(())
    }
}

fn accept(client: TcpStream, token: &str, st: &Weak<impl Host>) -> Result<()> {
    client.set_read_timeout(Some(Duration::from_secs(1)))?;
    client.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut reader = BufReader::new(client);
    let mut data = String::new();
    (&mut reader).take(100).read_line(&mut data)?;
    let pid = data
        .strip_prefix(&format!("VOICE1 {token} "))
        .and_then(|s| s.strip_suffix('\n'))
        .and_then(|p| p.parse::<u32>().ok())
        .filter(|p| *p > 0)
        .context("Неверная сессия")?;
    reader.get_mut().set_read_timeout(None)?;
    {
        let host = st.upgrade().context("Студия завершила работу")?;
        *host.session().lock().unwrap() = Session {
            connected: true,
            pid,
            ..Default::default()
        };
        // A client may send its last event and disconnect immediately after OK.
        if let Err(e) = reader.get_mut().write_all(b"OK\n") {
            host.session().lock().unwrap().connected = false;
            return Err(e.into());
        }
    }
    loop {
        data.clear();
        // Reads are limited before allocating. A game can sit paused indefinitely.
        let Ok(n) = (&mut reader).take(65536).read_line(&mut data) else {
            break;
        };
        let Some(st) = st.upgrade() else { break };
        if n == 0 || !data.ends_with('\n') || st.session().lock().unwrap().receive(&data).is_err() {
            break;
        }
    }
    if let Some(st) = st.upgrade() {
        st.session().lock().unwrap().connected = false;
    }
    Ok(())
}

pub struct Endpoint(PathBuf);
impl Drop for Endpoint {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn start(st: &Arc<impl Host>) -> Result<Endpoint> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let token = format!("{:032x}", rand::random::<u128>());
    let path = st.root().join("live/studio.sync");
    let payload = serde_json::to_vec(&json!({"port":listener.local_addr()?.port(),"token":token}))?;
    let weak = Arc::downgrade(st);
    std::thread::Builder::new()
        .name("voice-relay".into())
        .spawn(move || {
            for socket in listener.incoming() {
                let Ok(socket) = socket else { break };
                if weak.strong_count() == 0 {
                    break;
                }
                let _ = accept(socket, &token, &weak);
            }
        })?;
    atomic(&path, &payload, true)?;
    Ok(Endpoint(path))
}

#[test]
fn rejects_other_sessions_and_counts_dubbed_frames() {
    let mut s = Session {
        pid: 42,
        ..Default::default()
    };
    let mut hit = json!({"pid":41,"seq":1,"id":"a".repeat(24),"at_ms":12});
    assert!(s.receive(&hit.to_string()).is_err());
    hit["pid"] = json!(42);
    s.receive(&hit.to_string()).unwrap();
    let frame = json!({"pid":42,"at_ms":14,"anchors":100,"mono":2,"dual":3,"stereo":4,
        "routes":[{"id":"a".repeat(24),"starts":1,"dub_frames":48000}]})
    .to_string();
    s.receive(&frame).unwrap();
    assert_eq!(s.global_lines, None);
    let mut next: Value = serde_json::from_str(&frame).unwrap();
    next["global_lines"] = json!(0);
    next["global_pairs"] = json!(0);
    next["session_ms"] = json!(8);
    next["routes"] = json!([]);
    next["mono"] = json!(0);
    next["dual"] = json!(0);
    next["stereo"] = json!(0);
    s.receive(&next.to_string()).unwrap();
    assert_eq!(s.global_lines, Some(0));
    next["global_lines"] = json!(427);
    next["global_pairs"] = json!(981);
    s.receive(&next.to_string()).unwrap();
    assert_eq!(
        (s.global_lines, s.global_pairs, s.session_ms),
        (Some(427), Some(981), Some(8))
    );
    assert_eq!(
        (s.misses, s.dub_frames, s.starts, s.mono, s.dual, s.stereo),
        (1, 48000, 1, 2, 3, 4)
    );
}
