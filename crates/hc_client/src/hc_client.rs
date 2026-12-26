use anyhow::{Context as _, Result, anyhow, bail};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::channel::oneshot;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};

#[cfg(unix)]
use std::io::{BufReader, Write as _};
#[cfg(unix)]
use std::net::Shutdown;
#[cfg(unix)]
use std::os::unix::net::UnixStream;

/// The longest name that Herdr accepts.
const MAX_NAME_LEN: usize = 32;
const MAX_NAME_ATTEMPTS: usize = 100;

const HEADER_LEN: usize = 9;
const MAX_PAYLOAD: usize = 16 << 20;

const FRAME_DATA: u8 = 0;
const FRAME_CREDIT: u8 = 1;
const FRAME_CLOSE: u8 = 2;
const FRAME_RESIZE: u8 = 3;
const FRAME_FOCUS: u8 = 4;
const FRAME_AUTOMATIC_INPUT: u8 = 6;
const FRAME_SIZE_CONTROL: u8 = 7;

const AUTOMATIC_INPUT_FEATURE: &str = "automatic_input";

pub fn default_socket_path() -> Option<PathBuf> {
    default_socket_path_from(
        |name| std::env::var_os(name),
        |path| path.is_dir(),
        current_uid(),
    )
}

#[cfg(target_os = "linux")]
fn current_uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata("/proc/self")
        .ok()
        .map(|metadata| metadata.uid())
}

#[cfg(not(target_os = "linux"))]
fn current_uid() -> Option<u32> {
    None
}

fn default_socket_path_from(
    get_env: impl Fn(&str) -> Option<OsString>,
    is_dir: impl Fn(&Path) -> bool,
    uid: Option<u32>,
) -> Option<PathBuf> {
    let non_empty_env = |name: &str| get_env(name).filter(|value| !value.is_empty());

    if let Some(socket) = non_empty_env("HC_TERMINAL_SOCKET") {
        return Some(PathBuf::from(socket));
    }
    if let Some(socket) = non_empty_env("HC_SOCKET") {
        return Some(PathBuf::from(socket));
    }

    #[cfg(unix)]
    {
        let raw_session = non_empty_env("HC_SESSION").and_then(|value| value.into_string().ok());
        let session = validate_session_name(raw_session.as_deref())?;

        if let Some(runtime_dir) = non_empty_env("XDG_RUNTIME_DIR") {
            return Some(
                PathBuf::from(runtime_dir)
                    .join("herdr-core")
                    .join(format!("{session}.sock")),
            );
        }

        if let Some(uid) = uid {
            let fallback_runtime = PathBuf::from(format!("/run/user/{uid}"));
            if is_dir(&fallback_runtime) {
                return Some(
                    fallback_runtime
                        .join("herdr-core")
                        .join(format!("{session}.sock")),
                );
            }
        }

        let state_home = non_empty_env("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                non_empty_env("HOME").map(|home| PathBuf::from(home).join(".local/state"))
            })?;
        Some(
            state_home
                .join("herdr-core")
                .join(&session)
                .join(format!("{session}.sock")),
        )
    }

    #[cfg(not(unix))]
    {
        let _ = (is_dir, uid);
        None
    }
}

#[cfg(unix)]
fn validate_session_name(raw: Option<&str>) -> Option<String> {
    let name = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("default");
    if name == "."
        || name == ".."
        || name
            .chars()
            .any(|character| character.is_control() || r#"/\:*?"<>|"#.contains(character))
    {
        return None;
    }
    Some(name.to_owned())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AttachOptions {
    pub cols: u16,
    pub rows: u16,
    pub history: usize,
    pub resumed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamEvent {
    Output(Vec<u8>),
    Resized {
        cols: u16,
        rows: u16,
    },
    Closed {
        reason: Option<String>,
        exit_code: Option<i32>,
        signal: Option<i32>,
    },
    Disconnected,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Foreground {
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub argv: Vec<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub cwd: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct TerminalRecord {
    #[serde(default, deserialize_with = "null_as_default")]
    pub address: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub cwd: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub state: String,
    #[serde(default, deserialize_with = "deserialize_status_word")]
    pub status: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub labels: HashMap<String, String>,
    #[serde(default)]
    pub foreground: Option<Foreground>,
    /// The address of the terminal it was started from.
    #[serde(default)]
    pub parent: Option<String>,
    /// Whether it is recovered after a crash or a reboot.
    #[serde(default, deserialize_with = "null_as_default")]
    pub keep: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    pub created_ms: u64,
    /// How many turns the program finished.
    #[serde(default)]
    pub turn: Option<u64>,
    /// When `status` last changed, in Unix milliseconds.
    #[serde(default)]
    pub status_ms: Option<u64>,
    /// Why it is finished, such as `exited`, `killed` or `holder_lost`.
    #[serde(default)]
    pub reason: Option<String>,
}

fn null_as_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

fn deserialize_status_word<'de, D>(deserializer: D) -> std::result::Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.as_ref().and_then(extract_status_word))
}

fn extract_status_word(value: &Value) -> Option<String> {
    match value {
        Value::String(word) => Some(word.clone()),
        Value::Object(map) => map.get("state").and_then(Value::as_str).map(str::to_owned),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HcEvent {
    Upsert(TerminalRecord),
    Labels {
        address: String,
        labels: HashMap<String, String>,
    },
    Removed {
        address: String,
    },
    Status {
        address: String,
        status: Option<String>,
        /// When it was reported, in Unix milliseconds.
        status_ms: Option<u64>,
    },
    /// The program finished as many turns as this.
    Turn {
        address: String,
        turn: u64,
    },
    Title {
        address: String,
        title: String,
    },
    Finished {
        address: String,
        exit_code: Option<i32>,
        /// As in [`TerminalRecord::reason`].
        reason: Option<String>,
    },
    Lost {
        address: String,
    },
    Foreground {
        address: String,
        foreground: Option<Foreground>,
    },
    Snapshot(Vec<TerminalRecord>),
    Disconnected,
}

#[derive(Clone)]
pub struct HcClient {
    inner: Arc<ClientInner>,
}

struct ClientInner {
    server_version: Option<String>,
    features: HashSet<String>,
    methods: HashSet<String>,
    next_id: AtomicU64,
    writer: Arc<UnboundedSender<Vec<u8>>>,
    shared: Arc<SharedState>,
}

struct SharedState {
    state: parking_lot::Mutex<ConnectionState>,
}

#[derive(Default)]
struct ConnectionState {
    disconnected: Option<String>,
    pending: HashMap<u64, PendingCall>,
    // Track stream requests dropped while awaiting a reply so a late reply still sends CLOSE.
    cancelled_stream_requests: HashSet<u64>,
    streams: HashMap<u32, StreamSink>,
}

struct PendingCall {
    reply_sender: oneshot::Sender<Result<Value>>,
    registration: PendingRegistration,
}

enum PendingRegistration {
    None,
    Attach(UnboundedSender<StreamEvent>),
    Subscribe(UnboundedSender<HcEvent>),
}

enum StreamSink {
    Terminal(UnboundedSender<StreamEvent>),
    Events(EventSubscriber),
}

struct EventSubscriber {
    sender: UnboundedSender<HcEvent>,
    last_seq: u64,
    line_buffer: Vec<u8>,
}

struct PendingGuard<'a> {
    shared: &'a SharedState,
    id: u64,
    is_stream_request: bool,
    active: bool,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            let mut state = self.shared.state.lock();
            if state.pending.remove(&self.id).is_some()
                && self.is_stream_request
                && state.disconnected.is_none()
            {
                state.cancelled_stream_requests.insert(self.id);
            }
        }
    }
}

impl ClientInner {
    fn send_frame_best_effort(&self, channel: u32, kind: u8, payload: &[u8]) {
        match encode_frame(channel, kind, payload) {
            Ok(frame) => {
                if self.writer.unbounded_send(frame).is_err() {
                    log::debug!(
                        "hc_client: failed to queue frame kind={kind} on channel {channel}: disconnected"
                    );
                }
            }
            Err(error) => {
                log::warn!(
                    "hc_client: dropping oversized frame kind={kind} on channel {channel}: {error}"
                );
            }
        }
    }
}

impl SharedState {
    fn disconnect(&self, reason: String) {
        let (pending, streams) = {
            let mut state = self.state.lock();
            if state.disconnected.is_some() {
                return;
            }
            state.disconnected = Some(reason.clone());
            state.cancelled_stream_requests.clear();
            (
                std::mem::take(&mut state.pending),
                std::mem::take(&mut state.streams),
            )
        };

        for (_, pending_call) in pending {
            if pending_call
                .reply_sender
                .send(Err(anyhow!("herdr-core disconnected: {reason}")))
                .is_err()
            {
                log::debug!("hc_client: pending call waiter dropped before disconnect notice");
            }
        }

        for (_, sink) in streams {
            match sink {
                StreamSink::Terminal(sender) => {
                    if sender.unbounded_send(StreamEvent::Disconnected).is_err() {
                        log::debug!("hc_client: stream receiver already dropped on disconnect");
                    }
                }
                StreamSink::Events(subscriber) => {
                    if subscriber
                        .sender
                        .unbounded_send(HcEvent::Disconnected)
                        .is_err()
                    {
                        log::debug!("hc_client: event receiver already dropped on disconnect");
                    }
                }
            }
        }
    }

    fn disconnected_error(&self) -> Option<anyhow::Error> {
        self.state
            .lock()
            .disconnected
            .as_ref()
            .map(|reason| anyhow!("herdr-core disconnected: {reason}"))
    }
}

impl HcClient {
    #[cfg(unix)]
    pub fn connect(path: &Path) -> Result<HcClient> {
        let stream = UnixStream::connect(path)
            .with_context(|| format!("connecting to herdr-core socket at {}", path.display()))?;
        let write_stream = stream
            .try_clone()
            .context("cloning herdr-core unix stream for writer")?;
        let mut reader = BufReader::new(stream);

        let hello_request = json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "hello",
            "params": { "framed": true }
        });
        let mut write_handle = write_stream
            .try_clone()
            .context("cloning herdr-core unix stream for hello")?;
        write_handle
            .write_all(format!("{hello_request}\n").as_bytes())
            .context("sending hello request to herdr-core")?;
        write_handle
            .flush()
            .context("flushing hello request to herdr-core")?;
        drop(write_handle);

        let hello_line = read_bounded_line(&mut reader, MAX_PAYLOAD)
            .context("reading hello reply from herdr-core")?
            .ok_or_else(|| anyhow!("herdr-core closed connection during hello handshake"))?;
        let hello_reply: Value =
            serde_json::from_slice(&hello_line).context("parsing hello reply from herdr-core")?;
        if let Some(error) = hello_reply.get("error") {
            return Err(HcError::from_reply(error)).context("herdr-core refused the connection");
        }
        let result = hello_reply
            .get("result")
            .ok_or_else(|| anyhow!("herdr-core hello reply missing result"))?;
        if result.get("framed").and_then(Value::as_bool) != Some(true) {
            bail!("herdr-core refused framed mode during hello handshake");
        }
        let server_version = result
            .get("version")
            .and_then(Value::as_str)
            .filter(|version| !version.is_empty())
            .map(str::to_owned);
        let features = parse_string_set(result.get("features"));
        let methods = parse_string_set(result.get("methods"));

        let (writer_sender, writer_receiver) = unbounded::<Vec<u8>>();
        let writer = Arc::new(writer_sender);
        let weak_writer = Arc::downgrade(&writer);
        let shared = Arc::new(SharedState {
            state: parking_lot::Mutex::new(ConnectionState::default()),
        });

        spawn_writer_thread(write_stream, writer_receiver, shared.clone())?;
        spawn_reader_thread(reader, shared.clone(), weak_writer)?;

        Ok(HcClient {
            inner: Arc::new(ClientInner {
                server_version,
                features,
                methods,
                next_id: AtomicU64::new(1),
                writer,
                shared,
            }),
        })
    }

    #[cfg(not(unix))]
    pub fn connect(_path: &Path) -> Result<HcClient> {
        bail!("herdr-core unix socket client is only supported on unix platforms")
    }

    /// Asks the running server to hand over its live programs and exit, waiting
    /// until it closes the connection so a replacement can take over cleanly.
    #[cfg(unix)]
    pub fn restart_server(path: &Path) -> Result<()> {
        use std::io::Read as _;

        let stream = UnixStream::connect(path)
            .with_context(|| format!("connecting to herdr-core socket at {}", path.display()))?;
        let timeout = Some(std::time::Duration::from_secs(30));
        stream
            .set_read_timeout(timeout)
            .context("setting read timeout for herdr-core restart")?;
        stream
            .set_write_timeout(timeout)
            .context("setting write timeout for herdr-core restart")?;
        let mut writer = stream
            .try_clone()
            .context("cloning herdr-core unix stream for restart")?;
        let request = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "server.restart",
            "params": {}
        });
        writer
            .write_all(format!("{request}\n").as_bytes())
            .context("sending server.restart to herdr-core")?;
        writer
            .flush()
            .context("flushing server.restart to herdr-core")?;
        drop(writer);

        let mut reader = BufReader::new(stream);
        let reply_line = read_bounded_line(&mut reader, MAX_PAYLOAD)
            .context("reading server.restart reply from herdr-core")?
            .ok_or_else(|| anyhow!("herdr-core closed connection during server.restart"))?;
        let reply: Value = serde_json::from_slice(&reply_line)
            .context("parsing server.restart reply from herdr-core")?;
        if let Some(error) = reply.get("error") {
            return Err(HcError::from_reply(error)).context("herdr-core refused server.restart");
        }
        let mut discarded = Vec::new();
        match reader.read_to_end(&mut discarded) {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => Ok(()),
            Err(error) => Err(error).context("waiting for herdr-core to finish restarting"),
        }
    }

    #[cfg(not(unix))]
    pub fn restart_server(_path: &Path) -> Result<()> {
        bail!("herdr-core unix socket client is only supported on unix platforms")
    }

    pub fn server_version(&self) -> Option<&str> {
        self.inner.server_version.as_deref()
    }

    pub fn has_feature(&self, name: &str) -> bool {
        self.inner.features.contains(name)
    }

    pub fn has_method(&self, name: &str) -> bool {
        self.inner.methods.contains(name)
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.call_with_registration(method, params, PendingRegistration::None)
            .await
    }

    /// Starts a program with `terminal.run`. `name` is only a wish: Herdr wants
    /// names to be unique, so a number is added if it is taken, and it goes
    /// without one if Herdr does not accept it.
    pub async fn run(&self, params: Value, name: Option<&str>) -> Result<TerminalRecord> {
        let candidates = name
            .filter(|name| !name.is_empty())
            .into_iter()
            .flat_map(|name| (1..=MAX_NAME_ATTEMPTS).map(|attempt| numbered_name(name, attempt)));
        for candidate in candidates {
            let error = match self.run_as(params.clone(), Some(&candidate)).await {
                Ok(record) => return Ok(record),
                Err(error) => error,
            };
            match HcError::of(&error) {
                Some(refusal) if refusal.kind == "name_taken" => {}
                Some(refusal) if refusal.message.starts_with("bad name") => break,
                _ => return Err(error),
            }
        }
        self.run_as(params, None).await
    }

    async fn run_as(&self, mut params: Value, name: Option<&str>) -> Result<TerminalRecord> {
        if let (Some(object), Some(name)) = (params.as_object_mut(), name) {
            object.insert("name".to_owned(), json!(name));
        }
        let started = self.call("terminal.run", params).await?;
        serde_json::from_value(started).context("reading the started terminal")
    }

    pub async fn attach(
        &self,
        terminal: &str,
        options: AttachOptions,
    ) -> Result<(HcStream, UnboundedReceiver<StreamEvent>)> {
        let (event_sender, event_receiver) = unbounded();
        let params = json!({
            "terminal": terminal,
            "cols": options.cols,
            "rows": options.rows,
            "history": options.history,
            "resumed": options.resumed,
        });
        let result = self
            .call_with_registration(
                "terminal.attach",
                params,
                PendingRegistration::Attach(event_sender),
            )
            .await?;
        let channel =
            parse_channel_id(&result).context("terminal.attach reply missing valid channel id")?;
        let automatic_input = self.has_feature(AUTOMATIC_INPUT_FEATURE)
            && result.get(AUTOMATIC_INPUT_FEATURE).and_then(Value::as_bool) == Some(true);
        let stream = HcStream {
            inner: Arc::new(StreamInner {
                client: self.clone(),
                channel,
                automatic_input,
                closed: AtomicBool::new(false),
            }),
        };
        Ok((stream, event_receiver))
    }

    pub async fn subscribe(&self) -> Result<(Vec<TerminalRecord>, UnboundedReceiver<HcEvent>)> {
        let (event_sender, event_receiver) = unbounded();
        let result = self
            .call_with_registration(
                "events.subscribe",
                json!({}),
                PendingRegistration::Subscribe(event_sender),
            )
            .await?;
        parse_channel_id(&result).context("events.subscribe reply missing valid channel id")?;
        let terminals = parse_terminal_records(result.get("terminals"));
        Ok((terminals, event_receiver))
    }

    async fn call_with_registration(
        &self,
        method: &str,
        params: Value,
        registration: PendingRegistration,
    ) -> Result<Value> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let payload = serde_json::to_vec(&request)
            .with_context(|| format!("serializing request for {method}"))?;
        if payload.len() > MAX_PAYLOAD {
            bail!(
                "request payload for {method} is {} bytes, exceeding limit of {MAX_PAYLOAD} bytes",
                payload.len()
            );
        }
        let frame = encode_frame(0, FRAME_DATA, &payload)?;

        let is_stream_request = !matches!(registration, PendingRegistration::None);
        let (reply_sender, reply_receiver) = oneshot::channel();
        {
            let mut state = self.inner.shared.state.lock();
            if let Some(reason) = &state.disconnected {
                bail!("herdr-core disconnected: {reason}");
            }
            state.pending.insert(
                id,
                PendingCall {
                    reply_sender,
                    registration,
                },
            );
        }

        let mut pending_guard = PendingGuard {
            shared: &self.inner.shared,
            id,
            is_stream_request,
            active: true,
        };

        if self.inner.writer.unbounded_send(frame).is_err() {
            pending_guard.active = false;
            self.inner.shared.state.lock().pending.remove(&id);
            let reason = self
                .inner
                .shared
                .disconnected_error()
                .unwrap_or_else(|| anyhow!("herdr-core writer channel closed"));
            return Err(reason);
        }

        let reply =
            match reply_receiver.await {
                Ok(reply) => {
                    pending_guard.active = false;
                    reply
                }
                Err(_) => {
                    pending_guard.active = false;
                    return Err(self.inner.shared.disconnected_error().unwrap_or_else(|| {
                        anyhow!("herdr-core closed before replying to {method}")
                    }));
                }
            };
        reply
    }
}

#[derive(Clone)]
pub struct HcStream {
    inner: Arc<StreamInner>,
}

struct StreamInner {
    client: HcClient,
    channel: u32,
    automatic_input: bool,
    closed: AtomicBool,
}

impl HcStream {
    pub fn write(&self, bytes: Vec<u8>) {
        self.send_input(FRAME_DATA, bytes);
    }

    pub fn write_automatic(&self, bytes: Vec<u8>) {
        let kind = if self.inner.automatic_input {
            FRAME_AUTOMATIC_INPUT
        } else {
            FRAME_DATA
        };
        self.send_input(kind, bytes);
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        if self.inner.closed.load(Ordering::Acquire) {
            return;
        }
        let mut payload = [0u8; 4];
        payload[0..2].copy_from_slice(&cols.to_le_bytes());
        payload[2..4].copy_from_slice(&rows.to_le_bytes());
        self.inner
            .client
            .inner
            .send_frame_best_effort(self.inner.channel, FRAME_RESIZE, &payload);
    }

    pub fn focus(&self, focused: bool) {
        if self.inner.closed.load(Ordering::Acquire) {
            return;
        }
        self.inner.client.inner.send_frame_best_effort(
            self.inner.channel,
            FRAME_FOCUS,
            &[u8::from(focused)],
        );
    }

    pub fn consumed(&self, bytes: usize) {
        if self.inner.closed.load(Ordering::Acquire) || bytes == 0 {
            return;
        }
        let mut remaining = bytes;
        while remaining > 0 {
            let chunk = remaining.min(u32::MAX as usize) as u32;
            self.inner.client.inner.send_frame_best_effort(
                self.inner.channel,
                FRAME_CREDIT,
                &chunk.to_le_bytes(),
            );
            remaining -= chunk as usize;
        }
    }

    pub fn detach(&self) {
        self.inner.close_once();
    }

    fn send_input(&self, kind: u8, bytes: Vec<u8>) {
        if self.inner.closed.load(Ordering::Acquire) || bytes.is_empty() {
            return;
        }
        for chunk in bytes.chunks(MAX_PAYLOAD) {
            self.inner
                .client
                .inner
                .send_frame_best_effort(self.inner.channel, kind, chunk);
        }
    }
}

impl StreamInner {
    fn close_once(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.client
            .inner
            .shared
            .state
            .lock()
            .streams
            .remove(&self.channel);
        self.client
            .inner
            .send_frame_best_effort(self.channel, FRAME_CLOSE, &[]);
    }
}

impl Drop for StreamInner {
    fn drop(&mut self) {
        self.close_once();
    }
}

#[cfg(unix)]
fn spawn_writer_thread(
    mut stream: UnixStream,
    mut receiver: UnboundedReceiver<Vec<u8>>,
    shared: Arc<SharedState>,
) -> Result<()> {
    use futures::StreamExt as _;

    std::thread::Builder::new()
        .name("hc-client-writer".to_owned())
        .spawn(move || {
            while let Some(frame) = futures::executor::block_on(receiver.next()) {
                if let Err(error) = stream.write_all(&frame) {
                    shared.disconnect(format!("write failed: {error}"));
                    break;
                }
            }
            if let Err(error) = stream.shutdown(Shutdown::Both)
                && error.kind() != std::io::ErrorKind::NotConnected
            {
                log::debug!("hc_client: writer shutdown failed: {error}");
            }
        })
        .context("spawning herdr-core writer thread")?;
    Ok(())
}

#[cfg(unix)]
fn spawn_reader_thread(
    mut reader: BufReader<UnixStream>,
    shared: Arc<SharedState>,
    writer: Weak<UnboundedSender<Vec<u8>>>,
) -> Result<()> {
    std::thread::Builder::new()
        .name("hc-client-reader".to_owned())
        .spawn(move || {
            let reason = loop {
                match read_frame(&mut reader) {
                    Ok(Some((channel, kind, payload))) => {
                        handle_frame(&shared, &writer, channel, kind, payload);
                    }
                    Ok(None) => break "connection closed".to_owned(),
                    Err(error) => break format!("read failed: {error}"),
                }
            };
            shared.disconnect(reason);
        })
        .context("spawning herdr-core reader thread")?;
    Ok(())
}

fn send_control_frame(
    writer: &Weak<UnboundedSender<Vec<u8>>>,
    channel: u32,
    kind: u8,
    payload: &[u8],
) {
    let Some(sender) = writer.upgrade() else {
        return;
    };
    match encode_frame(channel, kind, payload) {
        Ok(frame) => {
            if sender.unbounded_send(frame).is_err() {
                log::debug!(
                    "hc_client: failed to queue control frame kind={kind} on channel {channel}"
                );
            }
        }
        Err(error) => {
            log::warn!(
                "hc_client: failed to encode control frame kind={kind} on channel {channel}: {error}"
            );
        }
    }
}

fn handle_frame(
    shared: &SharedState,
    writer: &Weak<UnboundedSender<Vec<u8>>>,
    channel: u32,
    kind: u8,
    payload: Vec<u8>,
) {
    if channel == 0 {
        if kind == FRAME_DATA {
            handle_rpc_message(shared, writer, &payload);
        } else {
            log::debug!("hc_client: ignoring frame kind={kind} on channel 0");
        }
        return;
    }

    let mut close_channel = false;
    let mut event_credit: Option<u32> = None;
    let mut remove_channel = false;
    let mut terminal_event: Option<StreamEvent> = None;
    let mut events_to_send: Vec<HcEvent> = Vec::new();
    let mut terminal_sender: Option<UnboundedSender<StreamEvent>> = None;
    let mut event_sender: Option<UnboundedSender<HcEvent>> = None;

    {
        let mut state = shared.state.lock();
        if let Some(sink) = state.streams.get_mut(&channel) {
            match sink {
                StreamSink::Terminal(sender) => match kind {
                    FRAME_DATA => {
                        terminal_event = Some(StreamEvent::Output(payload));
                        terminal_sender = Some(sender.clone());
                    }
                    FRAME_RESIZE | FRAME_SIZE_CONTROL => {
                        if let Some((cols, rows)) = parse_size_payload(&payload) {
                            terminal_event = Some(StreamEvent::Resized { cols, rows });
                            terminal_sender = Some(sender.clone());
                        } else {
                            log::warn!(
                                "hc_client: ignoring short resize frame kind={kind} ({} bytes) on channel {channel}",
                                payload.len()
                            );
                        }
                    }
                    FRAME_CLOSE => {
                        terminal_event = Some(parse_close_payload(&payload));
                        terminal_sender = Some(sender.clone());
                        remove_channel = true;
                    }
                    other => {
                        log::debug!(
                            "hc_client: ignoring stream frame kind={other} on channel {channel}"
                        );
                    }
                },
                StreamSink::Events(subscriber) => match kind {
                    FRAME_DATA => {
                        let payload_len = payload.len();
                        match subscriber.push_bytes(&payload) {
                            Ok(events) => {
                                events_to_send = events;
                                event_sender = Some(subscriber.sender.clone());
                                if payload_len > 0 {
                                    event_credit = u32::try_from(payload_len).ok();
                                }
                            }
                            Err(error) => {
                                log::warn!("hc_client: closing event channel {channel}: {error}");
                                events_to_send.push(HcEvent::Disconnected);
                                event_sender = Some(subscriber.sender.clone());
                                remove_channel = true;
                                close_channel = true;
                            }
                        }
                    }
                    FRAME_CLOSE => {
                        events_to_send.push(HcEvent::Disconnected);
                        event_sender = Some(subscriber.sender.clone());
                        remove_channel = true;
                    }
                    other => {
                        log::debug!(
                            "hc_client: ignoring event frame kind={other} on channel {channel}"
                        );
                    }
                },
            }
        } else {
            log::debug!("hc_client: ignoring frame kind={kind} for unknown channel {channel}");
        }
        if remove_channel {
            state.streams.remove(&channel);
        }
    }

    if let (Some(sender), Some(event)) = (terminal_sender, terminal_event)
        && sender.unbounded_send(event).is_err()
    {
        if !remove_channel {
            if shared.state.lock().streams.remove(&channel).is_some() {
                close_channel = true;
            }
        } else {
            log::debug!("hc_client: stream receiver already dropped before close event");
        }
    }

    if let Some(sender) = event_sender {
        let mut receiver_alive = true;
        for event in events_to_send {
            if sender.unbounded_send(event).is_err() {
                receiver_alive = false;
                break;
            }
        }
        if !receiver_alive {
            event_credit = None;
            if !remove_channel {
                if shared.state.lock().streams.remove(&channel).is_some() {
                    close_channel = true;
                }
            } else {
                log::debug!("hc_client: event receiver already dropped before close");
            }
        }
    }

    if let Some(bytes) = event_credit {
        send_control_frame(writer, channel, FRAME_CREDIT, &bytes.to_le_bytes());
    }
    if close_channel {
        send_control_frame(writer, channel, FRAME_CLOSE, &[]);
    }
}

fn handle_rpc_message(
    shared: &SharedState,
    writer: &Weak<UnboundedSender<Vec<u8>>>,
    payload: &[u8],
) {
    let message: Value = match serde_json::from_slice(payload) {
        Ok(value) => value,
        Err(error) => {
            log::warn!("hc_client: failed to parse JSON-RPC frame on channel 0: {error}");
            return;
        }
    };
    let Some(id) = message.get("id").and_then(Value::as_u64) else {
        log::debug!("hc_client: ignoring channel 0 message without numeric id");
        return;
    };

    let (pending, registered_channel) = {
        let mut state = shared.state.lock();
        let Some(pending) = state.pending.remove(&id) else {
            let late_close_channel =
                if state.cancelled_stream_requests.remove(&id) && message.get("error").is_none() {
                    message.get("result").and_then(parse_channel_id)
                } else {
                    None
                };
            drop(state);
            if let Some(channel) = late_close_channel {
                log::debug!(
                    "hc_client: closing channel {channel} from late reply to cancelled request {id}"
                );
                send_control_frame(writer, channel, FRAME_CLOSE, &[]);
            } else {
                log::debug!("hc_client: ignoring reply for unknown request id {id}");
            }
            return;
        };
        let mut registered_channel = None;
        if state.disconnected.is_none()
            && message.get("error").is_none()
            && let Some(result) = message.get("result")
        {
            match &pending.registration {
                PendingRegistration::None => {}
                PendingRegistration::Attach(sender) => {
                    if let Some(channel) = parse_channel_id(result) {
                        state
                            .streams
                            .insert(channel, StreamSink::Terminal(sender.clone()));
                        registered_channel = Some(channel);
                    }
                }
                PendingRegistration::Subscribe(sender) => {
                    if let Some(channel) = parse_channel_id(result) {
                        let initial_seq = result.get("seq").and_then(Value::as_u64).unwrap_or(0);
                        state.streams.insert(
                            channel,
                            StreamSink::Events(EventSubscriber {
                                sender: sender.clone(),
                                last_seq: initial_seq,
                                line_buffer: Vec::new(),
                            }),
                        );
                        registered_channel = Some(channel);
                    }
                }
            }
        }
        (pending, registered_channel)
    };

    let outcome = if let Some(error) = message.get("error") {
        Err(HcError::from_reply(error).into())
    } else if let Some(result) = message.get("result") {
        Ok(result.clone())
    } else {
        Err(anyhow!("herdr-core reply missing both result and error"))
    };

    if pending.reply_sender.send(outcome).is_err() {
        if let Some(channel) = registered_channel {
            shared.state.lock().streams.remove(&channel);
            send_control_frame(writer, channel, FRAME_CLOSE, &[]);
        }
    }
}

impl EventSubscriber {
    fn push_bytes(&mut self, bytes: &[u8]) -> Result<Vec<HcEvent>> {
        if self.line_buffer.len().saturating_add(bytes.len()) > MAX_PAYLOAD {
            bail!("event line buffer exceeded limit of {MAX_PAYLOAD} bytes");
        }
        self.line_buffer.extend_from_slice(bytes);
        let mut events = Vec::new();
        while let Some(newline_index) = self.line_buffer.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.line_buffer.drain(..=newline_index).collect();
            let trimmed = line.trim_ascii();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_slice::<Value>(trimmed) {
                Ok(message) => {
                    if let Some(event) = self.parse_notification(&message) {
                        events.push(event);
                    }
                }
                Err(error) => {
                    log::warn!("hc_client: skipping malformed event line: {error}");
                }
            }
        }
        Ok(events)
    }

    fn parse_notification(&mut self, message: &Value) -> Option<HcEvent> {
        let method = message.get("method").and_then(Value::as_str)?;
        let params = message.get("params")?;
        match method {
            "missed" => {
                if let Some(seq) = params.get("seq").and_then(Value::as_u64) {
                    self.last_seq = seq;
                }
                let terminals = parse_terminal_records(params.get("terminals"));
                Some(HcEvent::Snapshot(terminals))
            }
            "heartbeat" => None,
            "event" => {
                if let Some(seq) = params.get("seq").and_then(Value::as_u64) {
                    if seq <= self.last_seq {
                        return None;
                    }
                    self.last_seq = seq;
                }
                parse_event_params(params)
            }
            other => {
                log::debug!("hc_client: ignoring unknown event notification method {other:?}");
                None
            }
        }
    }
}

fn parse_event_params(params: &Value) -> Option<HcEvent> {
    let event_type = params.get("type").and_then(Value::as_str)?;
    let data = params.get("data").unwrap_or(&Value::Null);
    match event_type {
        "created" | "restarted" => serde_json::from_value::<TerminalRecord>(data.clone())
            .inspect_err(|error| {
                log::warn!("hc_client: failed to parse {event_type} terminal record: {error}");
            })
            .ok()
            .map(HcEvent::Upsert),
        "labels" => {
            // Only a subscriber that newly matches the terminal gets all of it.
            let Some(record) = data.get("record") else {
                let address = params.get("terminal").and_then(Value::as_str)?.to_owned();
                let labels = serde_json::from_value(data.get("labels")?.clone())
                    .inspect_err(|error| {
                        log::warn!("hc_client: failed to parse labels: {error}");
                    })
                    .ok()?;
                return Some(HcEvent::Labels { address, labels });
            };
            serde_json::from_value::<TerminalRecord>(record.clone())
                .inspect_err(|error| {
                    log::warn!("hc_client: failed to parse labels terminal record: {error}");
                })
                .ok()
                .map(HcEvent::Upsert)
        }
        "removed" => {
            let address = params.get("terminal").and_then(Value::as_str)?.to_owned();
            Some(HcEvent::Removed { address })
        }
        "status" => {
            let address = params.get("terminal").and_then(Value::as_str)?.to_owned();
            let status = data.get("status").and_then(extract_status_word);
            let status_ms = data.get("status_ms").and_then(Value::as_u64);
            Some(HcEvent::Status {
                address,
                status,
                status_ms,
            })
        }
        "turn" => {
            let address = params.get("terminal").and_then(Value::as_str)?.to_owned();
            let turn = data.get("turn").and_then(Value::as_u64)?;
            Some(HcEvent::Turn { address, turn })
        }
        "title" => {
            let address = params.get("terminal").and_then(Value::as_str)?.to_owned();
            let title = data
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            Some(HcEvent::Title { address, title })
        }
        "finished" => {
            let address = params.get("terminal").and_then(Value::as_str)?.to_owned();
            let exit_code = data
                .get("exit_code")
                .and_then(Value::as_i64)
                .and_then(|code| i32::try_from(code).ok());
            let reason = data
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some(HcEvent::Finished {
                address,
                exit_code,
                reason,
            })
        }
        "lost" => {
            let address = params.get("terminal").and_then(Value::as_str)?.to_owned();
            Some(HcEvent::Lost { address })
        }
        "foreground" => {
            let address = params.get("terminal").and_then(Value::as_str)?.to_owned();
            let foreground = if data.is_null() {
                None
            } else {
                match serde_json::from_value::<Foreground>(data.clone()) {
                    Ok(foreground) => Some(foreground),
                    Err(error) => {
                        log::warn!("hc_client: failed to parse foreground event: {error}");
                        return None;
                    }
                }
            };
            Some(HcEvent::Foreground {
                address,
                foreground,
            })
        }
        _ => None,
    }
}

fn parse_string_set(value: Option<&Value>) -> HashSet<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn parse_terminal_records(value: Option<&Value>) -> Vec<TerminalRecord> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            serde_json::from_value::<TerminalRecord>(item.clone())
                .inspect_err(|error| {
                    log::warn!("hc_client: skipping malformed terminal record: {error}");
                })
                .ok()
        })
        .collect()
}

fn parse_channel_id(result: &Value) -> Option<u32> {
    result
        .get("channel")
        .and_then(Value::as_u64)
        .and_then(|channel| u32::try_from(channel).ok())
}

fn parse_size_payload(payload: &[u8]) -> Option<(u16, u16)> {
    let cols_bytes: [u8; 2] = payload.get(0..2)?.try_into().ok()?;
    let rows_bytes: [u8; 2] = payload.get(2..4)?.try_into().ok()?;
    Some((
        u16::from_le_bytes(cols_bytes),
        u16::from_le_bytes(rows_bytes),
    ))
}

fn parse_close_payload(payload: &[u8]) -> StreamEvent {
    if payload.is_empty() {
        return StreamEvent::Closed {
            reason: None,
            exit_code: None,
            signal: None,
        };
    }
    match serde_json::from_slice::<Value>(payload) {
        Ok(value) => StreamEvent::Closed {
            reason: value
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_owned),
            exit_code: value
                .get("exit_code")
                .and_then(Value::as_i64)
                .and_then(|code| i32::try_from(code).ok()),
            signal: value
                .get("signal")
                .and_then(Value::as_i64)
                .and_then(|signal| i32::try_from(signal).ok()),
        },
        Err(error) => {
            log::warn!("hc_client: failed to parse close reason payload: {error}");
            StreamEvent::Closed {
                reason: None,
                exit_code: None,
                signal: None,
            }
        }
    }
}

fn numbered_name(name: &str, attempt: usize) -> String {
    if attempt <= 1 {
        return name.chars().take(MAX_NAME_LEN).collect();
    }
    let suffix = format!("-{attempt}");
    let kept = name
        .chars()
        .take(MAX_NAME_LEN.saturating_sub(suffix.len()))
        .collect::<String>();
    format!("{}{suffix}", kept.trim_end_matches('-'))
}

/// What `hc` answered instead of a result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HcError {
    /// A word for programs, such as `not_found` or `blocked`.
    pub kind: String,
    pub message: String,
    pub hint: Option<String>,
}

impl HcError {
    /// The refusal behind `error`, unless the connection was the problem.
    pub fn of(error: &anyhow::Error) -> Option<&Self> {
        error.downcast_ref()
    }

    fn from_reply(error: &Value) -> Self {
        let text = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
        let data = error.get("data");
        Self {
            kind: text(data.and_then(|data| data.get("kind"))).unwrap_or_else(|| "unknown".into()),
            message: text(error.get("message")).unwrap_or_else(|| "rpc error".into()),
            hint: text(data.and_then(|data| data.get("hint"))).filter(|hint| !hint.is_empty()),
        }
    }
}

impl std::fmt::Display for HcError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.kind, self.message)?;
        if let Some(hint) = &self.hint {
            write!(formatter, " (hint: {hint})")?;
        }
        Ok(())
    }
}

impl std::error::Error for HcError {}

fn encode_frame(channel: u32, kind: u8, payload: &[u8]) -> Result<Vec<u8>> {
    if payload.len() > MAX_PAYLOAD {
        bail!(
            "frame payload of {} bytes exceeds limit of {MAX_PAYLOAD} bytes",
            payload.len()
        );
    }
    let len = u32::try_from(payload.len()).context("frame payload length exceeds u32")?;
    let mut frame = Vec::with_capacity(HEADER_LEN + payload.len());
    frame.extend_from_slice(&channel.to_le_bytes());
    frame.push(kind);
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(payload);
    Ok(frame)
}

fn decode_header(header: &[u8; HEADER_LEN]) -> Result<(u32, u8, usize)> {
    let channel_bytes: [u8; 4] = header[0..4]
        .try_into()
        .context("frame header channel slice has wrong length")?;
    let length_bytes: [u8; 4] = header[5..9]
        .try_into()
        .context("frame header length slice has wrong length")?;
    let channel = u32::from_le_bytes(channel_bytes);
    let kind = header[4];
    let length = u32::from_le_bytes(length_bytes) as usize;
    if length > MAX_PAYLOAD {
        bail!("frame of {length} bytes exceeds limit of {MAX_PAYLOAD} bytes");
    }
    Ok((channel, kind, length))
}

#[cfg(unix)]
fn read_frame(reader: &mut impl std::io::Read) -> std::io::Result<Option<(u32, u8, Vec<u8>)>> {
    let mut header = [0u8; HEADER_LEN];
    match reader.read_exact(&mut header) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let (channel, kind, length) = decode_header(&header).map_err(std::io::Error::other)?;
    let mut payload = vec![0u8; length];
    reader.read_exact(&mut payload)?;
    Ok(Some((channel, kind, payload)))
}

#[cfg(unix)]
fn read_bounded_line(
    reader: &mut impl std::io::BufRead,
    limit: usize,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if line.is_empty() {
                Ok(None)
            } else {
                Ok(Some(line))
            };
        }
        if let Some(newline_index) = available.iter().position(|byte| *byte == b'\n') {
            let chunk_len = newline_index + 1;
            if line.len().saturating_add(chunk_len) > limit {
                return Err(std::io::Error::other(format!(
                    "hello reply exceeded limit of {limit} bytes"
                )));
            }
            line.extend_from_slice(&available[..chunk_len]);
            reader.consume(chunk_len);
            return Ok(Some(line));
        }
        let chunk_len = available.len();
        if line.len().saturating_add(chunk_len) > limit {
            return Err(std::io::Error::other(format!(
                "hello reply exceeded limit of {limit} bytes"
            )));
        }
        line.extend_from_slice(available);
        reader.consume(chunk_len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt as _;
    use std::time::Duration;

    #[cfg(unix)]
    use std::os::unix::net::UnixListener;

    #[test]
    fn frame_encode_and_decode_round_trip_and_reject_oversized() {
        let frame = encode_frame(42, FRAME_AUTOMATIC_INPUT, b"hello").unwrap();
        assert_eq!(frame.len(), HEADER_LEN + 5);
        assert_eq!(&frame[0..4], &42u32.to_le_bytes());
        assert_eq!(frame[4], FRAME_AUTOMATIC_INPUT);
        assert_eq!(&frame[5..9], &5u32.to_le_bytes());
        assert_eq!(&frame[9..], b"hello");

        let header: [u8; HEADER_LEN] = frame[..HEADER_LEN].try_into().unwrap();
        assert_eq!(
            decode_header(&header).unwrap(),
            (42, FRAME_AUTOMATIC_INPUT, 5)
        );

        let mut oversized_header = [0u8; HEADER_LEN];
        oversized_header[5..9].copy_from_slice(&((MAX_PAYLOAD + 1) as u32).to_le_bytes());
        assert!(decode_header(&oversized_header).is_err());

        let oversized_payload = vec![0u8; MAX_PAYLOAD + 1];
        assert!(encode_frame(0, FRAME_DATA, &oversized_payload).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn default_socket_path_follows_env_precedence() {
        let lookup = |entries: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                entries
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| OsString::from(value))
            }
        };

        assert_eq!(
            default_socket_path_from(
                lookup(&[
                    ("HC_TERMINAL_SOCKET", "/term.sock"),
                    ("HC_SOCKET", "/override.sock"),
                    ("XDG_RUNTIME_DIR", "/rt"),
                ]),
                |_| true,
                Some(1000),
            ),
            Some(PathBuf::from("/term.sock"))
        );

        assert_eq!(
            default_socket_path_from(
                lookup(&[
                    ("HC_TERMINAL_SOCKET", ""),
                    ("HC_SOCKET", "/override.sock"),
                    ("XDG_RUNTIME_DIR", "/rt"),
                ]),
                |_| true,
                Some(1000),
            ),
            Some(PathBuf::from("/override.sock"))
        );

        assert_eq!(
            default_socket_path_from(
                lookup(&[("XDG_RUNTIME_DIR", "/rt"), ("HC_SESSION", " work ")]),
                |_| false,
                None,
            ),
            Some(PathBuf::from("/rt/herdr-core/work.sock"))
        );

        assert_eq!(
            default_socket_path_from(
                lookup(&[("HOME", "/home/alice")]),
                |path| path == Path::new("/run/user/501"),
                Some(501),
            ),
            Some(PathBuf::from("/run/user/501/herdr-core/default.sock"))
        );

        assert_eq!(
            default_socket_path_from(
                lookup(&[("XDG_STATE_HOME", "/state"), ("HOME", "/home/alice")]),
                |_| false,
                Some(501),
            ),
            Some(PathBuf::from("/state/herdr-core/default/default.sock"))
        );

        assert_eq!(
            default_socket_path_from(lookup(&[("HOME", "/home/alice")]), |_| false, None),
            Some(PathBuf::from(
                "/home/alice/.local/state/herdr-core/default/default.sock"
            ))
        );

        assert_eq!(
            default_socket_path_from(
                lookup(&[("XDG_RUNTIME_DIR", "/rt"), ("HC_SESSION", "bad/name")]),
                |_| false,
                None,
            ),
            None
        );
    }

    #[test]
    fn terminal_record_tolerates_missing_null_and_unknown_fields() {
        let minimal: TerminalRecord = serde_json::from_value(json!({})).unwrap();
        assert_eq!(minimal, TerminalRecord::default());

        let full: TerminalRecord = serde_json::from_value(json!({
            "address": "t7",
            "name": "worker",
            "title": "cargo test",
            "cwd": "/repo",
            "state": "live",
            "status": {"state": "working", "progress": 50, "extra": true},
            "labels": {"role": "agent"},
            "foreground": {"pid": 1234, "name": "cargo", "argv": ["cargo", "test"], "cwd": "/repo", "unknown": 1},
            "future_field": "ignored"
        }))
        .unwrap();
        assert_eq!(full.address, "t7");
        assert_eq!(full.name.as_deref(), Some("worker"));
        assert_eq!(full.status.as_deref(), Some("working"));
        assert_eq!(full.labels.get("role").map(String::as_str), Some("agent"));
        assert_eq!(full.foreground.as_ref().and_then(|fg| fg.pid), Some(1234));

        let cleared: TerminalRecord = serde_json::from_value(json!({
            "address": "t8",
            "title": null,
            "cwd": null,
            "state": null,
            "status": null,
            "labels": null,
            "foreground": null
        }))
        .unwrap();
        assert_eq!(cleared.address, "t8");
        assert_eq!(cleared.status, None);
        assert_eq!(cleared.foreground, None);
    }

    #[test]
    fn event_subscriber_parses_events_filters_seq_and_maps_missed_to_snapshot() {
        let (sender, _) = unbounded();
        let mut subscriber = EventSubscriber {
            sender,
            last_seq: 10,
            line_buffer: Vec::new(),
        };

        let part1 = br#"{"jsonrpc":"2.0","method":"event","params":{"seq":10,"type":"title","terminal":"t1","data":{"title":"stale"}}}
{"jsonrpc":"2.0","method":"heartbeat","params":{"seq":10}}
{"jsonrpc":"2.0","method":"event","params":{"seq":11,"type":"created","terminal":"t1","data":{"address":"t1","state":"live","title":"hi","cwd":"/","labels":{},"extra":1}}}
{"jsonrpc":"2.0","method":"event","params":{"seq":12,"type":"status","terminal":"t1","data":{"status":{"state":"blocked"}}}}
{"jsonrpc":"2.0","method":"event","params":{"seq":13,"type":"title","terminal":"t1","data":{"title":"new"}}}"#;
        let part2 = br#"
{"jsonrpc":"2.0","method":"event","params":{"seq":14,"type":"lost","terminal":"t1","data":{"reason":"signaled"}}}
{"jsonrpc":"2.0","method":"event","params":{"seq":15,"type":"finished","terminal":"t1","data":{"exit_code":7,"reason":"exited"}}}
{"jsonrpc":"2.0","method":"event","params":{"seq":16,"type":"removed","terminal":"t1","data":{}}}
{"jsonrpc":"2.0","method":"event","params":{"seq":17,"type":"size","terminal":"t1","data":{"cols":80,"rows":24}}}
{"jsonrpc":"2.0","method":"missed","params":{"seq":50,"terminals":[{"address":"t2","state":"live","unknown":true}]}}
{"jsonrpc":"2.0","method":"event","params":{"seq":50,"type":"removed","terminal":"t2","data":{}}}
{"jsonrpc":"2.0","method":"event","params":{"seq":51,"type":"labels","terminal":"t3","data":{"labels":{"k":"v"},"record":{"address":"t3","state":"live","labels":{"k":"v"}}}}}
{"jsonrpc":"2.0","method":"event","params":{"seq":52,"type":"foreground","terminal":"t3","data":{"pid":42,"name":"sh","argv":["sh"],"cwd":"/tmp"}}}
{"jsonrpc":"2.0","method":"event","params":{"seq":53,"type":"foreground","terminal":"t3","data":null}}
"#;

        let mut events = subscriber.push_bytes(part1).unwrap();
        events.extend(subscriber.push_bytes(part2).unwrap());

        assert_eq!(
            events,
            vec![
                HcEvent::Upsert(TerminalRecord {
                    address: "t1".into(),
                    state: "live".into(),
                    title: "hi".into(),
                    cwd: "/".into(),
                    ..TerminalRecord::default()
                }),
                HcEvent::Status {
                    address: "t1".into(),
                    status: Some("blocked".into()),
                    status_ms: None,
                },
                HcEvent::Title {
                    address: "t1".into(),
                    title: "new".into(),
                },
                HcEvent::Lost {
                    address: "t1".into()
                },
                HcEvent::Finished {
                    address: "t1".into(),
                    exit_code: Some(7),
                    reason: Some("exited".into()),
                },
                HcEvent::Removed {
                    address: "t1".into()
                },
                HcEvent::Snapshot(vec![TerminalRecord {
                    address: "t2".into(),
                    state: "live".into(),
                    ..TerminalRecord::default()
                }]),
                HcEvent::Upsert(TerminalRecord {
                    address: "t3".into(),
                    state: "live".into(),
                    labels: HashMap::from([("k".into(), "v".into())]),
                    ..TerminalRecord::default()
                }),
                HcEvent::Foreground {
                    address: "t3".into(),
                    foreground: Some(Foreground {
                        pid: Some(42),
                        name: "sh".into(),
                        argv: vec!["sh".into()],
                        cwd: "/tmp".into(),
                    }),
                },
                HcEvent::Foreground {
                    address: "t3".into(),
                    foreground: None,
                },
            ]
        );
    }

    #[cfg(unix)]
    struct TempSocketDir(PathBuf);

    #[cfg(unix)]
    impl TempSocketDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = PathBuf::from(format!("/var/tmp/hcc-{label}-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn socket(&self) -> PathBuf {
            self.0.join("hc.sock")
        }
    }

    #[cfg(unix)]
    impl Drop for TempSocketDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    fn read_hello_line(stream: &mut BufReader<UnixStream>) -> Value {
        use std::io::BufRead as _;
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    #[cfg(unix)]
    fn write_frame(stream: &mut UnixStream, channel: u32, kind: u8, payload: &[u8]) {
        stream
            .write_all(&encode_frame(channel, kind, payload).unwrap())
            .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn concurrent_calls_match_out_of_order_replies_and_format_errors() {
        let dir = TempSocketDir::new("ooo");
        let listener = UnixListener::bind(dir.socket()).unwrap();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let hello = read_hello_line(&mut reader);
            assert_eq!(hello["method"], "hello");
            assert_eq!(hello["params"]["framed"], true);
            writeln!(
                writer,
                r#"{{"jsonrpc":"2.0","id":0,"result":{{"framed":true,"features":["automatic_input"]}}}}"#
            )
            .unwrap();

            let (_, _, p1) = read_frame(&mut reader).unwrap().unwrap();
            let (_, _, p2) = read_frame(&mut reader).unwrap().unwrap();
            let (_, _, p3) = read_frame(&mut reader).unwrap().unwrap();
            let r1: Value = serde_json::from_slice(&p1).unwrap();
            let r2: Value = serde_json::from_slice(&p2).unwrap();
            let r3: Value = serde_json::from_slice(&p3).unwrap();

            let reply3 = json!({
                "jsonrpc": "2.0",
                "id": r3["id"],
                "error": {
                    "code": -32000,
                    "message": "no terminal t9",
                    "data": {"kind": "not_found", "hint": "see hc ls --all"}
                }
            });
            let reply2 = json!({"jsonrpc": "2.0", "id": r2["id"], "result": {"which": "second"}});
            let reply1 = json!({"jsonrpc": "2.0", "id": r1["id"], "result": {"which": "first"}});
            write_frame(&mut writer, 0, FRAME_DATA, reply3.to_string().as_bytes());
            write_frame(&mut writer, 0, FRAME_DATA, reply2.to_string().as_bytes());
            write_frame(&mut writer, 0, FRAME_DATA, reply1.to_string().as_bytes());
        });

        let client = HcClient::connect(&dir.socket()).unwrap();
        assert!(client.has_feature("automatic_input"));
        assert!(!client.has_feature("missing"));

        let (res1, res2, res3) = futures::executor::block_on(async {
            futures::join!(
                client.call("m.first", json!({})),
                client.call("m.second", json!({})),
                client.call("m.third", json!({})),
            )
        });
        assert_eq!(res1.unwrap()["which"], "first");
        assert_eq!(res2.unwrap()["which"], "second");
        let err_text = res3.unwrap_err().to_string();
        assert!(
            err_text.contains("not_found"),
            "missing kind in: {err_text}"
        );
        assert!(
            err_text.contains("see hc ls --all"),
            "missing hint in: {err_text}"
        );

        drop(client);
        server.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn attach_negotiates_automatic_input_preserves_early_bytes_credit_and_close_on_last_drop() {
        let dir = TempSocketDir::new("att");
        let listener = UnixListener::bind(dir.socket()).unwrap();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let _ = read_hello_line(&mut reader);
            let hello_reply = r#"{"jsonrpc":"2.0","id":0,"result":{"framed":true,"features":["automatic_input"]}}"#;
            let mut combined_hello = format!("{hello_reply}\n").into_bytes();
            let stray = json!({"jsonrpc": "2.0", "id": 999, "result": {}});
            combined_hello.extend_from_slice(
                &encode_frame(0, FRAME_DATA, stray.to_string().as_bytes()).unwrap(),
            );
            writer.write_all(&combined_hello).unwrap();

            let (_, _, req_bytes) = read_frame(&mut reader).unwrap().unwrap();
            let req: Value = serde_json::from_slice(&req_bytes).unwrap();
            assert_eq!(req["method"], "terminal.attach");
            assert_eq!(req["params"]["history"], 5000);
            assert_eq!(req["params"]["resumed"], true);
            let reply = json!({
                "jsonrpc": "2.0",
                "id": req["id"],
                "result": {"channel": 5, "automatic_input": true}
            });
            let mut burst = encode_frame(0, FRAME_DATA, reply.to_string().as_bytes()).unwrap();
            burst.extend_from_slice(&encode_frame(5, FRAME_DATA, b"EARLY_BYTES").unwrap());
            burst.extend_from_slice(&encode_frame(5, FRAME_RESIZE, &[80, 0, 24, 0]).unwrap());
            burst.extend_from_slice(
                &encode_frame(5, FRAME_SIZE_CONTROL, &[100, 0, 30, 0, 1]).unwrap(),
            );
            writer.write_all(&burst).unwrap();

            reader
                .get_ref()
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let first = read_frame(&mut reader).unwrap().unwrap();
            assert_eq!(first, (5, FRAME_DATA, b"human".to_vec()));
            let second = read_frame(&mut reader).unwrap().unwrap();
            assert_eq!(second, (5, FRAME_AUTOMATIC_INPUT, b"reply".to_vec()));
            let third = read_frame(&mut reader).unwrap().unwrap();
            assert_eq!(third, (5, FRAME_RESIZE, vec![120, 0, 40, 0]));
            let fourth = read_frame(&mut reader).unwrap().unwrap();
            assert_eq!(fourth, (5, FRAME_FOCUS, vec![1]));
            let fifth = read_frame(&mut reader).unwrap().unwrap();
            assert_eq!(fifth, (5, FRAME_CREDIT, 11u32.to_le_bytes().to_vec()));
            let sixth = read_frame(&mut reader).unwrap().unwrap();
            assert_eq!(sixth, (5, FRAME_CLOSE, Vec::new()));

            let (_, _, req2_bytes) = read_frame(&mut reader).unwrap().unwrap();
            let req2: Value = serde_json::from_slice(&req2_bytes).unwrap();
            let reply2 = json!({
                "jsonrpc": "2.0",
                "id": req2["id"],
                "result": {"channel": 6, "automatic_input": false}
            });
            write_frame(&mut writer, 0, FRAME_DATA, reply2.to_string().as_bytes());
            let fallback = read_frame(&mut reader).unwrap().unwrap();
            assert_eq!(fallback, (6, FRAME_DATA, b"auto-fallback".to_vec()));
            let close2 = read_frame(&mut reader).unwrap().unwrap();
            assert_eq!(close2, (6, FRAME_CLOSE, Vec::new()));
        });

        let client = HcClient::connect(&dir.socket()).unwrap();
        let (stream, mut events) = futures::executor::block_on(client.attach(
            "t1",
            AttachOptions {
                cols: 80,
                rows: 24,
                history: 5000,
                resumed: true,
            },
        ))
        .unwrap();

        let received = futures::executor::block_on(async {
            let e1 = events.next().await.unwrap();
            let e2 = events.next().await.unwrap();
            let e3 = events.next().await.unwrap();
            (e1, e2, e3)
        });
        assert_eq!(received.0, StreamEvent::Output(b"EARLY_BYTES".to_vec()));
        assert_eq!(received.1, StreamEvent::Resized { cols: 80, rows: 24 });
        assert_eq!(
            received.2,
            StreamEvent::Resized {
                cols: 100,
                rows: 30
            }
        );

        let clone = stream.clone();
        stream.write(b"human".to_vec());
        clone.write_automatic(b"reply".to_vec());
        drop(clone);
        stream.resize(120, 40);
        stream.focus(true);
        stream.consumed(11);
        drop(stream);

        let (stream2, _events2) = futures::executor::block_on(client.attach(
            "t1",
            AttachOptions {
                cols: 80,
                rows: 24,
                history: 0,
                resumed: false,
            },
        ))
        .unwrap();
        stream2.write_automatic(b"auto-fallback".to_vec());
        drop(stream2);

        drop(client);
        server.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn write_automatic_falls_back_when_hello_lacks_feature() {
        let dir = TempSocketDir::new("nofeat");
        let listener = UnixListener::bind(dir.socket()).unwrap();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let _ = read_hello_line(&mut reader);
            writeln!(
                writer,
                r#"{{"jsonrpc":"2.0","id":0,"result":{{"framed":true,"features":[]}}}}"#
            )
            .unwrap();
            let (_, _, req_bytes) = read_frame(&mut reader).unwrap().unwrap();
            let req: Value = serde_json::from_slice(&req_bytes).unwrap();
            let reply = json!({
                "jsonrpc": "2.0",
                "id": req["id"],
                "result": {"channel": 3, "automatic_input": true}
            });
            write_frame(&mut writer, 0, FRAME_DATA, reply.to_string().as_bytes());
            let input = read_frame(&mut reader).unwrap().unwrap();
            assert_eq!(input, (3, FRAME_DATA, b"fallback".to_vec()));
            let close = read_frame(&mut reader).unwrap().unwrap();
            assert_eq!(close, (3, FRAME_CLOSE, Vec::new()));
        });

        let client = HcClient::connect(&dir.socket()).unwrap();
        let (stream, _events) =
            futures::executor::block_on(client.attach("t1", AttachOptions::default())).unwrap();
        stream.write_automatic(b"fallback".to_vec());
        stream.detach();
        drop(client);
        server.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn subscribe_sends_credit_handles_fragmented_lines_and_disconnects_on_oversized_frame() {
        let dir = TempSocketDir::new("sub");
        let listener = UnixListener::bind(dir.socket()).unwrap();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let _ = read_hello_line(&mut reader);
            writeln!(
                writer,
                r#"{{"jsonrpc":"2.0","id":0,"result":{{"framed":true,"features":[]}}}}"#
            )
            .unwrap();

            let (_, _, att_req_bytes) = read_frame(&mut reader).unwrap().unwrap();
            let att_req: Value = serde_json::from_slice(&att_req_bytes).unwrap();
            let att_reply =
                json!({"jsonrpc": "2.0", "id": att_req["id"], "result": {"channel": 1}});
            write_frame(&mut writer, 0, FRAME_DATA, att_reply.to_string().as_bytes());

            let (_, _, sub_req_bytes) = read_frame(&mut reader).unwrap().unwrap();
            let sub_req: Value = serde_json::from_slice(&sub_req_bytes).unwrap();
            let sub_reply = json!({
                "jsonrpc": "2.0",
                "id": sub_req["id"],
                "result": {"channel": 2, "seq": 4, "terminals": [{"address": "t1", "state": "live"}]}
            });
            let line = r#"{"jsonrpc":"2.0","method":"event","params":{"seq":5,"type":"title","terminal":"t1","data":{"title":"hello"}}}"#.to_owned() + "\n";
            let split = line.len() / 2;
            let mut burst = encode_frame(0, FRAME_DATA, sub_reply.to_string().as_bytes()).unwrap();
            burst.extend_from_slice(
                &encode_frame(2, FRAME_DATA, &line.as_bytes()[..split]).unwrap(),
            );
            burst.extend_from_slice(
                &encode_frame(2, FRAME_DATA, &line.as_bytes()[split..]).unwrap(),
            );
            writer.write_all(&burst).unwrap();

            let credit1 = read_frame(&mut reader).unwrap().unwrap();
            let credit2 = read_frame(&mut reader).unwrap().unwrap();
            assert_eq!(
                credit1,
                (2, FRAME_CREDIT, (split as u32).to_le_bytes().to_vec())
            );
            assert_eq!(
                credit2,
                (
                    2,
                    FRAME_CREDIT,
                    ((line.len() - split) as u32).to_le_bytes().to_vec()
                )
            );

            let (_, _, _pending_req) = read_frame(&mut reader).unwrap().unwrap();
            let mut bad_header = [0u8; HEADER_LEN];
            bad_header[5..9].copy_from_slice(&((MAX_PAYLOAD + 1) as u32).to_le_bytes());
            writer.write_all(&bad_header).unwrap();
        });

        let client = HcClient::connect(&dir.socket()).unwrap();
        let (_stream, mut stream_events) =
            futures::executor::block_on(client.attach("t1", AttachOptions::default())).unwrap();
        let (snapshot, mut events) = futures::executor::block_on(client.subscribe()).unwrap();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].address, "t1");

        let first_event = futures::executor::block_on(events.next()).unwrap();
        assert_eq!(
            first_event,
            HcEvent::Title {
                address: "t1".into(),
                title: "hello".into(),
            }
        );

        let (call_res, stream_end, event_end) = futures::executor::block_on(async {
            futures::join!(
                client.call("never.replies", json!({})),
                stream_events.next(),
                events.next(),
            )
        });
        assert!(call_res.is_err());
        assert_eq!(stream_end, Some(StreamEvent::Disconnected));
        assert_eq!(event_end, Some(HcEvent::Disconnected));

        server.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn oversized_outgoing_call_is_rejected_without_disconnecting() {
        let dir = TempSocketDir::new("bigcall");
        let listener = UnixListener::bind(dir.socket()).unwrap();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let _ = read_hello_line(&mut reader);
            writeln!(
                writer,
                r#"{{"jsonrpc":"2.0","id":0,"result":{{"framed":true,"features":[]}}}}"#
            )
            .unwrap();
            let (_, _, req_bytes) = read_frame(&mut reader).unwrap().unwrap();
            let req: Value = serde_json::from_slice(&req_bytes).unwrap();
            let reply = json!({"jsonrpc": "2.0", "id": req["id"], "result": {"ok": true}});
            write_frame(&mut writer, 0, FRAME_DATA, reply.to_string().as_bytes());
        });

        let client = HcClient::connect(&dir.socket()).unwrap();
        let huge = "a".repeat(MAX_PAYLOAD + 1);
        let err =
            futures::executor::block_on(client.call("big", json!({"data": huge}))).unwrap_err();
        assert!(err.to_string().contains("exceeding limit"));

        let ok = futures::executor::block_on(client.call("small", json!({}))).unwrap();
        assert_eq!(ok["ok"], true);
        drop(client);
        server.join().unwrap();
    }

    #[test]
    fn close_payload_parses_empty_and_json_reason() {
        assert_eq!(
            parse_close_payload(b""),
            StreamEvent::Closed {
                reason: None,
                exit_code: None,
                signal: None,
            }
        );
        assert_eq!(
            parse_close_payload(br#"{"reason":"exited","exit_code":0,"signal":null}"#),
            StreamEvent::Closed {
                reason: Some("exited".into()),
                exit_code: Some(0),
                signal: None,
            }
        );
        assert_eq!(
            parse_close_payload(br#"{"reason":"signaled","exit_code":null,"signal":15}"#),
            StreamEvent::Closed {
                reason: Some("signaled".into()),
                exit_code: None,
                signal: Some(15),
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn cancelled_attach_and_subscribe_close_late_reply_channels() {
        let dir = TempSocketDir::new("cancel");
        let listener = UnixListener::bind(dir.socket()).unwrap();
        let (cancelled_tx, cancelled_rx) = std::sync::mpsc::channel::<()>();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            reader
                .get_ref()
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let _ = read_hello_line(&mut reader);
            writeln!(
                writer,
                r#"{{"jsonrpc":"2.0","id":0,"result":{{"framed":true,"features":[]}}}}"#
            )
            .unwrap();

            let (_, _, att_bytes) = read_frame(&mut reader).unwrap().unwrap();
            let (_, _, sub_bytes) = read_frame(&mut reader).unwrap().unwrap();
            let (_, _, err_bytes) = read_frame(&mut reader).unwrap().unwrap();
            let att_req: Value = serde_json::from_slice(&att_bytes).unwrap();
            let sub_req: Value = serde_json::from_slice(&sub_bytes).unwrap();
            let err_req: Value = serde_json::from_slice(&err_bytes).unwrap();
            assert_eq!(att_req["method"], "terminal.attach");
            assert_eq!(sub_req["method"], "events.subscribe");
            assert_eq!(err_req["method"], "terminal.attach");

            cancelled_rx.recv_timeout(Duration::from_secs(5)).unwrap();

            let att_reply = json!({
                "jsonrpc": "2.0",
                "id": att_req["id"],
                "result": {"channel": 7}
            });
            let sub_reply = json!({
                "jsonrpc": "2.0",
                "id": sub_req["id"],
                "result": {"channel": 8, "seq": 1, "terminals": []}
            });
            let err_reply = json!({
                "jsonrpc": "2.0",
                "id": err_req["id"],
                "error": {"code": -32000, "message": "gone", "data": {"kind": "not_found", "hint": ""}}
            });
            write_frame(&mut writer, 0, FRAME_DATA, att_reply.to_string().as_bytes());
            write_frame(&mut writer, 0, FRAME_DATA, sub_reply.to_string().as_bytes());
            write_frame(&mut writer, 0, FRAME_DATA, err_reply.to_string().as_bytes());

            let mut closed_channels = Vec::new();
            let mut answered_status = false;
            while closed_channels.len() < 2 || !answered_status {
                let (channel, kind, payload) = read_frame(&mut reader).unwrap().unwrap();
                match (channel, kind) {
                    (ch, FRAME_CLOSE) => {
                        assert!(payload.is_empty());
                        closed_channels.push(ch);
                    }
                    (0, FRAME_DATA) => {
                        let ping_req: Value = serde_json::from_slice(&payload).unwrap();
                        assert_eq!(ping_req["method"], "server.status");
                        let ping_reply =
                            json!({"jsonrpc": "2.0", "id": ping_req["id"], "result": {"ok": true}});
                        write_frame(
                            &mut writer,
                            0,
                            FRAME_DATA,
                            ping_reply.to_string().as_bytes(),
                        );
                        answered_status = true;
                    }
                    other => panic!("unexpected frame: {other:?}"),
                }
            }
            closed_channels.sort_unstable();
            assert_eq!(closed_channels, vec![7, 8]);
        });

        let client = HcClient::connect(&dir.socket()).unwrap();
        futures::executor::block_on(async {
            let attach_future = client.attach("t1", AttachOptions::default());
            futures::pin_mut!(attach_future);
            assert!(futures::poll!(&mut attach_future).is_pending());

            let subscribe_future = client.subscribe();
            futures::pin_mut!(subscribe_future);
            assert!(futures::poll!(&mut subscribe_future).is_pending());

            let err_attach_future = client.attach("t-missing", AttachOptions::default());
            futures::pin_mut!(err_attach_future);
            assert!(futures::poll!(&mut err_attach_future).is_pending());
        });
        // All three futures are now dropped while their replies have not been sent yet.
        assert_eq!(
            client
                .inner
                .shared
                .state
                .lock()
                .cancelled_stream_requests
                .len(),
            3
        );
        cancelled_tx.send(()).unwrap();

        let status = futures::executor::block_on(client.call("server.status", json!({}))).unwrap();
        assert_eq!(status["ok"], true);
        assert!(
            client
                .inner
                .shared
                .state
                .lock()
                .cancelled_stream_requests
                .is_empty()
        );

        drop(client);
        server.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn connect_reads_server_version_and_methods_from_hello() {
        let dir = TempSocketDir::new("hello");
        let listener = UnixListener::bind(dir.socket()).unwrap();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let _ = read_hello_line(&mut reader);
            writeln!(
                writer,
                r#"{{"jsonrpc":"2.0","id":0,"result":{{"framed":true,"version":"0.1.23","features":["attach","status"],"methods":["hello","terminal.run"]}}}}"#
            )
            .unwrap();
        });

        let client = HcClient::connect(&dir.socket()).unwrap();
        assert_eq!(client.server_version(), Some("0.1.23"));
        assert!(client.has_feature("attach"));
        assert!(client.has_feature("status"));
        assert!(!client.has_feature("events"));
        assert!(client.has_method("terminal.run"));
        assert!(!client.has_method("terminal.keep"));

        drop(client);
        server.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn restart_server_waits_for_close_and_surfaces_refusals() {
        let dir = TempSocketDir::new("restart");
        let listener = UnixListener::bind(dir.socket()).unwrap();
        let (closed_tx, closed_rx) = std::sync::mpsc::channel::<()>();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let request = read_hello_line(&mut reader);
            assert_eq!(request["method"], "server.restart");
            writeln!(
                writer,
                r#"{{"jsonrpc":"2.0","id":1,"result":{{"stopped":true}}}}"#
            )
            .unwrap();
            writer.flush().unwrap();
            std::thread::sleep(Duration::from_millis(50));
            closed_tx.send(()).unwrap();
            drop(writer);
            drop(reader);

            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let _ = read_hello_line(&mut reader);
            writeln!(
                writer,
                r#"{{"jsonrpc":"2.0","id":1,"error":{{"code":-32601,"message":"method not found","data":{{"kind":"unknown_method"}}}}}}"#
            )
            .unwrap();
        });

        HcClient::restart_server(&dir.socket()).unwrap();
        assert!(
            closed_rx.try_recv().is_ok(),
            "restart_server returned before the server closed the socket"
        );
        let error = HcClient::restart_server(&dir.socket()).unwrap_err();
        assert_eq!(
            HcError::of(&error).map(|error| error.kind.as_str()),
            Some("unknown_method")
        );

        server.join().unwrap();
    }
}
