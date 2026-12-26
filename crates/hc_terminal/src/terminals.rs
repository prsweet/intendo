//! The connection to Herdr, and what it reports about the programs in it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context as _, Result};
use collections::HashMap;
use futures::StreamExt as _;
use gpui::{App, AppContext as _, AsyncApp, Context, Entity, Global, Task, WeakEntity};
use hc_client::{Foreground, HcClient, HcEvent, TerminalRecord};
use terminal::Terminal;

use crate::KEY_LABEL;
use crate::programs::{Placement, still_title, visible_labels};
use crate::screen::HcBackend;
use crate::server::{self, OutdatedServer, ServerSources};

const RETRY_CONNECTING: Duration = Duration::from_secs(10);

struct GlobalHcTerminals(Entity<HcTerminals>);
impl Global for GlobalHcTerminals {}

struct Shown {
    backend: Weak<HcBackend>,
    terminal: WeakEntity<Terminal>,
}

/// The connection to `hc`, and what it last reported about the terminals shown here.
pub struct HcTerminals {
    socket: Option<PathBuf>,
    client: Option<HcClient>,
    /// Terminals open in this process, by `hc` address.
    shown: HashMap<String, Shown>,
    /// The editor's key of every labelled terminal, by `hc` address.
    keys: HashMap<String, String>,
    /// The status word a program reported about itself (OSC 7501), by key.
    statuses: HashMap<String, String>,
    /// Everything live in `hc`, started here or not, by address.
    records: HashMap<String, TerminalRecord>,
    placements: HashMap<String, Placement>,
    /// Whether to start `hc` when a terminal is opened and it is not running.
    starts_server: bool,
    sources: ServerSources,
    outdated: Option<OutdatedServer>,
    is_upgrading: bool,
    upgrade_error: Option<String>,
    events_task: Task<()>,
    connect_task: Task<()>,
}

pub fn init_with_sources(
    socket: Option<PathBuf>,
    sources: ServerSources,
    starts_server: bool,
    cx: &mut App,
) {
    let terminals = cx.new(|_| HcTerminals {
        socket,
        client: None,
        shown: HashMap::default(),
        keys: HashMap::default(),
        statuses: HashMap::default(),
        records: HashMap::default(),
        placements: HashMap::default(),
        starts_server,
        sources,
        outdated: None,
        is_upgrading: false,
        upgrade_error: None,
        events_task: Task::ready(()),
        connect_task: Task::ready(()),
    });
    cx.set_global(GlobalHcTerminals(terminals));
}

/// Connects to `hc`, starting it first if it is installed and not running.
pub fn ensure_running(cx: &App) -> Task<Result<()>> {
    let terminals = HcTerminals::global(cx);
    cx.spawn(async move |cx| {
        HcTerminals::client_or_start(&terminals?, cx)
            .await
            .map(drop)
    })
}

/// Switches a running outdated server to the built-in copy without ending running agents.
pub fn switch_to_bundled(cx: &mut App) -> Task<Result<()>> {
    let terminals = match HcTerminals::global(cx) {
        Ok(terminals) => terminals,
        Err(error) => return Task::ready(Err(error)),
    };
    let started = terminals.update(cx, |terminals, cx| {
        if terminals.is_upgrading {
            return None;
        }
        let Some(socket) = terminals.socket.clone() else {
            terminals.upgrade_error =
                Some("Could not find the running agent engine socket.".to_owned());
            cx.notify();
            return None;
        };
        terminals.is_upgrading = true;
        terminals.upgrade_error = None;
        cx.notify();
        Some((terminals.sources.clone(), socket))
    });
    let Some((sources, socket)) = started else {
        return Task::ready(Ok(()));
    };
    cx.spawn(async move |cx| {
        let switched = cx
            .background_spawn(server::switch_to_bundled_server(sources, socket))
            .await;
        let result = match switched {
            Ok(()) => HcTerminals::client(&terminals, cx).await.map(drop),
            Err(error) => Err(error),
        };
        terminals.update(cx, |terminals, cx| {
            terminals.is_upgrading = false;
            terminals.upgrade_error = result.as_ref().err().map(|error| format!("{error:#}"));
            cx.notify();
        });
        result
    })
}

impl HcTerminals {
    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalHcTerminals>()
            .map(|global| global.0.clone())
    }

    pub(crate) fn global(cx: &App) -> Result<Entity<Self>> {
        Self::try_global(cx).context("hc terminals are not initialized")
    }

    /// Remembers which terminal shows a program, as long as that is there.
    pub(crate) fn shown_in(
        &mut self,
        backend: &Arc<HcBackend>,
        terminal: &Entity<Terminal>,
        cx: &mut Context<Self>,
    ) {
        let address = backend.address().to_owned();
        self.shown.insert(
            address.clone(),
            Shown {
                backend: Arc::downgrade(backend),
                terminal: terminal.downgrade(),
            },
        );
        cx.observe_release(terminal, move |this, _, _| {
            this.shown.remove(&address);
        })
        .detach();
    }

    /// Files a program under `key`, before Herdr knows. Fails if it has a key.
    pub(crate) fn take(&mut self, address: &str, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(record) = self.records.get(address) else {
            return true;
        };
        if Self::key_of(record).is_some() {
            return false;
        }
        let mut record = record.clone();
        record.labels.insert(KEY_LABEL.to_owned(), key.to_owned());
        self.apply_record(record, cx);
        true
    }

    pub(crate) fn give_back(&mut self, address: &str, cx: &mut Context<Self>) {
        if let Some(mut record) = self.records.get(address).cloned() {
            record.labels.remove(KEY_LABEL);
            self.apply_record(record, cx);
        }
    }

    pub(crate) fn placement(&self, key: &str) -> Option<&Placement> {
        self.placements.get(key)
    }

    pub(crate) fn set_placement(&mut self, key: &str, placement: Option<Placement>) {
        match placement {
            Some(placement) => self.placements.insert(key.to_owned(), placement),
            None => self.placements.remove(key),
        };
    }

    /// Where `hc` listens, whether or not it runs.
    pub fn socket(&self) -> Option<&Path> {
        self.socket.as_deref()
    }

    pub fn is_connected(&self) -> bool {
        self.client.is_some()
    }

    pub fn outdated_server(&self) -> Option<&OutdatedServer> {
        self.outdated.as_ref()
    }

    pub fn is_upgrading(&self) -> bool {
        self.is_upgrading
    }

    pub fn upgrade_error(&self) -> Option<&str> {
        self.upgrade_error.as_deref()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_test_outdated_server(
        &mut self,
        outdated: Option<OutdatedServer>,
        cx: &mut Context<Self>,
    ) {
        self.outdated = outdated;
        cx.notify();
    }

    /// Pretends the program under `key` reported `status`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn report_test_status(&mut self, key: &str, status: Option<&str>, cx: &mut Context<Self>) {
        self.keys.insert(key.to_owned(), key.to_owned());
        self.set_status(key, status.map(str::to_owned), cx);
    }

    /// The word the program under `key` last reported about itself, such as
    /// `working` or `blocked`. `None` if it never reported one.
    pub fn status(&self, key: &str) -> Option<&str> {
        self.statuses.get(key).map(String::as_str)
    }

    /// Everything live in `hc`, on this machine and the ones added to it.
    pub fn records(&self) -> impl Iterator<Item = &TerminalRecord> {
        self.records.values()
    }

    /// The editor's key of a program, if it was started or opened in the editor.
    pub fn key_of(record: &TerminalRecord) -> Option<&str> {
        record
            .labels
            .get(KEY_LABEL)
            .map(String::as_str)
            .filter(|key| !key.is_empty())
    }

    /// The machine the program under `key` runs on, if it is not this one.
    pub fn machine(&self, key: &str) -> Option<&str> {
        if let Some(placement) = self.placements.get(key) {
            return Some(&placement.machine);
        }
        let (address, _) = self.keys.iter().find(|(_, found)| *found == key)?;
        address.split_once('/').map(|(machine, _)| machine)
    }

    /// Whether the program at `address` still has something to do or to ask.
    /// Unknown while there is no connection.
    pub fn is_busy(&self, address: &str) -> Option<bool> {
        // They are dropped with the connection.
        if self.records.is_empty() {
            return None;
        }
        let status = self
            .records
            .get(address)
            .and_then(|record| record.status.as_deref());
        Some(matches!(status, Some("working" | "blocked")))
    }

    pub fn record(&self, key: &str) -> Option<&TerminalRecord> {
        let (address, _) = self.keys.iter().find(|(_, found)| *found == key)?;
        self.records.get(address)
    }

    /// The labels people and scripts put on a program, sorted.
    pub fn labels(&self, key: &str) -> Vec<(String, String)> {
        let mut labels = self
            .record(key)
            .into_iter()
            .flat_map(visible_labels)
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect::<Vec<_>>();
        labels.sort();
        labels
    }

    /// Where to start a program that should run beside the one under `key`, if
    /// that one is on another machine.
    pub fn placement_beside(&self, key: &str) -> Option<Placement> {
        let machine = self.machine(key)?.to_owned();
        let directory = self.record(key).map(|record| {
            record
                .foreground
                .as_ref()
                .map(|foreground| &foreground.cwd)
                .filter(|directory| !directory.is_empty())
                .unwrap_or(&record.cwd)
                .clone()
        });
        Some(Placement {
            machine,
            directory: directory.filter(|directory| !directory.is_empty()),
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn add_test_record(&mut self, record: TerminalRecord, cx: &mut Context<Self>) {
        self.apply_record(record, cx);
    }

    /// Connects in the background and again whenever `hc` comes back, so programs
    /// started outside the editor are known too. Never starts `hc` for that.
    pub fn stay_connected(&mut self, cx: &mut Context<Self>) {
        self.connect_task = cx.spawn(async move |this, cx| {
            while let Some(this) = this.upgrade() {
                if Self::client(&this, cx).await.is_ok() {
                    return;
                }
                drop(this);
                cx.background_executor().timer(RETRY_CONNECTING).await;
            }
        });
    }

    pub(crate) async fn client_or_start(
        this: &Entity<Self>,
        cx: &mut AsyncApp,
    ) -> Result<HcClient> {
        let error = match Self::client(this, cx).await {
            Ok(client) => return Ok(client),
            Err(error) => error,
        };
        let (starts_server, sources, socket) = this.read_with(cx, |this, _| {
            (
                this.starts_server,
                this.sources.clone(),
                this.socket.clone(),
            )
        });
        if !starts_server {
            return Err(error);
        }
        cx.background_spawn(server::start_server(sources, socket))
            .await
            .context("starting the agent engine")?;
        Self::client(this, cx).await
    }

    pub(crate) async fn client(this: &Entity<Self>, cx: &mut AsyncApp) -> Result<HcClient> {
        if let Some(client) = this.read_with(cx, |this, _| this.client.clone()) {
            return Ok(client);
        }
        let path = this
            .read_with(cx, |this, _| this.socket.clone())
            .context("no path for the hc socket")?;
        let client = cx
            .background_spawn(async move { HcClient::connect(&path) })
            .await
            .context("connecting to hc")?;
        let (records, events) = client.subscribe().await.context("subscribing to hc")?;
        Ok(this.update(cx, |this, cx| {
            // Two terminals restored together both get here; the first one wins.
            if let Some(client) = &this.client {
                return client.clone();
            }
            this.outdated = server::check_compatibility(&client, this.sources.bundled.as_ref());
            this.client = Some(client.clone());
            this.apply_snapshot(records, cx);
            this.events_task = cx.spawn(async move |this, cx| {
                let mut events = events;
                while let Some(event) = events.next().await {
                    let disconnected = matches!(event, HcEvent::Disconnected);
                    if this
                        .update(cx, |this, cx| this.apply_event(event, cx))
                        .is_err()
                        || disconnected
                    {
                        break;
                    }
                }
            });
            client
        }))
    }

    fn apply_snapshot(&mut self, records: Vec<TerminalRecord>, cx: &mut Context<Self>) {
        self.keys.clear();
        self.statuses.clear();
        self.records.clear();
        for record in records {
            self.apply_record(record, cx);
        }
        cx.notify();
    }

    fn apply_record(&mut self, record: TerminalRecord, cx: &mut Context<Self>) {
        let is_live = record.state == "live";
        let changed = if is_live {
            self.records.insert(record.address.clone(), record.clone()) != Some(record.clone())
        } else {
            self.records.remove(&record.address).is_some()
        };
        if changed {
            cx.notify();
        }
        let Some(key) = Self::key_of(&record).map(str::to_owned) else {
            // It may have been let go of.
            if let Some(key) = self.keys.remove(&record.address) {
                self.statuses.remove(&key);
            }
            return;
        };
        self.set_foreground(&record.address, record.foreground, cx);
        self.keys.insert(record.address.clone(), key);
        self.set_status(&record.address, record.status, cx);
    }

    fn apply_event(&mut self, event: HcEvent, cx: &mut Context<Self>) {
        match event {
            HcEvent::Upsert(record) => self.apply_record(record, cx),
            HcEvent::Snapshot(records) => self.apply_snapshot(records, cx),
            HcEvent::Status {
                address,
                status,
                status_ms,
            } => {
                if let Some(record) = self.records.get_mut(&address)
                    && status_ms.is_some()
                {
                    record.status_ms = status_ms;
                }
                self.set_status(&address, status, cx)
            }
            HcEvent::Turn { address, turn } => {
                if let Some(record) = self.records.get_mut(&address)
                    && record.turn != Some(turn)
                {
                    record.turn = Some(turn);
                    cx.notify();
                }
            }
            HcEvent::Foreground {
                address,
                foreground,
            } => self.set_foreground(&address, foreground, cx),
            HcEvent::Labels { address, labels } => {
                if let Some(record) = self.records.get(&address) {
                    let record = TerminalRecord {
                        labels,
                        ..record.clone()
                    };
                    self.apply_record(record, cx);
                }
            }
            HcEvent::Removed { address } | HcEvent::Finished { address, .. } => {
                self.set_status(&address, None, cx);
                if self.records.remove(&address).is_some() {
                    cx.notify();
                }
            }
            HcEvent::Lost { address } => self.set_status(&address, None, cx),
            HcEvent::Title { address, title } => {
                if let Some(record) = self.records.get_mut(&address)
                    && record.title != title
                {
                    // Terminals shown here get their title from their own output.
                    let is_news = !self.shown.contains_key(&address)
                        && still_title(&record.title) != still_title(&title);
                    record.title = title;
                    if is_news {
                        cx.notify();
                    }
                }
            }
            HcEvent::Disconnected => {
                self.client = None;
                self.statuses.clear();
                self.records.clear();
                if !self.is_upgrading {
                    self.outdated = None;
                }
                self.stay_connected(cx);
                cx.notify();
            }
        }
    }

    fn set_status(&mut self, address: &str, status: Option<String>, cx: &mut Context<Self>) {
        if let Some(record) = self.records.get_mut(address)
            && record.status != status
        {
            record.status = status.clone();
            cx.notify();
        }
        let Some(key) = self.keys.get(address) else {
            return;
        };
        let previous = self.statuses.get(key);
        if previous == status.as_ref() {
            return;
        }
        // Only a change counts: a first report may be hours old.
        let needs_attention =
            previous.is_some() && matches!(status.as_deref(), Some("blocked" | "done" | "error"));
        match status {
            Some(status) => self.statuses.insert(key.clone(), status),
            None => self.statuses.remove(key),
        };
        if needs_attention && let Some(shown) = self.shown.get(address) {
            shown
                .terminal
                .update(cx, |_, cx| cx.emit(terminal::Event::Bell))
                .ok();
        }
        cx.notify();
    }

    fn set_foreground(
        &mut self,
        address: &str,
        foreground: Option<Foreground>,
        cx: &mut Context<Self>,
    ) {
        if let Some(record) = self.records.get_mut(address)
            && record.foreground != foreground
        {
            record.foreground = foreground.clone();
            cx.notify();
        }
        let Some(shown) = self.shown.get(address) else {
            return;
        };
        let Some(backend) = shown.backend.upgrade() else {
            return;
        };
        let foreground = foreground.map(|mut foreground| {
            if address.contains('/') {
                // A folder of another machine, which must not be looked up here.
                foreground.cwd.clear();
            }
            foreground
        });
        if backend.set_foreground(foreground) {
            shown
                .terminal
                .update(cx, |terminal, cx| terminal.external_process_changed(cx))
                .ok();
        }
    }
}
