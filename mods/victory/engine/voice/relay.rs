//! One local connection per voice worker. A stalled or closed Studio must
//! never hold up the decoder, catalogue reloads or the durable journal.
use std::{
    fs::File,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::Path,
    sync::mpsc::{self, SyncSender, TrySendError},
    time::Duration,
};

#[derive(serde::Deserialize)]
struct Endpoint {
    port: u16,
    token: String,
}

#[derive(Default)]
pub(super) struct Relay(Option<SyncSender<Vec<u8>>>);

impl Relay {
    pub(super) fn start(dir: &Path) -> Self {
        let Ok(file) = File::open(dir.join("studio.sync")) else {
            return Self::default();
        };
        let Ok(ep) = serde_json::from_reader::<_, Endpoint>(file.take(512)) else {
            return Self::default();
        };
        if ep.port < 1024 || ep.token.len() != 32 || !ep.token.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Self::default();
        }
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(64);
        let result = std::thread::Builder::new()
            .name("victory-voice-relay".into())
            .spawn(move || {
                if let Err(error) = transmit(ep, rx) {
                    tracing::debug!(%error, "Studio offline, voice journal only");
                }
            });
        Self(result.ok().map(|_| tx))
    }

    pub(super) fn send(&mut self, data: &[u8]) {
        if let Some(tx) = &self.0
            && data.len() < 65536
            && let Err(TrySendError::Disconnected(_)) = tx.try_send(data.to_vec())
        {
            self.0 = None;
        }
    }
}

fn transmit(ep: Endpoint, rx: mpsc::Receiver<Vec<u8>>) -> io::Result<()> {
    let timeout = Duration::from_millis(500);
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, ep.port));
    let mut stream = TcpStream::connect_timeout(&addr, timeout)?;
    stream.set_write_timeout(Some(timeout))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_nodelay(true)?;
    writeln!(stream, "VOICE1 {} {}", ep.token, std::process::id())?;
    let mut ack = [0; 3];
    stream.read_exact(&mut ack)?;
    if &ack != b"OK\n" {
        return Err(io::ErrorKind::InvalidData.into());
    }
    tracing::info!("Voice Studio connected");
    for bytes in rx {
        stream.write_all(&bytes)?;
    }
    Ok(())
}
