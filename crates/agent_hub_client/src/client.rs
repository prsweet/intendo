use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context as _, Result, anyhow};
use futures::channel::{mpsc, oneshot};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    Call, ClientKind, ExitHub, HUB_LEAVING, Hello, PROJECT_CHANGED, PROTOCOL, ProjectChange,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HubEvent {
    ProjectChanged(ProjectChange),
    /// The last event. The hub may be on its way back already.
    Disconnected,
}

pub type HubEvents = mpsc::UnboundedReceiver<HubEvent>;

/// Why a hub that is running can't be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    HubIsReplaced,
    HubIsNewer,
}

impl std::fmt::Display for Rejected {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::HubIsReplaced => "the agents' hub is being replaced by a newer one",
            Self::HubIsNewer => {
                "the agents' hub is newer than this program. Restart it to use the current version"
            }
        })
    }
}

impl std::error::Error for Rejected {}

/// What is known about a call when the connection ends without its reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unanswered {
    NotDone,
    Unknown,
}

impl std::fmt::Display for Unanswered {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NotDone => "The connection closed before the request was handled. Try again.",
            Self::Unknown => {
                "The connection broke. Check whether the change took effect before trying again."
            }
        })
    }
}

impl std::error::Error for Unanswered {}

/// A connection to the hub. Clones share it, and it closes with the last one.
#[derive(Clone)]
pub struct HubClient {
    chat: Option<crate::Chat>,
    connection: Arc<Connection>,
}

struct Connection {
    writer: mpsc::UnboundedSender<Vec<u8>>,
    next_id: AtomicU64,
    waiting: Arc<Waiting>,
    #[cfg(unix)]
    stream: std::os::unix::net::UnixStream,
}

/// Replies that have not come yet. `None` once the connection is gone.
type Waiting = Mutex<Option<HashMap<u64, oneshot::Sender<Result<Value>>>>>;

#[derive(Deserialize)]
struct Incoming {
    id: Option<u64>,
    method: Option<String>,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    result: Value,
    error: Option<IncomingError>,
}

#[derive(Deserialize)]
struct IncomingError {
    message: String,
}

impl Drop for Connection {
    fn drop(&mut self) {
        // The reading thread holds the socket too and would keep it open.
        #[cfg(unix)]
        if let Err(error) = self.stream.shutdown(std::net::Shutdown::Both) {
            log::debug!("closing the connection to the hub: {error}");
        }
    }
}

impl HubClient {
    #[cfg(not(unix))]
    pub fn connect(_socket: &Path, _client: &ClientKind) -> Result<(Self, HubEvents)> {
        anyhow::bail!("agents can't reach each other on this system yet")
    }

    /// Connects and introduces the caller. Blocks for a round trip.
    #[cfg(unix)]
    pub fn connect(socket: &Path, client: &ClientKind) -> Result<(Self, HubEvents)> {
        let stream = std::os::unix::net::UnixStream::connect(socket)
            .with_context(|| format!("connecting to the hub at {}", socket.display()))?;
        let reader = BufReader::new(stream.try_clone().context("sharing the hub's socket")?);
        let mut output = stream.try_clone().context("sharing the hub's socket")?;
        let (writer, mut lines) = mpsc::unbounded::<Vec<u8>>();
        let (events, received_events) = mpsc::unbounded();
        let waiting = Arc::new(Mutex::new(Some(HashMap::new())));

        std::thread::Builder::new()
            .name("hub-writer".into())
            .spawn(move || {
                futures::executor::block_on(async move {
                    use futures::StreamExt as _;
                    while let Some(line) = lines.next().await {
                        if let Err(error) = output.write_all(&line) {
                            log::debug!("writing to the hub: {error}");
                            return;
                        }
                    }
                })
            })
            .context("starting a thread for the hub")?;
        std::thread::Builder::new()
            .name("hub-reader".into())
            .spawn({
                let waiting = waiting.clone();
                move || read_messages(reader, &waiting, &events)
            })
            .context("starting a thread for the hub")?;

        let client_of_hub = Self {
            chat: None,
            connection: Arc::new(Connection {
                writer,
                next_id: AtomicU64::new(1),
                waiting,
                stream,
            }),
        };
        let welcome = futures::executor::block_on(client_of_hub.call(Hello {
            protocol: PROTOCOL,
            client: client.clone(),
        }))
        .context("introducing this program to the hub")?;
        if welcome.restarting {
            return Err(Rejected::HubIsReplaced.into());
        }
        if welcome.protocol > PROTOCOL {
            return Err(Rejected::HubIsNewer.into());
        }
        if welcome.protocol < PROTOCOL {
            futures::executor::block_on(client_of_hub.call(ExitHub {}))
                .context("asking the older hub to make room")?;
            return Err(Rejected::HubIsReplaced.into());
        }
        Ok((client_of_hub, received_events))
    }

    pub fn for_chat(mut self, chat: crate::Chat) -> Self {
        self.chat = Some(chat);
        self
    }

    pub async fn call<C: Call>(&self, call: C) -> Result<C::Reply> {
        let id = self.connection.next_id.fetch_add(1, Ordering::Relaxed);
        let mut line = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": C::METHOD,
            "chat": self.chat,
            "params": call,
        }))
        .with_context(|| format!("writing the message {}", C::METHOD))?;
        line.push(b'\n');

        let (sender, reply) = oneshot::channel();
        {
            let mut waiting = self.connection.waiting.lock();
            let waiting = waiting.as_mut().ok_or(Unanswered::NotDone)?;
            self.connection
                .writer
                .unbounded_send(line)
                .map_err(|_| Unanswered::NotDone)?;
            waiting.insert(id, sender);
        }
        let reply = reply.await.map_err(|_| Unanswered::Unknown)??;
        serde_json::from_value(reply)
            .with_context(|| format!("reading the hub's reply to {}", C::METHOD))
    }

    pub fn is_connected(&self) -> bool {
        self.connection.waiting.lock().is_some() && !self.connection.writer.is_closed()
    }
}

#[cfg(unix)]
fn read_messages(
    reader: BufReader<std::os::unix::net::UnixStream>,
    waiting: &Waiting,
    events: &mpsc::UnboundedSender<HubEvent>,
) {
    let mut unanswered = Unanswered::Unknown;
    for line in reader.lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                log::debug!("reading from the hub: {error}");
                break;
            }
        };
        let message = match serde_json::from_str::<Incoming>(&line) {
            Ok(message) => message,
            Err(error) => {
                log::warn!("the hub sent something unreadable: {error}");
                // A lost reply would make a later goodbye unsafe to act on.
                break;
            }
        };
        if let Some(id) = message.id {
            let reply = match message.error {
                Some(error) => Err(anyhow!(error.message)),
                None => Ok(message.result),
            };
            let sender = waiting
                .lock()
                .as_mut()
                .and_then(|waiting| waiting.remove(&id));
            // Whoever asked may have stopped waiting.
            if let Some(sender) = sender
                && sender.send(reply).is_err()
            {
                log::debug!("nobody waits for the hub's reply {id} any more");
            }
        } else if message.method.as_deref() == Some(HUB_LEAVING) {
            unanswered = Unanswered::NotDone;
            break;
        } else if message.method.as_deref() == Some(PROJECT_CHANGED) {
            match serde_json::from_value(message.params) {
                Ok(change) => {
                    if events
                        .unbounded_send(HubEvent::ProjectChanged(change))
                        .is_err()
                    {
                        log::debug!("nobody listens to the hub's events");
                    }
                }
                Err(error) => log::warn!("reading a change from the hub: {error}"),
            }
        }
    }
    let pending = waiting.lock().take().unwrap_or_default();
    for (id, sender) in pending {
        if sender.send(Err(unanswered.into())).is_err() {
            log::debug!("nobody waits for the hub's reply {id} any more");
        }
    }
    if events.unbounded_send(HubEvent::Disconnected).is_err() {
        log::debug!("nobody listens to the hub's events");
    }
}
