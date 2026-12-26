//! The connection to the hub, which comes back by itself when the hub is
//! replaced.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use agent_hub_client::{
    Agent, Call, ClientKind, HubClient, HubEvent, HubEvents, HubLocation, LOCK_VARIABLE,
    ProjectState, WatchProject,
};
use anyhow::{Context as _, Result, anyhow};
use futures::StreamExt as _;
use futures::executor::block_on;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RETRY_INTERVAL: Duration = Duration::from_secs(5);

pub fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// Who calls, from what surrounds this program.
pub fn caller(client_name: &str) -> Result<ClientKind> {
    if let Some(terminal) = variable("HC_TERMINAL_ID") {
        return Ok(ClientKind::AgentTools { terminal });
    }
    Ok(ClientKind::Assistant {
        name: client_name.to_owned(),
        directory: std::env::current_dir().context("finding the current folder")?,
    })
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
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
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
            shared: Arc::default(),
        }
    }

    pub fn has_terminal(&self) -> bool {
        matches!(self.caller, ClientKind::AgentTools { .. })
    }

    pub fn caller_in<'a>(&self, project: &'a ProjectState) -> Option<&'a Agent> {
        match &self.caller {
            ClientKind::AgentTools { terminal } => project.agent(terminal),
            _ => None,
        }
    }

    /// Connects and stays connected. `on_change` is called whenever something
    /// in the project changed.
    pub fn start(&self, on_change: impl Fn(&ProjectState) + Send + 'static) -> Result<()> {
        if std::mem::replace(&mut self.shared.state().is_started, true) {
            return Ok(());
        }
        let hub = Hub::find()?;
        let caller = self.caller.clone();
        let shared = self.shared.clone();
        std::thread::Builder::new()
            .name("hub-link".into())
            .spawn(move || {
                loop {
                    let ended = hub.connect(&caller).and_then(|(client, events)| {
                        block_on(follow(&shared, client, events, &on_change))
                    });
                    let error = ended.err().map(|error| format!("{error:#}"));
                    let has_failed = error.is_some();
                    shared.update(|state| {
                        state.client = None;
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
        self.connected(|state| state.client.clone().filter(HubClient::is_connected))
    }

    pub fn project(&self) -> Result<ProjectState> {
        self.connected(|state| state.project.clone())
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
    on_change: &impl Fn(&ProjectState),
) -> Result<()> {
    let mut project = client.call(WatchProject { directory: None }).await?;
    on_change(&project);
    shared.update(|state| {
        state.client = Some(client);
        state.project = Some(project.clone());
        state.error = None;
    });
    while let Some(HubEvent::ProjectChanged(change)) = events.next().await {
        project.apply(change);
        on_change(&project);
        shared.update(|state| state.project = Some(project.clone()));
    }
    Ok(())
}
