//! Connects the rules with the world: gives the core what happens, does what it
//! decides, and keeps every client up to date.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use agent_files::AgentFile;
use agent_hub_client::{
    AgentChoice, AgentProgram, AnswerLater, AnswerPermission, Ask, AskManager, AskPermission, Call,
    Change, ChangeBranch, ChangePlan, ClientKind, DecideBranch, DecidePlan, DecideStep, ExitHub,
    Finish, Hello, HubLocation, InstalledCli, ListRunning, NameAgent, Outcome, Overlap,
    PROJECT_CHANGED, PROTOCOL, ProjectChange, ProjectState, ProposePlan, Remember, Reply,
    RequestId, RequestProgress, StartAgent, StartManager, StopAgent, Tell, TellUser, TryOut,
    WaitForRequest, WatchProject, Welcome, now_ms,
};
use agent_launch::{Offer, Usage};
use anyhow::{Context as _, Result, bail};
use hc_client::{HcClient, HcEvent};
use serde_json::Value;

use crate::clis::Clis;
use crate::core::{
    Caller, Core, Done, End, Files, Launched, NotLaunched, SeatStart, Sent, Shown, Ticket, Worker,
};
use crate::facts::TakenOut;
use crate::files;
use crate::folders::Repositories;
use crate::herdr::HerdrEvent;
use crate::overlaps::Work;
use crate::program::Program;
use crate::server::{ClientEvent, ClientId, Message, Outbox};
use crate::store::Store;

mod calls;
mod changes;
mod effects;
mod history;
mod library;

use changes::changes_between;

/// How long the hub stays when nobody needs it.
const IDLE_LIMIT_MS: u64 = 10 * 60 * 1_000;
const LOOK_AROUND_LIMIT: Duration = Duration::from_secs(3);
const SCREEN_LINES: usize = 60;
/// What an agent calls when it is done with what it knows. If something is being typed into it
/// just then, it is first found out whether it has that too.
const AFTER_WHAT_COMES_IN: &[&str] = &[
    Finish::METHOD,
    TellUser::METHOD,
    ProposePlan::METHOD,
    ChangePlan::METHOD,
    ChangeBranch::METHOD,
];
/// How old it may be what is known about models and limits.
const ASK_CLIS_AGAIN_MS: u64 = 5 * 60 * 1_000;

pub enum Input {
    Herdr(HerdrEvent),
    Client(ClientId, ClientEvent),
    Files(String, Files),
    Overlaps(String, Vec<Overlap>),
    Sent(String, Sent),
    Launched(Ticket, Result<Launched, NotLaunched>),
    Done(Ticket, Result<Done, String>),
    Offer(String, Offer),
    /// None if its CLI did not say.
    Used(SeatStart, Option<Usage>),
    ScreenRead(String, String),
    History(Box<history::Lookup>),
    /// None if nothing has changed since the last time, or git could not say.
    LookedOverFacts(String, Option<TakenOut>),
}

struct Client {
    outbox: Outbox,
    service: Option<String>,
    linked: BTreeSet<String>,
    /// `None` until it introduced itself.
    caller: Option<Caller>,
    watched: Vec<Watched>,
}

/// A project as a client knows it.
struct Watched {
    directory: PathBuf,
    /// Whether it is the project that the caller belongs to, whichever that is.
    is_own: bool,
    state: ProjectState,
}

/// A client that wants to hear about a request.
struct Wait {
    client: ClientId,
    call: u64,
    request: RequestId,
    shown: Shown,
    until_ms: u64,
}

enum Answer {
    Now(Value),
    /// The reply is sent when there is something to say.
    Later,
}

pub struct Hub {
    location: HubLocation,
    core: Core,
    store: Store,
    /// This program as it was when it was started.
    program: Program,
    herdr: Option<HcClient>,
    inputs: mpsc::Sender<Input>,
    clients: HashMap<ClientId, Client>,
    waits: Vec<Wait>,
    /// Of agents that are just being told something. Whether they have read it decides
    /// what the answer is, and Herdr says so in a moment.
    held: Vec<(ClientId, Message)>,
    /// The calls that the core answers later.
    awaited: HashMap<Ticket, (ClientId, u64)>,
    repositories: Repositories,
    /// Dropping one stops its job, if that is a check.
    stops: HashMap<Ticket, smol::channel::Sender<()>>,
    clis: Clis,
    clis_asked_ms: u64,
    files: mpsc::Sender<files::Work>,
    /// The projects whose files are read and followed.
    followed: BTreeSet<String>,
    /// By project, as of the last look.
    taken_out: BTreeMap<String, TakenOut>,
    /// The projects where one is going on.
    looks_over_facts: BTreeSet<String>,
    workers: Vec<Worker>,
    overlaps: mpsc::Sender<Work>,
    idle_since_ms: u64,
    /// How many times it is being read what an agent used. Nobody reads it later, as the
    /// folder that names the conversation goes with the agent.
    reads_of_use: usize,
    is_over: bool,
}

impl Hub {
    /// Whether another hub could go on from what is saved.
    fn is_all_saved(&self) -> bool {
        self.reads_of_use == 0 && self.core.is_all_saved()
    }

    pub fn new(
        location: &HubLocation,
        inputs: mpsc::Sender<Input>,
        overlaps: mpsc::Sender<Work>,
        files: mpsc::Sender<files::Work>,
    ) -> Result<Self> {
        let mut store = Store::open(&location.database())?;
        let plans = store.plans()?;
        store.remove_lost_screens(&plans)?;
        let mut core = Core::new(
            store.requests()?,
            plans,
            store.messages()?,
            store.hub()?,
            now_ms(),
        );
        let clis = Clis::find(location.directory());
        core.set_clis(clis.list());
        let mut hub = Self {
            location: location.clone(),
            core,
            store,
            program: Program::running()?,
            herdr: None,
            inputs,
            clients: HashMap::new(),
            waits: Vec::new(),
            held: Vec::new(),
            awaited: HashMap::new(),
            repositories: Repositories::new(agent_files::Home::find()?),
            stops: HashMap::new(),
            clis,
            clis_asked_ms: 0,
            files,
            followed: BTreeSet::new(),
            taken_out: BTreeMap::new(),
            looks_over_facts: BTreeSet::new(),
            workers: Vec::new(),
            overlaps,
            idle_since_ms: now_ms(),
            reads_of_use: 0,
            is_over: false,
        };
        for root in hub.core.roots() {
            hub.follow_files(&root);
        }
        hub.ask_clis(now_ms());
        Ok(hub)
    }

    /// Waits until it is known which agents there are, so that whoever connects
    /// first is not told that there are none.
    pub fn look_around(&mut self, inputs: &mpsc::Receiver<Input>) {
        let deadline = Instant::now() + LOOK_AROUND_LIMIT;
        let mut knows_running = false;
        while !knows_running {
            let Ok(input) = inputs.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            else {
                return;
            };
            knows_running |= matches!(input, Input::Herdr(_));
            self.handle(input);
        }
    }

    /// Runs until the hub is replaced or nobody needs it any more.
    pub fn run(mut self, inputs: mpsc::Receiver<Input>) {
        self.core.advance(now_ms());
        self.do_effects();
        while !self.is_over {
            let wait_ms = self.next_wake_ms().saturating_sub(now_ms());
            match inputs.recv_timeout(Duration::from_millis(wait_ms)) {
                Ok(input) => self.handle(input),
                Err(mpsc::RecvTimeoutError::Timeout) => self.core.advance(now_ms()),
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            self.do_effects();
            if self.core.waits_for_limits() {
                self.ask_clis(now_ms());
            }
            self.answer_waits();
            self.publish();
            self.follow_workers();
            self.leave_if_idle();
        }
    }

    fn next_wake_ms(&self) -> u64 {
        let waits_for_limits = self.core.waits_for_limits();
        let asks_again_ms = waits_for_limits.then(|| self.clis_asked_ms + ASK_CLIS_AGAIN_MS);
        self.waits
            .iter()
            .map(|wait| wait.until_ms)
            .chain(self.core.wake_ms())
            .chain([self.idle_since_ms + IDLE_LIMIT_MS])
            .chain(asks_again_ms)
            .min()
            .unwrap_or(u64::MAX)
    }

    fn handle(&mut self, input: Input) {
        let now_ms = now_ms();
        match input {
            Input::Herdr(event) => self.handle_herdr(event, now_ms),
            Input::Client(client, event) => self.handle_client(client, event, now_ms),
            Input::Files(project, files) => self.core.set_files(project, files),
            Input::Overlaps(project, overlaps) => self.core.set_overlaps(project, overlaps),
            Input::Sent(address, sent) => {
                self.core.sent(&address, sent, now_ms);
                for (client, message) in std::mem::take(&mut self.held) {
                    self.take_call(client, message, now_ms);
                }
            }
            Input::Launched(ticket, launched) => self.core.launched(ticket, launched, now_ms),
            Input::Done(ticket, result) => {
                self.stops.remove(&ticket);
                let is_merged = matches!(result, Ok(Done::Merged(_)));
                self.core.done(ticket, result, now_ms);
                if is_merged {
                    for root in self.core.roots() {
                        self.look_over_facts(&agent_hub_client::Project::of(&root));
                    }
                }
            }
            Input::Offer(id, offer) => {
                if let Err(error) = self.clis.learned(self.location.directory(), &id, offer) {
                    log::warn!("{error:#}");
                }
                self.core.set_clis(self.clis.list());
            }
            Input::Used(start, usage) => {
                self.reads_of_use = self.reads_of_use.saturating_sub(1);
                if let Some(usage) = usage {
                    self.core.used(start, usage);
                }
            }
            Input::ScreenRead(address, screen) => self.core.screen_read(&address, screen, now_ms),
            Input::History(lookup) => self.answer_history(*lookup),
            Input::LookedOverFacts(project, taken_out) => {
                self.looks_over_facts.remove(&project);
                if let Some(taken_out) = taken_out {
                    self.taken_out.insert(project, taken_out);
                }
            }
        }
    }

    fn handle_herdr(&mut self, event: HerdrEvent, now_ms: u64) {
        let event = match event {
            HerdrEvent::Connected(client, records) => {
                self.herdr = Some(client);
                // Whoever follows them needs the new connection too.
                self.workers.clear();
                return self.core.herdr_connected(records, now_ms);
            }
            HerdrEvent::Disconnected => {
                // Give a replacement the full idle interval, even if the hub was
                // already idle. Failed connection attempts also report Disconnected.
                if self.herdr.take().is_some() {
                    self.idle_since_ms = now_ms;
                }
                return self.core.herdr_disconnected();
            }
            HerdrEvent::Changed(event) => event,
        };
        let core = &mut self.core;
        match event {
            HcEvent::Snapshot(records) => core.herdr_connected(records, now_ms),
            HcEvent::Upsert(record) => core.terminal_changed(record, now_ms),
            HcEvent::Labels { address, labels } => {
                core.terminal_updated(&address, now_ms, |record| record.labels = labels);
            }
            HcEvent::Status {
                address,
                status,
                status_ms,
            } => core.terminal_updated(&address, now_ms, |record| {
                record.status = status;
                record.status_ms = status_ms.or(Some(now_ms));
            }),
            HcEvent::Turn { address, turn } => {
                core.terminal_updated(&address, now_ms, |record| record.turn = Some(turn));
            }
            HcEvent::Foreground {
                address,
                foreground,
            } => core.terminal_updated(&address, now_ms, |record| record.foreground = foreground),
            HcEvent::Lost { address } => core.terminal_lost(&address, now_ms),
            HcEvent::Finished {
                address, reason, ..
            } => core.terminal_ended(&address, End::from_reason(reason.as_deref()), now_ms),
            HcEvent::Removed { address } => {
                core.terminal_ended(&address, End::Finished, now_ms);
            }
            HcEvent::Title { address, title } => {
                core.title_changed(&address, title, now_ms);
            }
            HcEvent::Disconnected => {}
        }
    }

    fn handle_client(&mut self, id: ClientId, event: ClientEvent, now_ms: u64) {
        match event {
            ClientEvent::Connected(outbox) => {
                let client = Client {
                    outbox,
                    service: None,
                    linked: BTreeSet::new(),
                    caller: None,
                    watched: Vec::new(),
                };
                self.clients.insert(id, client);
            }
            ClientEvent::Called(message) => self.take_call(id, message, now_ms),
            ClientEvent::Disconnected => {
                self.waits.retain(|wait| wait.client != id);
                self.held.retain(|(client, _)| *client != id);
                if let Some(client) = self.clients.remove(&id) {
                    if let Some(program) = client.service {
                        self.core.service_left(&program, now_ms);
                    }
                    if let Some(Caller::Agent(address)) = client.caller {
                        self.core.tools_disconnected(&address, now_ms);
                    }
                    for terminal in client.linked {
                        self.core.tools_disconnected(&terminal, now_ms);
                    }
                }
            }
        }
    }

    fn take_call(&mut self, id: ClientId, message: Message, now_ms: u64) {
        if AFTER_WHAT_COMES_IN.contains(&message.method.as_str())
            && self.is_being_told(id, message.chat.clone())
        {
            return self.held.push((id, message));
        }
        let call = message.id;
        let answer = self.call(id, message, now_ms);
        // Whatever a client is told must be saved by then.
        if let Err(error) = self.flush_effects() {
            self.is_over = true;
            return self.reply(id, call, Err(error));
        }
        let reply = match answer {
            Ok(Answer::Now(reply)) => Ok(reply),
            Ok(Answer::Later) => return,
            Err(error) => Err(error),
        };
        self.reply(id, call, reply);
    }

    fn is_being_told(&mut self, id: ClientId, chat: Option<agent_hub_client::Chat>) -> bool {
        let client = self.clients.get(&id);
        let Some(caller) = client.and_then(|client| client.caller.clone()) else {
            return false;
        };
        let caller = self.core.caller_of_chat(caller, chat);
        self.core.is_being_told(&caller)
    }

    fn reply(&self, client: ClientId, call: u64, reply: Result<Value>) {
        if let Some(client) = self.clients.get(&client) {
            client.outbox.reply(call, reply);
        }
    }

    fn answer_waits(&mut self) {
        let now_ms = now_ms();
        let (over, waits) = std::mem::take(&mut self.waits)
            .into_iter()
            .partition::<Vec<_>, _>(|wait| {
                now_ms >= wait.until_ms
                    || !self
                        .core
                        .request(wait.request)
                        .is_some_and(|request| request.outcome.is_open())
            });
        self.waits = waits;
        for wait in over {
            let id = wait.request;
            let progress = self
                .core
                .request(id)
                .cloned()
                .with_context(|| format!("request {id} was forgotten"))
                .and_then(|request| {
                    let note = match request.outcome {
                        Outcome::Waiting | Outcome::Working => self.core.note(&request, now_ms),
                        _ => String::new(),
                    };
                    if !request.outcome.is_open() && wait.shown == Shown::ToAsker {
                        self.core.looked_at(request.id);
                    }
                    Ok(serde_json::to_value(RequestProgress { request, note })?)
                });
            self.do_effects();
            self.reply(wait.client, wait.call, progress);
        }
    }

    fn publish(&mut self) {
        let mut states = HashMap::new();
        let mut moved_to = Vec::new();
        for client in self.clients.values_mut() {
            let Some(caller) = &client.caller else {
                continue;
            };
            for watched in &mut client.watched {
                let known = &mut watched.state;
                if watched.is_own
                    && let Ok((directory, project)) = self.core.place_of(caller, None)
                    && project.id() != known.project
                {
                    *known = self.core.state_for(caller, &directory);
                    let change = Change::Moved {
                        state: Box::new(known.clone()),
                    };
                    let project = known.project.clone();
                    let change = ProjectChange { project, change };
                    client.outbox.notify(PROJECT_CHANGED, &change);
                    moved_to.push(directory.clone());
                    watched.directory = directory;
                    continue;
                }
                let directory = &watched.directory;
                let state = states
                    .entry((directory.clone(), *caller == Caller::Editor))
                    .or_insert_with(|| self.core.state_for(caller, directory));
                for change in changes_between(known, state) {
                    let change = ProjectChange {
                        project: state.project.clone(),
                        change,
                    };
                    client.outbox.notify(PROJECT_CHANGED, &change);
                }
                known.clone_from(state);
            }
        }
        for directory in moved_to {
            self.follow_files(&directory);
        }
    }

    fn follow_workers(&mut self) {
        let workers = self.core.workers();
        if workers != self.workers {
            self.workers = workers.clone();
            let herdr = self.herdr.clone();
            if self.overlaps.send(Work { workers, herdr }).is_err() {
                log::error!("nobody looks for overlaps any more");
            }
        }
    }

    fn leave_if_idle(&mut self) {
        let now_ms = now_ms();
        if !self.clients.is_empty() || self.reads_of_use != 0 || self.core.is_needed() {
            self.idle_since_ms = now_ms;
        } else if now_ms >= self.idle_since_ms + IDLE_LIMIT_MS {
            log::info!("nobody needs the hub any more");
            self.is_over = true;
        }
    }
}
