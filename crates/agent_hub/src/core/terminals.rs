//! The terminals that agents run in, as Herdr describes them.

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;

use agent_hub_client::{Need, Outcome, Party, RequestId};
use agent_launch::AgentCli;
use hc_client::TerminalRecord;
use serde::{Deserialize, Serialize};

use super::delivery::{BEGIN_LIMIT_MS, Message, TOOLS_GRACE_MS};
use super::directory::Starter;
use super::membership::Places;
use super::news::Told;
use super::turns::{Turn, Typed};
use super::{Core, Delivery};

const ENDED: &str = "ended before it answered";

/// Herdr can give the address to another terminal after a restart.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TerminalId {
    pub address: String,
    #[serde(rename = "made_ms")]
    pub created_ms: u64,
}

/// A program that was started and has not been given anything yet.
#[derive(Clone, Debug)]
pub(super) struct Startup {
    /// Goes before its first message, if there is no other way to tell it who it is.
    pub(super) introduction: Option<String>,
    pub(super) ready_when_quiet: bool,
    pub(super) since_ms: u64,
    /// What its command line already tells it, if it does.
    pub(super) on_the_line: Option<Vec<Told>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Activity {
    Working,
    NeedsUser,
    /// Idle, done, or stopped by an error.
    Stopped,
    /// It does not say.
    Unknown,
}

/// The last message that went in.
#[derive(Clone, Copy, Debug)]
pub(super) struct Delivered {
    pub(super) turn: u64,
    pub(super) at_ms: u64,
}

pub(super) struct Terminal {
    pub(super) record: TerminalRecord,
    /// The one that it belongs to, see [`Places`].
    pub(super) project: Option<String>,
    /// The one of its folder.
    pub(super) runs_in: Option<String>,
    pub(super) startup: Option<Startup>,
    pub(super) messages: VecDeque<Message>,
    /// What runs in it, or ran there last.
    pub(super) last_cli: Option<&'static AgentCli>,
    /// The one request it works on.
    pub(super) current: Option<RequestId>,
    /// On its way into the terminal.
    pub(super) sending: Option<Message>,
    /// The request whose end is being read from the screen.
    pub(super) reading: Option<RequestId>,
    pub(super) delivered: Option<Delivered>,
    pub(super) retry_ms: u64,
    /// Since when no agent runs in it, or Herdr has lost it.
    pub(super) gone_since_ms: Option<u64>,
    /// What it waits for from the user.
    pub(super) need: Option<Need>,
    /// Whether the hub is ending it.
    pub(super) is_ending: bool,
    /// Whether a question stood on its screen when something was to be typed.
    pub(super) is_asking: bool,
    /// Herdr refused the letters or lost the connection before confirming delivery.
    pub(super) unconfirmed_letters: bool,
    pub(super) stop: StopReport,
    pub(super) typed: VecDeque<Typed>,
    /// As far as its CLI tells.
    pub(super) reported: Option<Turn>,
}

/// What was found out about why it does nothing now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StopReport {
    Nothing,
    Looking,
    Known,
    /// The user's subscription is used up.
    AtLimit,
    /// Only the screen says so. No account tells us when it can go on.
    ModelLimit,
}

impl Terminal {
    pub(super) fn id(&self) -> TerminalId {
        TerminalId {
            address: self.record.address.clone(),
            created_ms: self.record.created_ms,
        }
    }

    fn new(record: TerminalRecord, places: Places) -> Self {
        let mut terminal = Self {
            record,
            project: places.belongs_to,
            runs_in: places.runs_in,
            last_cli: None,
            startup: None,
            messages: VecDeque::new(),
            current: None,
            sending: None,
            reading: None,
            delivered: None,
            retry_ms: 0,
            gone_since_ms: None,
            need: None,
            is_ending: false,
            is_asking: false,
            unconfirmed_letters: false,
            stop: StopReport::Nothing,
            typed: VecDeque::new(),
            reported: None,
        };
        terminal.last_cli = terminal.cli();
        terminal
    }

    pub(super) fn party(&self) -> Party {
        let name = self.given_name().or(self.record.name.as_ref());
        let name = name.filter(|name| !name.is_empty());
        Party {
            address: Some(self.record.address.clone()),
            name: name.unwrap_or(&self.record.address).clone(),
        }
    }

    pub(super) fn directory(&self) -> &Path {
        directory_of(&self.record)
    }

    pub(super) fn cli(&self) -> Option<&'static AgentCli> {
        let foreground = self.record.foreground.as_ref()?;
        agent_launch::agent_for_process(&foreground.name, &foreground.argv)
    }

    pub(super) fn activity(&self) -> Activity {
        match self.record.status.as_deref() {
            Some("working") => Activity::Working,
            Some("blocked") => Activity::NeedsUser,
            Some(_) => Activity::Stopped,
            None => Activity::Unknown,
        }
    }

    pub(super) fn has_error(&self) -> bool {
        self.record.status.as_deref() == Some("error")
    }

    pub(super) fn is_live(&self) -> bool {
        self.record.state.is_empty() || self.record.state == "live"
    }

    /// Whether an agent runs in it, and not for example the shell it was
    /// started from.
    pub(super) fn is_agent(&self) -> bool {
        self.is_live()
            && !self.is_ending
            && (self.record.status.is_some()
                || self.startup.is_some()
                || Starter::of(&self.record).is_some()
                || self.cli().is_some())
    }

    /// The agent whose work comes before what this one was started for.
    pub(super) fn waits_for(&self) -> Option<&String> {
        self.messages.iter().find_map(|message| match message {
            Message::First { after, .. } => after.as_ref(),
            _ => None,
        })
    }

    pub(super) fn is_all_saved(&self) -> bool {
        let has_introduction = self
            .startup
            .as_ref()
            .is_some_and(|startup| startup.introduction.is_some());
        let has_first_message = self
            .messages
            .iter()
            .any(|message| matches!(message, Message::First { .. }));
        self.sending.is_none()
            && !has_first_message
            && !(has_introduction && !self.messages.is_empty())
    }

    pub(super) fn turn(&self) -> u64 {
        self.record.turn.unwrap_or(0)
    }

    /// Whether it got something that it has not begun with.
    pub(super) fn is_about_to_begin(&self, now_ms: u64) -> bool {
        self.delivered.is_some_and(|delivered| {
            self.turn() <= delivered.turn && now_ms < delivered.at_ms + BEGIN_LIMIT_MS
        })
    }

    /// Whether it has nothing left to do.
    pub(super) fn is_done(&self, now_ms: u64) -> bool {
        self.current.is_none()
            && self.messages.is_empty()
            && self.sending.is_none()
            && !matches!(self.activity(), Activity::Working | Activity::NeedsUser)
            && !(self.activity() == Activity::Stopped && self.is_about_to_begin(now_ms))
    }
}

pub(super) fn directory_of(record: &TerminalRecord) -> &Path {
    let foreground = record.foreground.as_ref().map(|it| it.cwd.as_str());
    Path::new(
        foreground
            .filter(|directory| !directory.is_empty())
            .unwrap_or(&record.cwd),
    )
}

/// How a program ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// By itself, or because somebody ended it.
    Finished,
    /// Together with Herdr or the computer, in the middle of its work.
    Lost,
}

impl End {
    /// From the word that Herdr has for it.
    pub fn from_reason(reason: Option<&str>) -> Self {
        match reason {
            Some("holder_lost" | "stopped_by_restart" | "server_stop" | "host_shutdown") => {
                Self::Lost
            }
            _ => Self::Finished,
        }
    }
}

/// What Herdr says about its terminals.
impl Core {
    pub(crate) fn terminal_id(&self, address: &str) -> Option<TerminalId> {
        self.terminals.get(address).map(Terminal::id)
    }

    pub fn herdr_connected(&mut self, records: Vec<TerminalRecord>, now_ms: u64) {
        let is_first = !self.is_connected && self.terminals.is_empty();
        self.is_connected = true;
        // The tools of running agents need a moment to come back as well.
        self.judge_from_ms = now_ms + TOOLS_GRACE_MS;
        let (ended, running) = records
            .into_iter()
            .partition::<Vec<_>, _>(|record| record.state == "finished");
        let ends = ended
            .iter()
            .map(|record| {
                (
                    record.address.as_str(),
                    End::from_reason(record.reason.as_deref()),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let missing = self
            .terminals
            .keys()
            .filter(|address| !running.iter().any(|record| record.address == **address))
            .cloned()
            .collect::<Vec<_>>();
        for address in missing {
            let end = ends.get(address.as_str()).copied();
            self.remove_terminal(&address, end.unwrap_or(End::Finished), ENDED, now_ms);
        }
        for record in running {
            self.observe_terminal(record, now_ms);
        }
        // What the hub wanted to end when the connection broke is still there.
        for terminal in self.terminals.values_mut() {
            terminal.is_ending = false;
        }
        if is_first {
            self.resume_requests(now_ms);
        }
        self.empty_seats(&ends);
        self.clear_sessions();
        self.advance(now_ms);
    }

    pub fn herdr_disconnected(&mut self) {
        self.is_connected = false;
        self.wake_ms = None;
    }

    pub fn terminal_changed(&mut self, record: TerminalRecord, now_ms: u64) {
        self.observe_terminal(record, now_ms);
        self.advance(now_ms);
    }

    pub(super) fn address_reused(&self, record: &TerminalRecord) -> bool {
        self.terminals
            .get(&record.address)
            .is_some_and(|terminal| terminal.record.created_ms != record.created_ms)
    }

    fn observe_terminal(&mut self, record: TerminalRecord, now_ms: u64) {
        if self.address_reused(&record) {
            // A new Herdr has no exit status for the old program. Its plan can resume.
            self.remove_terminal(
                &record.address,
                End::Lost,
                "lost its terminal. Check list_agents and ask the intended agent again.",
                now_ms,
            );
        }
        self.put_terminal(record);
    }

    pub fn terminal_updated(
        &mut self,
        address: &str,
        now_ms: u64,
        update: impl FnOnce(&mut TerminalRecord),
    ) {
        if let Some(terminal) = self.terminals.get(address) {
            let mut record = terminal.record.clone();
            update(&mut record);
            self.terminal_changed(record, now_ms);
        }
    }

    /// Herdr lost the program, and brings it back.
    pub fn terminal_lost(&mut self, address: &str, now_ms: u64) {
        self.terminal_updated(address, now_ms, |record| record.state = "lost".into());
    }

    pub fn terminal_ended(&mut self, address: &str, end: End, now_ms: u64) {
        self.remove_terminal(address, end, ENDED, now_ms);
        self.advance(now_ms);
    }

    pub(super) fn put_terminal(&mut self, record: TerminalRecord) {
        let places = self.places_of(&record);
        let address = record.address.clone();
        let Some(terminal) = self.terminals.get_mut(&record.address) else {
            self.terminals
                .insert(record.address.clone(), Terminal::new(record, places));
            return;
        };
        let was_live = terminal.is_live();
        let was_working = terminal.activity() == Activity::Working;
        // It went on, so the question was answered.
        if (&terminal.record.status, terminal.record.turn) != (&record.status, record.turn) {
            terminal.is_asking = false;
            terminal.unconfirmed_letters = false;
            terminal.stop = StopReport::Nothing;
        }
        terminal.record = record;
        terminal.project = places.belongs_to;
        terminal.runs_in = places.runs_in;
        terminal.last_cli = terminal.cli().or(terminal.last_cli);
        let has_stopped = was_working && terminal.activity() != Activity::Working;
        // It was brought back, and does not know where it was.
        if !was_live && terminal.is_live() {
            terminal.startup = Some(Startup {
                introduction: None,
                ready_when_quiet: false,
                since_ms: terminal.record.created_ms,
                on_the_line: None,
            });
            terminal.delivered = None;
            if let Some(id) = terminal.current {
                terminal.messages.push_front(Message::Reminder(id));
            }
        }
        if has_stopped {
            self.look_at_use(&address);
        }
    }

    fn remove_terminal(&mut self, address: &str, end: End, reason: &str, now_ms: u64) {
        self.look_at_use(address);
        let Some(terminal) = self.terminals.remove(address) else {
            return;
        };
        if terminal
            .messages
            .iter()
            .chain(&terminal.sending)
            .any(|message| matches!(message, Message::First { .. }))
        {
            log::warn!(
                "the terminal at {address} ended before delivery of its first message was confirmed"
            );
        }
        self.fail_requests_to(&terminal.party(), reason, now_ms);
        // Nobody is left to be told.
        let untold = self
            .requests
            .values()
            .filter(|saved| {
                saved.delivery != Delivery::None
                    && saved.request.from.address.as_deref() == Some(address)
            })
            .map(|saved| saved.request.id)
            .collect::<Vec<_>>();
        for id in untold {
            self.update_request(id, |saved| saved.delivery = Delivery::None);
        }
        self.leave_seat(address, end);
        self.withdraw_permissions_of(address);
        if terminal
            .record
            .labels
            .contains_key(super::seats::SESSION_LABEL)
        {
            self.clear_sessions();
        }
    }

    pub(super) fn fail_requests_to(&mut self, party: &Party, reason: &str, now_ms: u64) {
        let failed = self
            .requests
            .values()
            .map(|saved| &saved.request)
            .filter(|request| request.outcome.is_open() && request.to.is(party))
            .map(|request| request.id)
            .collect::<Vec<_>>();
        for id in failed {
            let reason = format!("{} {reason}", party.name);
            self.finish_request(id, Outcome::Failed { reason }, now_ms);
        }
    }

    pub fn tools_connected(&mut self, address: &str, now_ms: u64) {
        *self.tools.entry(address.to_owned()).or_default() += 1;
        self.advance(now_ms);
    }

    pub fn tools_disconnected(&mut self, address: &str, now_ms: u64) {
        if let Some(count) = self.tools.get_mut(address) {
            *count -= 1;
            if *count == 0 {
                self.tools.remove(address);
            }
        }
        self.advance(now_ms);
    }

    pub(super) fn has_tools(&self, address: &str) -> bool {
        self.tools.contains_key(address)
    }
}
