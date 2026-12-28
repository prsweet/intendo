//! The connection to the hub, which comes back by itself when the hub is
//! replaced.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use agent_hub_client::{
    Agent, Call, Chat, ChatTerminal, ChatTerminals, ClientKind, HubClient, HubEvent, HubEvents,
    HubLocation, LOCK_VARIABLE, OWN_TOOLS_VARIABLE, ProjectState, ROLE_VARIABLE, Seat,
    WatchProject,
};
use anyhow::{Context as _, Result, anyhow};
use futures::StreamExt as _;
use futures::executor::block_on;
use serde_json::json;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RETRY_INTERVAL: Duration = Duration::from_secs(5);
const HERDR_TRIES: usize = 15;
const HERDR_RETRY_INTERVAL: Duration = Duration::from_millis(200);

pub fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// Who calls, from what surrounds this program.
pub fn caller(client_name: &str) -> Result<ClientKind> {
    let is_started_by_us = [ROLE_VARIABLE, OWN_TOOLS_VARIABLE]
        .iter()
        .any(|name| variable(name).is_some());
    let terminal = variable("HC_TERMINAL_ID")
        .filter(|terminal| is_started_by_us || was_in_terminal() || is_in(terminal));
    #[cfg(unix)]
    let terminal = terminal.filter(|terminal| crate::terminal_owner::owns_terminal(terminal));
    if let Some(terminal) = terminal {
        return Ok(ClientKind::AgentTools { terminal });
    }
    Ok(ClientKind::Assistant {
        name: client_name.to_owned(),
        directory: std::env::current_dir().context("finding the current folder")?,
    })
}

/// Told to the newer version that takes the place of this program, which keeps its number.
/// Herdr can be replaced at the same moment, and could not be asked.
pub const IN_TERMINAL: &str = "INTENDO_IN_TERMINAL";

fn was_in_terminal() -> bool {
    variable(IN_TERMINAL) == Some(std::process::id().to_string())
}

/// Whether this program runs in that terminal. The variable alone doesn't say so for a chat
/// of the user's own: some CLIs start their tools from one service in the background, which
/// has the variables of the chat that was opened first, serves all others too, and goes on
/// when that terminal is closed.
fn is_in(terminal: &str) -> bool {
    for _ in 0..HERDR_TRIES {
        match first_process(terminal) {
            Ok(first) => return first.is_some() && first == session(),
            // It is away for a moment when it is replaced by a newer one.
            Err(error) => log::warn!("asking who runs in {terminal}: {error:#}"),
        }
        std::thread::sleep(HERDR_RETRY_INTERVAL);
    }
    false
}

/// A terminal is a session, which has the number of its first process.
#[cfg(unix)]
fn session() -> Option<i64> {
    let session = rustix::process::getsid(None).ok()?;
    Some(session.as_raw_nonzero().get().into())
}

#[cfg(not(unix))]
fn session() -> Option<i64> {
    None
}

fn first_process(terminal: &str) -> Result<Option<i64>> {
    let path = hc_client::default_socket_path().context("Herdr has no socket path")?;
    let client = hc_client::HcClient::connect(&path)?;
    let terminal = json!({ "terminal": terminal });
    let record = match block_on(client.call("terminal.get", terminal)) {
        Ok(record) => record,
        // It answered, and there is no such terminal.
        Err(error) if hc_client::HcError::of(&error).is_some() => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(record["pid"].as_i64().filter(|_| record["state"] == "live"))
}

/// The hub of the Herdr that this program belongs to.
pub struct Hub {
    location: HubLocation,
    program: PathBuf,
}

impl Hub {
    pub fn find() -> Result<Self> {
        let herdr_socket = hc_client::default_socket_path().context("Herdr has no socket path")?;
        Ok(Self {
            location: HubLocation::for_herdr(herdr_socket)?,
            program: std::env::current_exe().context("finding this program")?,
        })
    }

    pub fn connect(&self, caller: &ClientKind) -> Result<(HubClient, HubEvents)> {
        match variable(LOCK_VARIABLE) {
            Some(_) => HubClient::connect(&self.location.socket(), caller),
            None => self.location.connect_or_start(&self.program, caller),
        }
    }
}

pub struct HubLink {
    caller: ClientKind,
    chat: Option<Chat>,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    terminals: Vec<ChatTerminal>,
    is_started: bool,
    client: Option<HubClient>,
    project: Option<ProjectState>,
    error: Option<String>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update(&self, update: impl FnOnce(&mut State)) {
        update(&mut self.state());
        self.changed.notify_all();
    }
}

impl HubLink {
    pub fn new(caller: ClientKind) -> Self {
        Self {
            caller,
            chat: None,
            shared: Arc::default(),
        }
    }

    pub fn has_terminal(&self) -> bool {
        matches!(self.caller, ClientKind::AgentTools { .. })
    }

    pub fn for_chat(&self, chat: Chat) -> Self {
        Self {
            caller: self.caller.clone(),
            chat: Some(chat),
            shared: self.shared.clone(),
        }
    }

    /// Whether one of the chats of this service leads the project that it belongs to.
    pub fn shared_manager(&self) -> bool {
        let state = self.shared.state();
        let mut chats = state.terminals.iter();
        chats.any(|entry| entry.conversation.is_some() && entry.leads)
    }

    /// The terminal that shows this chat of a service.
    fn linked(&self) -> Option<ChatTerminal> {
        let conversation = &self.chat.as_ref()?.conversation;
        let state = self.shared.state();
        let mut chats = state.terminals.iter();
        chats
            .find(|entry| entry.conversation == *conversation)
            .cloned()
    }

    pub fn leads(&self, project: &ProjectState) -> bool {
        match &self.caller {
            ClientKind::Assistant { .. } => self.linked().is_some_and(|entry| entry.leads),
            _ => self
                .caller_in(project)
                .is_some_and(|agent| agent.seat == Some(Seat::ProjectManager)),
        }
    }

    /// Asks again which chats of a service are in which terminal. It hears of changes only in
    /// the project of its folder, and a chat can belong to another one.
    pub fn look_for_chats(&self, program: &str) -> Result<()> {
        let terminals = block_on(self.client()?.call(ChatTerminals {
            program: program.to_owned(),
        }))?;
        self.shared.state().terminals = terminals;
        Ok(())
    }

    pub fn started(&self) -> bool {
        self.shared.state().is_started
    }

    pub fn caller_in<'a>(&self, project: &'a ProjectState) -> Option<&'a Agent> {
        match &self.caller {
            ClientKind::AgentTools { terminal } => project.agent(terminal),
            ClientKind::Assistant { .. } => project.agent(&self.linked()?.terminal),
            _ => None,
        }
    }

    /// Connects and stays connected. `on_change` is called whenever something
    /// in the project changed.
    pub fn start(
        &self,
        program: String,
        on_change: impl Fn(&ProjectState) + Send + 'static,
    ) -> Result<()> {
        if std::mem::replace(&mut self.shared.state().is_started, true) {
            return Ok(());
        }
        let hub = Hub::find()?;
        let caller = self.caller.clone();
        let program = (!self.has_terminal()).then_some(program);
        let shared = self.shared.clone();
        std::thread::Builder::new()
            .name("hub-link".into())
            .spawn(move || {
                loop {
                    let ended = hub.connect(&caller).and_then(|(client, events)| {
                        block_on(follow(
                            &shared,
                            client,
                            events,
                            program.as_deref(),
                            &on_change,
                        ))
                    });
                    let error = ended.err().map(|error| format!("{error:#}"));
                    let has_failed = error.is_some();
                    shared.update(|state| {
                        state.client = None;
                        state.terminals.clear();
                        state.error = error;
                    });
                    if has_failed {
                        std::thread::sleep(RETRY_INTERVAL);
                    }
                }
            })
            .context("starting the connection to the agents' hub")?;
        Ok(())
    }

    /// Repeats the call if the hub was replaced meanwhile: one that leaves
    /// answers everything it has dealt with first.
    pub fn call<C: Call + Clone>(&self, call: C) -> Result<C::Reply> {
        let client = self.client()?;
        match block_on(client.call(call.clone())) {
            Err(_) if !client.is_connected() => block_on(self.client()?.call(call)),
            reply => reply,
        }
    }

    /// Waits until the hub is there.
    pub fn client(&self) -> Result<HubClient> {
        let client =
            self.connected(|state| state.client.clone().filter(HubClient::is_connected))?;
        Ok(match &self.chat {
            Some(chat) => client.for_chat(chat.clone()),
            None => client,
        })
    }

    /// The project that the caller belongs to.
    pub fn project(&self) -> Result<ProjectState> {
        let project = self.connected(|state| state.project.clone())?;
        match self.linked() {
            Some(entry) if project.agent(&entry.terminal).is_none() => {
                self.call(WatchProject { directory: None })
            }
            _ => Ok(project),
        }
    }

    fn connected<T>(&self, get: impl Fn(&State) -> Option<T>) -> Result<T> {
        let (state, _) = self
            .shared
            .changed
            .wait_timeout_while(self.shared.state(), CONNECT_TIMEOUT, |state| {
                get(state).is_none() && state.error.is_none()
            })
            .unwrap_or_else(PoisonError::into_inner);
        get(&state).ok_or_else(|| match &state.error {
            Some(error) => anyhow!("{error}"),
            None => anyhow!("the agents' hub does not answer"),
        })
    }
}

async fn follow(
    shared: &Shared,
    client: HubClient,
    mut events: HubEvents,
    program: Option<&str>,
    on_change: &impl Fn(&ProjectState),
) -> Result<()> {
    let mut project = client.call(WatchProject { directory: None }).await?;
    let mut agents_changed = true;
    loop {
        if let Some(program) = program
            && agents_changed
        {
            let terminals = client
                .call(ChatTerminals {
                    program: program.into(),
                })
                .await?;
            shared.state().terminals = terminals;
        }
        on_change(&project);
        shared.update(|state| {
            state.client = Some(client.clone());
            state.project = Some(project.clone());
            state.error = None;
        });
        let Some(HubEvent::ProjectChanged(change)) = events.next().await else {
            break;
        };
        agents_changed = matches!(
            change.change,
            agent_hub_client::Change::Agents { .. } | agent_hub_client::Change::Connected { .. }
        );
        project.apply(change);
    }
    Ok(())
}
