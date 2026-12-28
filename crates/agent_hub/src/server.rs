//! The socket: lines of JSON in and out, one thread for each direction of each
//! client, so that a slow one holds up nobody else.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context as _, Result};
use futures::channel::oneshot;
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
    lines: Option<mpsc::Sender<Line>>,
    writer: Option<JoinHandle<()>>,
}

struct Line {
    bytes: Vec<u8>,
    written: Option<oneshot::Sender<()>>,
}

impl Outbox {
    fn new(mut stream: UnixStream) -> Result<Self> {
        let (lines, received) = mpsc::channel::<Line>();
        // macOS refuses this once the other side has hung up.
        stream
            .set_write_timeout(Some(WRITE_TIMEOUT))
            .context("a client left before it was served")?;
        let writer = std::thread::Builder::new()
            .name("client-writer".into())
            .spawn(move || {
                for line in received {
                    if let Err(error) = stream.write_all(&line.bytes) {
                        log::debug!("writing to a client: {error}");
                        return;
                    }
                    if let Some(written) = line.written
                        && written.send(()).is_err()
                    {
                        log::debug!("nobody waits for the write any more");
                    }
                }
            })?;
        Ok(Self {
            lines: Some(lines),
            writer: Some(writer),
        })
    }

    pub fn reply(&self, id: u64, reply: Result<Value>, written: Option<oneshot::Sender<()>>) {
        let message = match reply {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(error) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32000, "message": format!("{error:#}") },
            }),
        };
        self.send(&message, written);
    }

    pub fn notify(&self, method: &str, params: &impl Serialize) {
        self.send(
            &json!({ "jsonrpc": "2.0", "method": method, "params": params }),
            None,
        );
    }

    fn send(&self, message: &Value, written: Option<oneshot::Sender<()>>) {
        let mut bytes = message.to_string().into_bytes();
        bytes.push(b'\n');
        if let Some(lines) = &self.lines
            && lines.send(Line { bytes, written }).is_err()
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

#[cfg(test)]
#[test]
fn a_wait_is_confirmed_only_when_its_answer_was_written() {
    let (writer, reader) = UnixStream::pair().unwrap();
    let outbox = Outbox::new(writer).unwrap();
    let (written, receipt) = oneshot::channel();
    outbox.reply(1, Ok(Value::Null), Some(written));
    assert!(smol::block_on(receipt).is_ok());
    drop(reader);
    let (written, receipt) = oneshot::channel();
    outbox.reply(2, Ok(Value::Null), Some(written));
    assert!(smol::block_on(receipt).is_err());
}

#[cfg(test)]
#[test]
fn a_saved_change_is_answered_before_the_hub_says_goodbye() {
    use crate::hub::{Hub, Input};
    use crate::store::Store;
    use agent_hub_client::{
        Call, ClientKind, ExitHub, HUB_LEAVING, Hello, HubLocation, PROTOCOL, Seat, WriteToManager,
    };

    let folder = tempfile::tempdir().unwrap();
    let location = HubLocation::at(folder.path().into(), folder.path().join("herdr.sock"));
    let (send, inputs) = mpsc::channel();
    let hub = Hub::new(
        &location,
        send.clone(),
        mpsc::channel().0,
        mpsc::channel().0,
    )
    .unwrap();
    let connect = |client| {
        let (writer, reader) = UnixStream::pair().unwrap();
        let connected = ClientEvent::Connected(Outbox::new(writer).unwrap());
        send.send(Input::Client(client, connected)).unwrap();
        BufReader::new(reader)
            .lines()
            .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap())
    };
    let editor = ClientId(1);
    let replies = connect(editor);
    let other = connect(ClientId(2));
    let call = |id, method: &str, params| {
        let message = Message {
            chat: None,
            id,
            method: method.into(),
            params,
        };
        send.send(Input::Client(editor, ClientEvent::Called(message)))
            .unwrap();
    };
    call(
        1,
        Hello::METHOD,
        json!(Hello {
            client: ClientKind::Editor,
            protocol: PROTOCOL
        }),
    );
    let write = |text: &str| {
        json!(WriteToManager {
            directory: folder.path().into(),
            with: Seat::ProjectManager,
            text: text.into(),
            id: text.into(),
        })
    };
    call(2, WriteToManager::METHOD, write("before"));
    call(3, ExitHub::METHOD, json!({}));
    call(4, WriteToManager::METHOD, write("after"));
    hub.run(inputs);

    let saved = Store::open(&location.database()).unwrap().load().unwrap();
    assert_eq!(saved.chat.len(), 1);
    assert_eq!(saved.chat[0].message.text, "before");
    let replies = replies.collect::<Vec<_>>();
    assert_eq!(replies.len(), 4);
    assert_eq!(replies[1]["id"], 2);
    assert_eq!(replies[1]["result"]["text"], "before");
    assert_eq!(replies[2]["id"], 3);
    assert_eq!(replies[3]["method"], HUB_LEAVING);
    assert_eq!(other.collect::<Vec<_>>(), [replies[3].clone()]);
}
