//! The Model Context Protocol over standard input and output.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use agent_hub_client::{Chat, ClientKind, ProjectState, SESSION_VARIABLE, TOOL_SERVER, now_ms};
use agent_launch::note_conversation;
use anyhow::Result;
use futures::channel::oneshot;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::hub_link::{self, variable};
use crate::input::Input;
use crate::tools::{self, ToolOutput, Tools};

/// The argument that starts the program in the place of its former version.
pub const TAKE_OVER: &str = "take-over";
const PROGRAM: &str = "INTENDO_TOOL_LIFETIME";

/// Newest first.
const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const PARSE_ERROR: i32 = -32700;

/// Serves the CLI that started this program, until it closes the connection. `client`
/// is its name if it has introduced itself to a former version of this program.
pub fn serve(client: Option<&str>) -> Result<()> {
    // exec keeps the pid. A newly launched service, even with the same pid later,
    // must ask again.
    let program = client
        .and_then(|_| variable(PROGRAM))
        .filter(|key| key.starts_with(&format!("{}-", std::process::id())))
        .unwrap_or_else(|| format!("{}-{}", std::process::id(), now_ms()));
    let server = Arc::new(Server {
        program,
        ..Server::default()
    });
    if let Some(client) = client {
        server.introduce(client)?;
        notify("notifications/tools/list_changed", json!({}));
    }
    let mut input = Input::open()?;
    #[cfg(target_os = "macos")]
    server.watch_signals()?;
    loop {
        let line = match input.next_line(|program| server.hand_over(program)) {
            Ok(Some(line)) => line,
            result => {
                server.shutdown()?;
                return result.map(|_| ());
            }
        };
        if !line.trim().is_empty() {
            server.receive(&line);
        }
    }
}

#[derive(Deserialize)]
struct Message {
    id: Option<Value>,
    method: Option<String>,
    #[serde(default)]
    params: Map<String, Value>,
}

/// One tool call, and its connection to whoever made it.
pub struct Call {
    pub cancelled: oneshot::Receiver<()>,
    progress_token: Option<Value>,
    progress: u64,
}

impl Call {
    /// Keeps the caller from giving up, and tells it what is happening.
    pub fn report_progress(&mut self, message: &str) {
        if let Some(token) = &self.progress_token {
            self.progress += 1;
            notify(
                "notifications/progress",
                json!({
                    "progressToken": token,
                    "progress": self.progress,
                    "message": message,
                }),
            );
        }
    }
}

#[derive(Default)]
struct Server {
    program: String,
    /// Set by `initialize`, which says who the caller is.
    tools: OnceLock<Arc<Tools>>,
    client_name: OnceLock<String>,
    /// The tools as the caller last got them.
    listed: Arc<Mutex<Option<Value>>>,
    /// The calls that are running. Dropping an entry cancels it.
    calls: Mutex<HashMap<String, oneshot::Sender<()>>>,
    /// The one that the last call came from.
    conversation: Mutex<Option<String>>,
}

impl Server {
    fn shutdown(&self) -> Result<()> {
        if let Some(tools) = self.tools.get() {
            tools.look.shutdown()?;
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn watch_signals(self: &Arc<Self>) -> Result<()> {
        use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
        use signal_hook::iterator::Signals;

        let server = Arc::downgrade(self);
        let mut signals = Signals::new([SIGTERM, SIGINT, SIGHUP])?;
        std::thread::Builder::new()
            .name("tool shutdown".into())
            .spawn(move || {
                if let Some(signal) = signals.forever().next() {
                    if let Some(server) = server.upgrade()
                        && let Err(error) = server.shutdown()
                    {
                        log::error!("stopping the terminal: {error:#}");
                    }
                    std::process::exit(128 + signal);
                }
            })?;
        Ok(())
    }

    fn receive(self: &Arc<Self>, line: &str) {
        let message = match serde_json::from_str::<Message>(line) {
            Ok(message) => message,
            Err(error) => {
                let error = failure(PARSE_ERROR, &format!("unreadable message: {error}"));
                return respond(Value::Null, Err(error));
            }
        };
        let Some(id) = message.id else {
            if message.method.as_deref() == Some("notifications/cancelled")
                && let Some(id) = message.params.get("requestId")
            {
                lock(&self.calls).remove(&id.to_string());
            }
            return;
        };
        let Some(method) = message.method else {
            return respond(id, Err(failure(INVALID_REQUEST, "there is no method")));
        };
        let params = message.params;
        match method.as_str() {
            // In order, because everything else depends on it.
            "initialize" => respond(id, self.initialize(&params)),
            "ping" => respond(id, Ok(json!({}))),
            "tools/list" => self
                .in_background(move |server| respond(id, server.list_tools(conversation(&params)))),
            "tools/call" => self.call_tool(id, params),
            _ => {
                let error = failure(METHOD_NOT_FOUND, &format!("there is no method {method}"));
                respond(id, Err(error));
            }
        }
    }

    /// Calls can take long, and others come in meanwhile.
    fn in_background(self: &Arc<Self>, work: impl FnOnce(&Self) + Send + 'static) {
        let server = self.clone();
        std::thread::spawn(move || work(&server));
    }

    fn initialize(&self, params: &Map<String, Value>) -> Result<Value, Value> {
        let client_name = params
            .get("clientInfo")
            .and_then(|client| client.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("assistant");
        let tools = self
            .introduce(client_name)
            .map_err(|error| failure(INVALID_REQUEST, &format!("{error:#}")))?;

        let requested = params.get("protocolVersion").and_then(Value::as_str);
        let version = PROTOCOL_VERSIONS
            .iter()
            .find(|version| requested == Some(**version))
            .or(PROTOCOL_VERSIONS.first());
        Ok(json!({
            "protocolVersion": version,
            "capabilities": { "tools": { "listChanged": true } },
            "serverInfo": { "name": TOOL_SERVER, "version": env!("CARGO_PKG_VERSION") },
            "instructions": tools.instructions(),
        }))
    }

    fn introduce(&self, client_name: &str) -> Result<&Arc<Tools>> {
        if let Some(tools) = self.tools.get() {
            return Ok(tools);
        }
        let caller = hub_link::caller(client_name)?;
        let role = match &caller {
            ClientKind::AgentTools { .. } => tools::role()?,
            _ => None,
        };
        self.client_name.get_or_init(|| client_name.to_owned());
        let tools = self
            .tools
            .get_or_init(|| Arc::new(Tools::new(caller, role, client_name)));
        // From now on others can see that this agent is able to reply. Whoever
        // is no agent only needs the hub when it uses a tool.
        if tools.hub().has_terminal() || variable(PROGRAM).as_ref() == Some(&self.program) {
            self.connect(tools);
        }
        Ok(tools)
    }

    /// Becomes `program`, unless something is still to be answered. Only comes back if
    /// that does not happen.
    fn hand_over(self: &Arc<Self>, program: &Path) {
        // Whatever works on an answer holds the server.
        if Arc::strong_count(self) > 1 {
            return;
        }
        let tools = self.tools.get();
        if let Some(tools) = tools
            && let Err(error) = tools.look.finish(|_| Ok(()))
        {
            log::error!("stopping the terminal before the update: {error:#}");
            return;
        }
        // So that nothing is cut off in the middle of a message.
        let _output = std::io::stdout().lock();
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;

            let mut successor = std::process::Command::new(program);
            successor.env(PROGRAM, &self.program);
            if tools.is_some_and(|tools| tools.hub().has_terminal()) {
                successor.env(hub_link::IN_TERMINAL, std::process::id().to_string());
            }
            if let Some(client_name) = self.client_name.get() {
                successor.args([TAKE_OVER, client_name]);
            }
            let error = successor.exec();
            log::warn!("handing over to {}: {error}", program.display());
        }
    }

    fn connect(&self, tools: &Arc<Tools>) {
        let listed = self.listed.clone();
        let program = self.program.clone();
        let connected = tools.hub().start(self.program.clone(), {
            let tools = tools.clone();
            move |project, publish| {
                tools.update_role(project);
                let current = list(&tools, project, &program, None);
                update_list(&listed, current, publish, || {
                    notify("notifications/tools/list_changed", json!({}));
                });
            }
        });
        if let Err(error) = connected {
            log::error!("{error:#}");
        }
    }

    fn list_tools(&self, conversation: Option<&str>) -> Result<Value, Value> {
        let tools = self.initialized()?;
        let project = match tools.hub().started() {
            true => tools.hub().project().unwrap_or_else(|error| {
                log::warn!("listing the tools without knowing the project: {error:#}");
                ProjectState::default()
            }),
            false => ProjectState::default(),
        };
        let project = match conversation {
            Some(conversation) if tools.hub().started() && !tools.hub().has_terminal() => {
                let chat = self.chat(Some(conversation.to_owned()));
                let its = tools.for_chat(chat, &project).hub().project();
                its.unwrap_or(project)
            }
            _ => project,
        };
        let tools = list(tools, &project, &self.program, conversation);
        *lock(&self.listed) = Some(tools.clone());
        Ok(json!({ "tools": tools }))
    }

    fn chat(&self, conversation: Option<String>) -> Chat {
        Chat {
            program: self.program.clone(),
            conversation,
        }
    }

    fn initialized(&self) -> Result<&Arc<Tools>, Value> {
        self.tools
            .get()
            .ok_or_else(|| failure(INVALID_REQUEST, "initialize comes first"))
    }

    /// Codex says with each call which conversation makes it. That is how it is known
    /// later what the agent used.
    fn note_conversation(&self, conversation: Option<&str>) {
        if !self
            .tools
            .get()
            .is_some_and(|tools| tools.hub().has_terminal())
        {
            return;
        }
        let (Some(conversation), Some(session)) = (conversation, variable(SESSION_VARIABLE)) else {
            return;
        };
        let mut noted = lock(&self.conversation);
        if noted.as_deref() != Some(conversation) {
            *noted = Some(conversation.to_owned());
            if let Err(error) = note_conversation(Path::new(&session), conversation) {
                log::warn!("noting the conversation: {error:#}");
            }
        }
    }

    fn call_tool(self: &Arc<Self>, id: Value, mut params: Map<String, Value>) {
        let conversation = conversation(&params).map(str::to_owned);
        self.note_conversation(conversation.as_deref());
        let (sender, cancelled) = oneshot::channel();
        let key = id.to_string();
        lock(&self.calls).insert(key.clone(), sender);
        let call = Call {
            cancelled,
            progress_token: params
                .get("_meta")
                .and_then(|meta| meta.get("progressToken"))
                .cloned(),
            progress: 0,
        };
        self.in_background(move |server| {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let arguments = match params.remove("arguments") {
                Some(Value::Object(arguments)) => arguments,
                _ => Map::new(),
            };
            let result = server.run_tool(&name, arguments, call, conversation);
            // Whoever cancelled a call does not expect a reply to it.
            if lock(&server.calls).remove(&key).is_some() {
                respond(id, result);
            }
        });
    }

    fn run_tool(
        &self,
        name: &str,
        arguments: Map<String, Value>,
        call: Call,
        conversation: Option<String>,
    ) -> Result<Value, Value> {
        let tools = self.initialized()?;
        if name != agent_hub_client::Tool::Look.name() {
            self.connect(tools);
        }
        let scoped;
        let tools = if tools.hub().has_terminal() || name == agent_hub_client::Tool::Look.name() {
            tools.as_ref()
        } else {
            let hub = tools.hub();
            let project = hub
                .look_for_chats(&self.program)
                .and_then(|()| hub.project())
                .map_err(|error| failure(INVALID_REQUEST, &format!("{error:#}")))?;
            scoped = tools.for_chat(self.chat(conversation), &project);
            &scoped
        };
        let output = tools
            .call(name, arguments, call)
            .ok_or_else(|| failure(INVALID_PARAMS, &format!("there is no tool {name}")))?
            .unwrap_or_else(|error| ToolOutput::error(format!("{error:#}")));
        Ok(json!({
            "content": [{ "type": "text", "text": output.text }],
            "isError": output.is_error,
        }))
    }
}

fn conversation(params: &Map<String, Value>) -> Option<&str> {
    let meta = params.get("_meta")?;
    ["ai.opencode/sessionID", "threadId"]
        .into_iter()
        .find_map(|key| meta.get(key)?.as_str().filter(|id| !id.is_empty()))
}

fn list(tools: &Tools, project: &ProjectState, program: &str, conversation: Option<&str>) -> Value {
    if tools.hub().has_terminal() {
        return tools.definitions(project);
    }
    let tools = tools.for_chat(
        Chat {
            program: program.into(),
            conversation: conversation.map(str::to_owned),
        },
        project,
    );
    if conversation.is_some() {
        tools.definitions(project)
    } else {
        tools.shared_definitions(project)
    }
}

fn update_list(
    listed: &Mutex<Option<Value>>,
    current: Value,
    publish: impl FnOnce(),
    changed: impl FnOnce(),
) {
    let mut listed = lock(listed);
    // The CLI can ask for the list as soon as the notification reaches stdout.
    publish();
    if listed.as_ref().is_some_and(|listed| *listed != current) {
        *listed = Some(current);
        changed();
    }
}

fn failure(code: i32, message: &str) -> Value {
    json!({ "code": code, "message": message })
}

fn respond(id: Value, result: Result<Value, Value>) {
    write(&match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
    });
}

fn notify(method: &str, params: Value) {
    write(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
}

fn write(message: &Value) {
    let mut output = std::io::stdout().lock();
    if let Err(error) = writeln!(output, "{message}").and_then(|()| output.flush()) {
        log::warn!("writing to the CLI: {error}");
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[test]
fn only_a_changed_list_is_announced_and_it_is_readable_by_then() {
    use std::cell::Cell;

    let listed = Mutex::new(None);
    let published = Cell::new(0);
    let mut notices = Vec::new();
    let before = json!(["maker"]);
    let after = json!(["maker", "careful"]);
    for (number, current) in [(1, &before), (2, &before), (3, &after), (4, &after)] {
        update_list(
            &listed,
            current.clone(),
            || published.set(number),
            || notices.push(published.get()),
        );
        if number == 1 {
            *lock(&listed) = Some(before.clone());
        }
    }
    assert_eq!(notices, [3]);
    assert_eq!(published.get(), 4);
}
