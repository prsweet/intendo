//! The socket: lines of JSON in and out, one thread for each direction of each
//! client, so that a slow one holds up nobody else.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClientId(u64);

pub enum ClientEvent {
    Connected(Outbox),
    Called(Message),
    Disconnected,
}

#[derive(Deserialize)]
pub struct Message {
    pub chat: Option<agent_hub_client::Chat>,
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

/// What is on its way to a client. Dropping it waits until that is sent.
pub struct Outbox {
    lines: Option<mpsc::Sender<Vec<u8>>>,
    writer: Option<JoinHandle<()>>,
}

impl Outbox {
    fn new(mut stream: UnixStream) -> Result<Self> {
        let (lines, received) = mpsc::channel::<Vec<u8>>();
        // macOS refuses this once the other side has hung up.
        stream
            .set_write_timeout(Some(WRITE_TIMEOUT))
            .context("a client left before it was served")?;
        let writer = std::thread::Builder::new()
            .name("client-writer".into())
            .spawn(move || {
                for line in received {
                    if let Err(error) = stream.write_all(&line) {
                        log::debug!("writing to a client: {error}");
                        return;
                    }
                }
            })?;
        Ok(Self {
            lines: Some(lines),
            writer: Some(writer),
        })
    }

    pub fn reply(&self, id: u64, reply: Result<Value>) {
        self.send(&match reply {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(error) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32000, "message": format!("{error:#}") },
            }),
        });
    }

    pub fn notify(&self, method: &str, params: &impl Serialize) {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    fn send(&self, message: &Value) {
        let mut line = message.to_string().into_bytes();
        line.push(b'\n');
        if let Some(lines) = &self.lines
            && lines.send(line).is_err()
        {
            log::debug!("a client left before it got everything");
        }
    }
}

impl Drop for Outbox {
    fn drop(&mut self) {
        self.lines.take();
        if let Some(writer) = self.writer.take()
            && writer.join().is_err()
        {
            log::error!("a thread that wrote to a client panicked");
        }
    }
}

/// Accepts clients for as long as `send` returns true.
pub fn listen(
    listener: UnixListener,
    send: impl Fn(ClientId, ClientEvent) -> bool + Clone + Send + 'static,
) -> Result<()> {
    std::thread::Builder::new()
        .name("clients".into())
        .spawn(move || {
            for (number, stream) in (1..).zip(listener.incoming()) {
                let accepted = stream
                    .context("accepting a client")
                    .and_then(|stream| serve(ClientId(number), stream, send.clone()));
                if let Err(error) = accepted {
                    log::warn!("{error:#}");
                }
            }
        })?;
    Ok(())
}

fn serve(
    client: ClientId,
    stream: UnixStream,
    send: impl Fn(ClientId, ClientEvent) -> bool + Send + 'static,
) -> Result<()> {
    let outbox = Outbox::new(stream.try_clone()?)?;
    if !send(client, ClientEvent::Connected(outbox)) {
        return Ok(());
    }
    std::thread::Builder::new()
        .name("client-reader".into())
        .spawn(move || {
            for line in BufReader::new(stream).lines() {
                let message = line
                    .map_err(anyhow::Error::from)
                    .and_then(|line| Ok(serde_json::from_str(&line)?));
                match message {
                    Ok(message) => {
                        if !send(client, ClientEvent::Called(message)) {
                            return;
                        }
                    }
                    Err(error) => {
                        log::warn!("a client sent something unreadable: {error:#}");
                        break;
                    }
                }
            }
            send(client, ClientEvent::Disconnected);
        })?;
    Ok(())
}
