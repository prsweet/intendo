//! The editor's side of the agents' hub. One connection serves every window, and
//! each project has an entity that knows what its agents are doing.

mod branch_terminals;
mod project_agents;
#[cfg(any(test, feature = "test-support"))]
pub mod test_hub;
mod unfinished;
mod words;

use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_hub_client::{
    Call, ClientKind, HubClient, HubEvent, HubEvents, HubLocation, Rejected, WatchProject,
};
use anyhow::{Context as _, Result, anyhow};
use collections::HashMap;
use futures::{
    StreamExt as _,
    channel::{mpsc, oneshot},
};
use gpui::{
    App, AppContext as _, AsyncApp, Context, Entity, Global, SharedString, Subscription, Task,
    WeakEntity,
};
use hc_terminal::HcTerminals;
use util::ResultExt as _;

pub use branch_terminals::{
    BranchTerminal, branch_of_terminal, branch_terminal_labels, branch_terminals, end_terminals,
    runs,
};
pub use project_agents::{ProjectAgents, ProjectAgentsEvent};
pub use unfinished::{Unfinished, UnfinishedWork};
pub use words::{given_name, merging_in_words, need_in_words, permission_in_words, working_for};

/// The program that is the hub, and also the tools inside each agent. It ships
/// next to the editor.
const PROGRAM: &str = "intendo-agents";
/// A hub that is being replaced is back within this time.
const RECONNECT_DELAY: Duration = Duration::from_secs(1);
const RETRY_DELAY: Duration = Duration::from_secs(15);

struct GlobalAgentHubStore(Entity<AgentHubStore>);
impl Global for GlobalAgentHubStore {}

pub struct AgentHubStore {
    /// Or why none can run here.
    hub: Result<Hub, SharedString>,
    connection: Connection,
    projects: HashMap<PathBuf, WeakEntity<ProjectAgents>>,
    _terminals_subscription: Option<Subscription>,
}

#[derive(Clone)]
struct Hub {
    location: HubLocation,
    program: PathBuf,
}

enum Connection {
    Closed,
    Opening {
        waiting: Vec<oneshot::Sender<Result<HubClient, SharedString>>>,
        _task: Task<()>,
    },
    Open {
        client: HubClient,
        watches: mpsc::UnboundedSender<WeakEntity<ProjectAgents>>,
        _task: Task<()>,
    },
    /// It is tried again.
    Paused {
        /// Why it did not work, if it was tried.
        reason: Option<SharedString>,
        _task: Task<()>,
    },
    /// No hub will ever speak with this program again.
    Outdated,
}

/// Why nothing is known about any project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// An update has replaced this program while it was open. Agents use the new one already.
    Outdated,
    Unreachable(SharedString),
}

/// Call after `hc_terminal::init`.
pub fn init(cx: &mut App) {
    let Some(terminals) = HcTerminals::try_global(cx) else {
        return;
    };
    let hub = Hub::of(terminals.read(cx)).map_err(|error| {
        log::error!("agents can't reach each other: {error:#}");
        SharedString::from(format!("{error:#}"))
    });
    let store = cx.new(|cx| AgentHubStore {
        hub,
        connection: Connection::Closed,
        projects: HashMap::default(),
        _terminals_subscription: Some(cx.observe(&terminals, |this: &mut AgentHubStore, _, cx| {
            this.herdr_changed(cx)
        })),
    });
    cx.set_global(GlobalAgentHubStore(store));
}

/// Asks the hub for something, and starts Herdr first if it does not run.
pub fn call<C: Call + Send + 'static>(call: C, cx: &mut App) -> Task<Result<C::Reply>>
where
    C::Reply: Send,
{
    #[cfg(any(test, feature = "test-support"))]
    if let Some(hub) = cx.try_global::<test_hub::TestHub>() {
        return hub.reply_to(&call);
    }
    let client = client(cx);
    cx.background_spawn(async move { client.await?.call(call).await })
}

/// Starts what agents need if it does not run, because the user looks at them now.
/// Until then nothing is known about a project, not even which CLIs are installed.
pub fn wake(cx: &mut App) -> Task<Result<()>> {
    let client = client(cx);
    cx.background_spawn(async move { client.await.map(drop) })
}

/// Whoever shows a project is notified when this changes.
pub fn problem(cx: &App) -> Option<Problem> {
    match &AgentHubStore::try_global(cx)?.read(cx).connection {
        Connection::Outdated => Some(Problem::Outdated),
        Connection::Paused { reason, .. } => reason.clone().map(Problem::Unreachable),
        Connection::Closed | Connection::Opening { .. } | Connection::Open { .. } => None,
    }
}

fn client(cx: &mut App) -> Task<Result<HubClient>> {
    let Some(store) = AgentHubStore::try_global(cx) else {
        return Task::ready(Err(anyhow!("agents can't be reached here")));
    };
    let herdr = hc_terminal::ensure_running(cx);
    cx.spawn(async move |cx| {
        herdr.await?;
        store.update(cx, |store, cx| store.client(cx)).await
    })
}

/// Where [`PROGRAM`] is.
pub fn tools_program() -> Result<PathBuf> {
    let editor = std::env::current_exe().context("finding this program")?;
    let folder = editor.parent().context("this program has no folder")?;
    let name = format!("{PROGRAM}{}", std::env::consts::EXE_SUFFIX);
    // The Linux bundle keeps the editor itself in `libexec`.
    [folder.join(&name), folder.join("../bin").join(&name)]
        .into_iter()
        .find(|program| program.is_file())
        .with_context(|| format!("{name} is missing beside the editor"))
}

impl Hub {
    fn of(terminals: &HcTerminals) -> Result<Self> {
        let herdr_socket = terminals.socket().context("Herdr has no socket path")?;
        Ok(Self {
            location: HubLocation::for_herdr(herdr_socket.to_owned())?,
            program: tools_program()?,
        })
    }
}

impl AgentHubStore {
    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalAgentHubStore>()
            .map(|global| global.0.clone())
    }

    /// What is known about the project that `directory` is in. It is kept up to
    /// date for as long as somebody holds it.
    pub fn project(&mut self, directory: &Path, cx: &mut Context<Self>) -> Entity<ProjectAgents> {
        if let Some(project) = self.projects.get(directory).and_then(WeakEntity::upgrade) {
            return project;
        }
        self.projects
            .retain(|_, project| project.upgrade().is_some());
        let project = cx.new(|_| ProjectAgents::new(directory.to_owned()));
        self.projects
            .insert(directory.to_owned(), project.downgrade());
        self.refresh(&project);
        self.herdr_changed(cx);
        project
    }

    pub fn refresh(&self, project: &Entity<ProjectAgents>) {
        if let Connection::Open { watches, .. } = &self.connection {
            watches.unbounded_send(project.downgrade()).log_err();
        }
    }

    fn client(&mut self, cx: &mut Context<Self>) -> Task<Result<HubClient>> {
        self.connect(cx);
        match &mut self.connection {
            Connection::Open { client, .. } => Task::ready(Ok(client.clone())),
            Connection::Opening { waiting, .. } => {
                let (sender, client) = oneshot::channel();
                waiting.push(sender);
                cx.background_spawn(
                    async move { client.await?.map_err(|error| anyhow!("{error}")) },
                )
            }
            Connection::Outdated => {
                Task::ready(Err(anyhow!("Intendo was updated. Reopen it to go on")))
            }
            // Connecting was just asked for, so there is nothing to connect to.
            Connection::Closed | Connection::Paused { .. } => {
                let reason = self.hub.as_ref().err().cloned();
                Task::ready(Err(anyhow!("{}", reason.unwrap_or_default())))
            }
        }
    }

    /// The hub is of no use until Herdr runs, so it is not started before.
    fn herdr_changed(&mut self, cx: &mut Context<Self>) {
        let is_running =
            HcTerminals::try_global(cx).is_some_and(|terminals| terminals.read(cx).is_connected());
        if !is_running {
            return;
        }
        if matches!(self.connection, Connection::Closed) && self.is_watched() {
            self.connect(cx);
        }
    }

    fn is_watched(&self) -> bool {
        self.projects
            .values()
            .any(|project| project.upgrade().is_some())
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let Ok(hub) = self.hub.clone() else {
            return;
        };
        if !matches!(
            self.connection,
            Connection::Closed | Connection::Paused { .. }
        ) {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            let connected = cx
                .background_spawn(async move {
                    hub.location
                        .connect_or_start(&hub.program, &ClientKind::Editor)
                })
                .await;
            this.update(cx, |this, cx| match connected {
                Ok((client, events)) => this.connected(client, events, cx),
                Err(error) => this.not_connected(error, cx),
            })
            .log_err();
        });
        self.connection = Connection::Opening {
            waiting: Vec::new(),
            _task: task,
        };
    }

    fn connected(&mut self, client: HubClient, events: HubEvents, cx: &mut Context<Self>) {
        let (watches, new_watches) = mpsc::unbounded();
        for project in self.projects.values() {
            watches.unbounded_send(project.clone()).log_err();
        }
        let task = cx.spawn({
            let client = client.clone();
            async move |this, cx| {
                Self::follow(&this, client, events, new_watches, cx).await;
                this.update(cx, |this, cx| this.pause(RECONNECT_DELAY, None, cx))
                    .log_err();
            }
        });
        let previous = std::mem::replace(
            &mut self.connection,
            Connection::Open {
                client: client.clone(),
                watches,
                _task: task,
            },
        );
        previous.tell_waiting(Ok(client));
    }

    fn not_connected(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        log::error!("the agents' hub can't be reached: {error:#}");
        let reason = SharedString::from(format!("{error:#}"));
        let previous = std::mem::replace(&mut self.connection, Connection::Closed);
        previous.tell_waiting(Err(reason.clone()));
        match error.downcast_ref() {
            Some(Rejected::HubIsNewer) => self.connection = Connection::Outdated,
            Some(Rejected::HubIsReplaced) | None => self.pause(RETRY_DELAY, Some(reason), cx),
        }
        for project in self.projects.values().filter_map(WeakEntity::upgrade) {
            project.update(cx, |project, cx| {
                project.set_state(None, cx);
                cx.notify();
            });
        }
    }

    fn pause(&mut self, delay: Duration, reason: Option<SharedString>, cx: &mut Context<Self>) {
        if !self.is_watched() {
            self.connection = Connection::Closed;
            return;
        }
        self.connection = Connection::Paused {
            reason,
            _task: cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                this.update(cx, |this, cx| this.connect(cx)).log_err();
            }),
        };
    }

    /// Everything the hub says goes through here in the order it was said, so a
    /// change never comes before the state that it changes.
    async fn follow(
        this: &WeakEntity<Self>,
        client: HubClient,
        events: HubEvents,
        watches: mpsc::UnboundedReceiver<WeakEntity<ProjectAgents>>,
        cx: &mut AsyncApp,
    ) {
        enum News {
            Event(HubEvent),
            Watch(WeakEntity<ProjectAgents>),
        }
        let mut news = futures::stream::select(events.map(News::Event), watches.map(News::Watch));
        while let Some(news) = news.next().await {
            match news {
                News::Event(HubEvent::Disconnected) => return,
                News::Event(HubEvent::ProjectChanged(change)) => {
                    let projects = this.read_with(cx, |this, _| {
                        this.projects
                            .values()
                            .filter_map(WeakEntity::upgrade)
                            .collect::<Vec<_>>()
                    });
                    for project in projects.unwrap_or_default() {
                        project.update(cx, |project, cx| project.apply(&change, cx));
                    }
                }
                News::Watch(project) => {
                    let Ok(directory) =
                        project.read_with(cx, |project, _| project.directory().to_owned())
                    else {
                        continue;
                    };
                    let watch = WatchProject {
                        directory: Some(directory),
                    };
                    if let Some(state) = client.call(watch).await.log_err() {
                        // Whoever wanted to know may be gone by now.
                        project
                            .update(cx, |project, cx| project.set_state(Some(state), cx))
                            .ok();
                    }
                }
            }
        }
    }
}

impl Connection {
    fn tell_waiting(self, outcome: Result<HubClient, SharedString>) {
        if let Self::Opening { waiting, .. } = self {
            for waiting in waiting {
                if waiting.send(outcome.clone()).is_err() {
                    log::debug!("nobody waits for the agents' hub any more");
                }
            }
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl AgentHubStore {
    /// Without a hub: what is known about a project is whatever a test sets.
    pub fn init_test(cx: &mut App) {
        let store = cx.new(|_| Self {
            hub: Err("there is no hub in tests".into()),
            connection: Connection::Closed,
            projects: HashMap::default(),
            _terminals_subscription: None,
        });
        cx.set_global(GlobalAgentHubStore(store));
    }

    /// As if this had come of connecting.
    pub fn fail_test(error: anyhow::Error, cx: &mut App) {
        if let Some(store) = Self::try_global(cx) {
            store.update(cx, |store, cx| store.not_connected(error, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use futures::FutureExt as _;
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn an_outdated_program_says_so_and_does_not_try_again(cx: &mut TestAppContext) {
        let shown = cx.update(|cx| {
            AgentHubStore::init_test(cx);
            let store = AgentHubStore::try_global(cx).unwrap();
            store.update(cx, |store, cx| store.project(Path::new("/shop"), cx))
        });
        let mut notified = cx.notifications(&shown);

        cx.update(|cx| AgentHubStore::fail_test(anyhow!("no hub"), cx));
        let problem = |cx: &mut TestAppContext| cx.update(|cx| super::problem(cx));
        assert_eq!(problem(cx), Some(Problem::Unreachable("no hub".into())));
        assert!(notified.next().now_or_never().is_some());

        cx.update(|cx| AgentHubStore::fail_test(Rejected::HubIsNewer.into(), cx));
        cx.executor().advance_clock(RETRY_DELAY * 2);
        cx.run_until_parked();
        assert_eq!(problem(cx), Some(Problem::Outdated));
        let wanted = cx.update(|cx| {
            let store = AgentHubStore::try_global(cx).unwrap();
            store.update(cx, |store, cx| store.client(cx))
        });
        let refused = wanted.now_or_never().expect("at once").err().unwrap();
        assert_eq!(
            refused.to_string(),
            "Intendo was updated. Reopen it to go on"
        );
    }
}
