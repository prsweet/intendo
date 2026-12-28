//! What the user's own agents ask each other, and when that is over.

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use agent_hub_client::{
    Ask, Chat, Outcome, Party, Plan, PlanId, Reply, Request, RequestId, RequestNumber, Seat,
};
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use super::chats::is_same_chat;
use super::delivery::{BEGIN_LIMIT_MS, Message, STOPPED_GRACE_MS};
use super::terminals::{Activity, Terminal};
use super::{Caller, Core, Delivery, Effect, SavedPlan, TerminalId};

/// A request with what the hub alone needs to know about it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRequest {
    pub request: Request,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_plan: Option<PlanId>,
    // The addresses of these two TerminalIds are already in the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_created_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_created_ms: Option<u64>,
    /// The turn the agent was on when it got the task, to tell the end of this
    /// turn from the end of an earlier one.
    pub turn: u64,
    pub sent_ms: u64,
    pub reminded: bool,
    #[serde(flatten)]
    pub delivery: Delivery,
    /// Which chat of a service asked, while it is not known in which terminal that is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<Chat>,
}

impl SavedRequest {
    /// Older requests stay in the database for history.
    pub(crate) const RECENT: usize = 200;

    pub(super) fn asked_by(&self, terminal: &Terminal) -> bool {
        matches_request(
            &terminal.id(),
            &self.request.from,
            self.from_created_ms,
            self.request.asked_ms,
        )
    }

    pub(super) fn asked_of(&self, terminal: &Terminal) -> bool {
        // A task still waiting in the queue has no send time yet.
        let before = if self.sent_ms == 0 {
            self.request.asked_ms
        } else {
            self.sent_ms
        };
        matches_request(&terminal.id(), &self.request.to, self.to_created_ms, before)
    }
}

fn matches_request(
    terminal: &TerminalId,
    party: &Party,
    created_ms: Option<u64>,
    before: u64,
) -> bool {
    party.address.as_ref() == Some(&terminal.address)
        && match created_ms {
            Some(known) => terminal.created_ms == known,
            // An address from an older record can only be reused by a later terminal.
            None => terminal.created_ms < before,
        }
}

struct Asker {
    plan: Option<PlanId>,
    party: Party,
    chat: Option<Chat>,
}

/// Who gets to see a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    ToAsker,
    /// The asker is told all the same.
    ToLeader,
}

/// What to do about an agent's current request.
enum Verdict {
    KeepWaiting,
    LookAgainAt(u64),
    Remind,
    ReadScreen,
}

impl Core {
    pub fn request(&self, id: RequestId) -> Option<&Request> {
        self.requests.get(&id).map(|saved| &saved.request)
    }

    pub(crate) fn include_answer(&mut self, saved: SavedRequest) {
        self.requests.entry(saved.request.id).or_insert(saved);
    }

    pub(crate) fn advice(&self, project: &str, id: RequestId) -> Result<&Request> {
        let Some(request) = self
            .request(id)
            .filter(|request| request.project == project)
        else {
            bail!(
                "Use the number of an answered request in this project for `advice` or leave \
                 it out. Request {id} was not found here."
            );
        };
        if !matches!(&request.outcome, Outcome::Answered { text, .. } if !text.trim().is_empty()) {
            bail!("Request {id} has no answer. Ask the agent to reply or leave out `advice`.");
        }
        Ok(request)
    }

    /// The warning is about the folder now. It must never go into the saved answer.
    pub fn shown_request(&self, id: RequestId, shown: Shown) -> Option<Request> {
        let saved = self.requests.get(&id)?;
        let mut request = saved.request.clone();
        if shown == Shown::ToAsker
            && let Outcome::Answered { text, .. } = &mut request.outcome
            && let Some(line) = self.shared_files(saved)
        {
            text.push('\n');
            text.push_str(&line);
        }
        Some(request)
    }

    /// Has another agent do something, starting it if it is only saved.
    pub fn ask(&mut self, caller: &Caller, ask: Ask, now_ms: u64) -> Result<Request> {
        let task = ask.task.trim();
        if task.is_empty() {
            bail!("the task is empty");
        }
        self.require_herdr()?;
        let from = Asker {
            plan: None,
            party: self.party_of(caller)?,
            chat: match caller {
                Caller::Assistant { chat, .. } => chat.clone(),
                Caller::Agent(_) | Caller::Editor => None,
            },
        };
        let (directory, project) = self.place_of(caller, None)?;

        if let Some(address) = self.find_running(project.id(), &ask.agent) {
            let request = self.ask_running(project.id(), from, &address, task, now_ms)?;
            self.advance(now_ms);
            return Ok(self.request(request.id).cloned().unwrap_or(request));
        }

        let Some(agent) = self.find_saved(project.id(), &ask.agent).cloned() else {
            bail!("{}", self.nobody_called(&project, &ask.agent));
        };
        let to = Party {
            address: None,
            name: agent.name.clone(),
        };
        let request = self.add_request(project.id(), from, to, task, now_ms);
        let message = Message::Task(request.id);
        let already_starting = self.starting.values_mut().find(|starting| {
            starting.seat.is_none()
                && starting.saved_as.as_ref() == Some(&agent.name)
                && starting.project.as_deref() == Some(project.id())
        });
        match already_starting {
            Some(starting) => starting.messages.push_back(message),
            None => {
                let messages = VecDeque::from([message]);
                self.launch_saved(caller, &agent, directory, messages, now_ms);
            }
        }
        Ok(request)
    }

    pub(super) fn ask_for_step(
        &mut self,
        plan: &Plan,
        address: &str,
        task: &str,
        now_ms: u64,
    ) -> Result<RequestId> {
        let from = Asker {
            party: Party {
                address: None,
                name: format!("plan {}", plan.id),
            },
            plan: Some(plan.id),
            chat: None,
        };
        Ok(self
            .ask_running(&plan.project, from, address, task, now_ms)?
            .id)
    }

    fn ask_running(
        &mut self,
        project: &str,
        from: Asker,
        address: &str,
        task: &str,
        now_ms: u64,
    ) -> Result<Request> {
        let Some(target) = self.terminals.get(address) else {
            bail!("{} just ended", address);
        };
        let to = target.party();
        if to.is(&from.party) {
            bail!("an agent can't ask itself");
        }
        if self.would_wait_for_itself(&from.party, &to) {
            bail!(
                "{} is waiting for you, directly or through another agent, so both would \
                     wait for ever. Answer it first",
                to.name
            );
        }
        let request = self.add_request(project, from, to, task, now_ms);
        if let Some(target) = self.terminals.get_mut(address) {
            target.messages.push_back(Message::Task(request.id));
        }
        Ok(request)
    }

    fn check_reply(&self, caller: &Caller, number: &RequestNumber) -> Result<&Request> {
        let id = number.id;
        let saved = self
            .requests
            .get(&id)
            .with_context(|| format!("there is no request {id}"))?;
        let request = &saved.request;
        let asked = request.to.address.as_deref();
        let same_terminal = self
            .terminal_of(&request.to)
            .is_some_and(|it| saved.asked_of(it));
        let was_asked = same_terminal
            && match caller {
                // A chat of a service may have got it in another terminal, where it was before.
                Caller::Agent(address) => {
                    let link = self.hub.chats.get(address);
                    asked == Some(address)
                        || link.is_some_and(|link| self.shown_in(&link.cli, number).is_some())
                }
                Caller::Assistant { name, .. } => self.shown_in(name, number).is_some(),
                Caller::Editor => false,
            };
        if !was_asked {
            let to = &request.to.name;
            if matches!(caller, Caller::Assistant { .. }) {
                bail!(
                    "request {id} was for {to}. If that is you, give its number as it stands in \
                     the message, with the letters behind it"
                );
            }
            bail!("request {id} was for {to}, not for you");
        }
        match &request.outcome {
            Outcome::Waiting if saved.from_plan.is_some() => {
                bail!("Wait for question {id} before answering it.")
            }
            Outcome::Waiting | Outcome::Working | Outcome::NoReply { .. } => {}
            Outcome::Answered { .. } => bail!("request {id} has its answer already"),
            Outcome::Failed { reason } => bail!("request {id} is over: {reason}"),
        }
        Ok(request)
    }

    pub(crate) fn reply_folder(
        &self,
        caller: &Caller,
        number: &RequestNumber,
    ) -> Result<(PathBuf, String)> {
        let request = self.check_reply(caller, number)?;
        let terminal = self
            .terminal_of(&request.to)
            .context("the terminal is gone")?;
        Ok((terminal.home().to_owned(), request.project.clone()))
    }

    pub fn reply(&mut self, caller: &Caller, reply: Reply, now_ms: u64) -> Result<Request> {
        let id = self.check_reply(caller, &reply.id)?.id;
        let Reply {
            text, places, sure, ..
        } = reply;
        self.finish_request(id, Outcome::Answered { text, places, sure }, now_ms);
        if self
            .requests
            .get(&id)
            .is_some_and(|request| request.from_plan.is_none())
        {
            self.news_of_answer(id);
        }
        self.advance(now_ms);
        self.request(id)
            .cloned()
            .with_context(|| format!("there is no request {id}"))
    }

    /// The asker goes on with something else and is told once this is over.
    pub fn answer_later(&mut self, caller: &Caller, id: RequestId) -> Result<Request> {
        let request = self.request_of(caller, id)?;
        // Without a terminal there is nowhere to tell it.
        if !request.outcome.is_open() || request.from.address.is_none() {
            self.looked_at(id);
            return Ok(request);
        }
        self.update_request(id, |saved| saved.delivery = Delivery::Later);
        Ok(request)
    }

    /// A request, for whoever asked it.
    pub fn request_of(&self, caller: &Caller, id: RequestId) -> Result<Request> {
        self.check_asker(caller, id)?;
        self.shown_request(id, Shown::ToAsker)
            .context("the request is gone")
    }

    fn check_asker(&self, caller: &Caller, id: RequestId) -> Result<()> {
        let saved = self.requests.get(&id);
        let saved = saved.with_context(|| format!("there is no request {id}"))?;
        let from = &saved.request.from;
        let is_own = match caller {
            // Earlier versions did not write down which chat it was.
            Caller::Assistant { chat, .. } => {
                saved.chat.is_none() || is_same_chat(chat, &saved.chat)
            }
            Caller::Agent(address) => self
                .terminals
                .get(address)
                .is_some_and(|it| saved.asked_by(it)),
            Caller::Editor => true,
        };
        if !is_own || !from.is(&self.party_of(caller)?) {
            bail!("request {id} was asked by {}, not by you", from.name);
        }
        Ok(())
    }

    /// A request, for whoever asked it, and once it is over also for whoever leads the
    /// project. Nobody but the asker waits for an answer.
    pub fn request_to_show(&self, caller: &Caller, id: RequestId, now_ms: u64) -> Result<Shown> {
        let not_asked = match self.check_asker(caller, id) {
            Ok(()) => return Ok(Shown::ToAsker),
            Err(error) => error,
        };
        let request = self.request(id).context("the request is gone")?;
        let leads = matches!(caller, Caller::Agent(address)
        if self.seat_of(address) == Some(Seat::ProjectManager)
            && self.terminals.get(address).is_some_and(|terminal| {
                terminal.project.as_ref() == Some(&request.project)
            }));
        if !leads {
            return Err(not_asked);
        }
        if request.outcome.is_open() {
            let (from, note) = (&request.from.name, self.note(request, now_ms));
            bail!("request {id} of {from} has no answer yet: {note}");
        }
        Ok(Shown::ToLeader)
    }

    /// What it asked of others and has no answer to, for when it does not remember.
    pub(super) fn asked_by(&self, address: &str, now_ms: u64) -> Option<String> {
        let terminal = self.terminals.get(address)?;
        let open = self.open_requests(|saved| saved.asked_by(terminal));
        let open = open.map(|request| {
            let note = self.note(request, now_ms);
            format!("- Request {}: {} ({note})", request.id, request.in_short())
        });
        let open = open.collect::<Vec<_>>();
        (!open.is_empty()).then(|| {
            format!(
                "You asked others for this. Each answer comes to you as a message, so don't do it \
                 yourself meanwhile:\n{}",
                open.join("\n")
            )
        })
    }

    /// What others have asked of it, without the one that it works on.
    pub(super) fn asked_of(&self, address: &str) -> Option<String> {
        let terminal = self.terminals.get(address)?;
        let open = self.open_requests(|saved| {
            saved.asked_of(terminal) && Some(saved.request.id) != terminal.current
        });
        let open = open.map(|request| {
            let from = &request.from.name;
            format!(
                "- Request {} from {from}: {}",
                request.id,
                request.in_short()
            )
        });
        let open = open.collect::<Vec<_>>();
        (!open.is_empty()).then(|| {
            format!(
                "Next for you. You get each as a message when it is its turn:\n{}",
                open.join("\n")
            )
        })
    }

    fn open_requests(
        &self,
        is_meant: impl Fn(&SavedRequest) -> bool,
    ) -> impl Iterator<Item = &Request> {
        self.requests
            .values()
            .filter(move |saved| saved.request.outcome.is_open() && is_meant(saved))
            .map(|saved| &saved.request)
    }

    /// The asker looks at a request itself, so it need not be told any more.
    pub fn looked_at(&mut self, id: RequestId) {
        if self
            .requests
            .get(&id)
            .is_some_and(|saved| saved.delivery != Delivery::None)
        {
            self.update_request(id, |saved| saved.delivery = Delivery::None);
        }
        self.cancel_queued_answer(id);
    }

    pub(super) fn cancel_queued_answer(&mut self, id: RequestId) {
        for terminal in self.terminals.values_mut() {
            terminal
                .messages
                .retain(|message| *message != Message::Answer(id));
        }
    }

    fn terminal_of(&self, party: &Party) -> Option<&Terminal> {
        self.terminals.get(party.address.as_ref()?)
    }

    fn terminal_created_ms(&self, party: &Party) -> Option<u64> {
        self.terminal_of(party)
            .map(|terminal| terminal.record.created_ms)
    }

    fn add_request(
        &mut self,
        project: &str,
        from: Asker,
        to: Party,
        task: &str,
        now_ms: u64,
    ) -> Request {
        self.last_request += 1;
        let request = Request {
            id: RequestId(self.last_request),
            project: project.to_owned(),
            from: from.party,
            to,
            task: task.to_owned(),
            asked_ms: now_ms,
            finished_ms: None,
            outcome: Outcome::Waiting,
        };
        let saved = SavedRequest {
            from_plan: from.plan,
            from_created_ms: self.terminal_created_ms(&request.from),
            to_created_ms: self.terminal_created_ms(&request.to),
            request: request.clone(),
            turn: 0,
            sent_ms: 0,
            reminded: false,
            delivery: Delivery::None,
            chat: from.chat,
        };
        self.effects.push(Effect::Save(saved.clone()));
        self.requests.insert(request.id, saved);
        request
    }

    pub(super) fn update_request(&mut self, id: RequestId, update: impl FnOnce(&mut SavedRequest)) {
        let Some(before) = self.requests.get(&id) else {
            return;
        };
        let mut saved = before.clone();
        update(&mut saved);
        // A service chat can be recognised later, and a saved agent may still be starting.
        // Never take a new date just because an answer or a reminder was saved.
        if saved.request.from.address != before.request.from.address {
            saved.from_created_ms = self.terminal_created_ms(&saved.request.from);
        }
        if saved.request.to.address != before.request.to.address {
            saved.to_created_ms = self.terminal_created_ms(&saved.request.to);
        }
        if saved != *before {
            let delivered = before.delivery != Delivery::None
                && saved.delivery == Delivery::None
                && !saved.request.outcome.is_open();
            self.effects.push(Effect::Save(saved.clone()));
            self.requests.insert(id, saved);
            if delivered {
                self.keep_recent_requests(None);
            }
        }
    }

    pub(super) fn finish_request(&mut self, id: RequestId, outcome: Outcome, now_ms: u64) {
        self.update_request(id, |saved| {
            if saved.delivery == Delivery::Unconfirmed {
                // A real reply replaces the screen that may not have arrived.
                saved.delivery = Delivery::Later;
            }
            saved.request.outcome = outcome;
            saved.request.finished_ms = Some(now_ms);
        });
        for terminal in self.terminals.values_mut() {
            if terminal.current == Some(id) {
                terminal.current = None;
                terminal.reading = None;
            }
            terminal.messages.retain(|message| {
                !matches!(message, Message::Task(it) | Message::Reminder(it) if *it == id)
            });
        }
        self.has_changed = true;
        self.tell_asker(id);
        self.keep_recent_requests(Some(id));
    }

    /// Queues the answer for an asker that no longer waits for it.
    pub(super) fn tell_asker(&mut self, id: RequestId) {
        let Some(saved) = self
            .requests
            .get(&id)
            .filter(|saved| matches!(saved.delivery, Delivery::Later | Delivery::Unconfirmed))
        else {
            return;
        };
        if let Some(asker) = &saved.request.from.address
            && let Some(terminal) = self.terminals.get_mut(asker)
            && saved.asked_by(terminal)
        {
            let answer = Message::Answer(id);
            if saved.delivery == Delivery::Later && !terminal.messages.contains(&answer) {
                terminal.messages.push_front(answer);
            }
        } else {
            self.update_request(id, |saved| saved.delivery = Delivery::None);
        }
    }

    fn keep_recent_requests(&mut self, just_finished: Option<RequestId>) {
        if self.requests.len() > SavedRequest::RECENT {
            // Several can finish in one millisecond. Keep the one being reported.
            let mut finished = self
                .requests
                .values()
                .filter(|saved| {
                    !saved.request.outcome.is_open() && saved.delivery == Delivery::None
                })
                .map(|saved| {
                    (
                        saved.request.finished_ms,
                        Some(saved.request.id) == just_finished,
                        saved.request.id,
                    )
                })
                .collect::<Vec<_>>();
            finished.sort_unstable();
            let old = finished.len().saturating_sub(SavedRequest::RECENT);
            let advice = self
                .plans
                .values()
                .flat_map(SavedPlan::advice)
                .collect::<BTreeSet<_>>();
            for (_, _, id) in finished.into_iter().take(old) {
                if !advice.contains(&id) {
                    self.requests.remove(&id);
                }
            }
        }
    }

    /// Whether `to` already waits for `from`, so that asking it would make a
    /// circle in which nobody ever answers.
    pub(super) fn would_wait_for_itself(&self, from: &Party, to: &Party) -> bool {
        let mut waiting = vec![to];
        let mut seen = Vec::new();
        while let Some(party) = waiting.pop() {
            if party.is(from) {
                return true;
            }
            if seen.contains(&party) {
                continue;
            }
            seen.push(party);
            if let Some(terminal) = self.terminal_of(party) {
                waiting.extend(
                    self.open_requests(|saved| saved.asked_by(terminal))
                        .map(|request| &request.to),
                );
            }
        }
        false
    }

    /// Goes on with the requests of an earlier hub.
    pub(super) fn resume_requests(&mut self, now_ms: u64) {
        let unfinished = self
            .requests
            .values()
            .filter(|saved| saved.request.outcome.is_open() || saved.delivery != Delivery::None)
            .cloned()
            .collect::<Vec<_>>();
        for saved in unfinished {
            let request = &saved.request;
            if request.outcome.is_open() {
                if saved.delivery != Delivery::None
                    && !self
                        .terminal_of(&request.from)
                        .is_some_and(|terminal| saved.asked_by(terminal))
                {
                    self.update_request(request.id, |saved| saved.delivery = Delivery::None);
                }
                let agent = request.to.address.as_ref();
                match agent
                    .and_then(|address| self.terminals.get_mut(address))
                    .filter(|terminal| saved.asked_of(terminal))
                {
                    Some(terminal) if request.outcome == Outcome::Working => {
                        terminal.current = Some(request.id);
                    }
                    Some(terminal) => terminal.messages.push_back(Message::Task(request.id)),
                    None => self.lost_recipient(request.id, now_ms),
                }
            } else {
                self.tell_asker(request.id);
            }
        }
    }

    fn lost_recipient(&mut self, id: RequestId, now_ms: u64) {
        let Some(request) = self.request(id).filter(|request| request.outcome.is_open()) else {
            return;
        };
        let reason = format!(
            "The original terminal of {} is gone or could not be identified. \
             Check list_agents and ask the intended agent again.",
            request.to.name
        );
        self.finish_request(id, Outcome::Failed { reason }, now_ms);
    }

    fn for_another_terminal(&self, message: &Message, terminal: &Terminal) -> bool {
        match message {
            Message::Task(id) | Message::Reminder(id) => self
                .requests
                .get(id)
                .is_some_and(|saved| !saved.asked_of(terminal)),
            Message::Answer(id) => self
                .requests
                .get(id)
                .is_some_and(|saved| !saved.asked_by(terminal)),
            Message::First { .. } | Message::News(_) => false,
        }
    }

    pub(super) fn judge(&mut self, address: &str, now_ms: u64) {
        let Some((id, verdict)) = self.verdict(address, now_ms) else {
            return;
        };
        // Only an explicit answer counts for a step. What is on the screen of the
        // user's chat isn't collected.
        if matches!(verdict, Verdict::ReadScreen)
            && let Some(saved) = self
                .requests
                .get(&id)
                .filter(|saved| saved.from_plan.is_some())
        {
            let reason = format!("{} stopped without answering", saved.request.to.name);
            return self.finish_request(id, Outcome::Failed { reason }, now_ms);
        }
        let Some(terminal) = self.terminals.get_mut(address) else {
            return;
        };
        match verdict {
            Verdict::KeepWaiting => {}
            Verdict::LookAgainAt(at_ms) => self.wake_at(at_ms),
            Verdict::Remind => {
                terminal.messages.push_front(Message::Reminder(id));
                self.update_request(id, |saved| saved.reminded = true);
            }
            Verdict::ReadScreen => {
                terminal.reading = Some(id);
                self.effects.push(Effect::ReadScreen(address.to_owned()));
            }
        }
    }

    fn verdict(&self, address: &str, now_ms: u64) -> Option<(RequestId, Verdict)> {
        let terminal = self.terminals.get(address)?;
        let id = terminal.current?;
        let saved = self.requests.get(&id)?;
        let is_being_handled = terminal.sending.is_some()
            || terminal.reading.is_some()
            || terminal
                .messages
                .iter()
                .any(|message| matches!(message, Message::Reminder(_) | Message::Answer(_)));
        if is_being_handled {
            return Some((id, Verdict::KeepWaiting));
        }
        if now_ms < self.judge_from_ms {
            return Some((id, Verdict::LookAgainAt(self.judge_from_ms)));
        }

        // An agent that asked another one itself goes on once it is answered.
        let asked = self
            .requests
            .values()
            .filter(|saved| saved.asked_by(terminal))
            .map(|saved| &saved.request);
        let mut last_answer_ms = 0;
        for request in asked {
            match request.finished_ms {
                None => return Some((id, Verdict::KeepWaiting)),
                Some(finished_ms) => last_answer_ms = finished_ms.max(last_answer_ms),
            }
        }

        let has_tools = self.has_tools(address);
        let begin_limit_ms = saved.sent_ms + BEGIN_LIMIT_MS;
        let verdict = match terminal.activity() {
            Activity::Working | Activity::NeedsUser => Verdict::KeepWaiting,
            Activity::Stopped if terminal.turn() > saved.turn => {
                let stopped_ms = terminal.record.status_ms.unwrap_or(0);
                let over_ms = stopped_ms.max(saved.sent_ms).max(last_answer_ms) + STOPPED_GRACE_MS;
                let can_be_reminded = has_tools && !saved.reminded && !terminal.has_error();
                match () {
                    () if now_ms < over_ms => Verdict::LookAgainAt(over_ms),
                    () if can_be_reminded => Verdict::Remind,
                    () => Verdict::ReadScreen,
                }
            }
            // It never says when it stops, but it can reply.
            Activity::Unknown if has_tools => Verdict::KeepWaiting,
            Activity::Stopped | Activity::Unknown if now_ms < begin_limit_ms => {
                Verdict::LookAgainAt(begin_limit_ms)
            }
            Activity::Stopped | Activity::Unknown => Verdict::ReadScreen,
        };
        Some((id, verdict))
    }

    /// `None` for what is not in words yet, or is about a request that is forgotten.
    pub(super) fn text_of(&self, address: &str, message: &Message) -> Option<String> {
        // Recall can run even when the terminal isn't ready for delivery.
        if self.for_another_terminal(message, self.terminals.get(address)?) {
            return None;
        }
        Some(match message {
            Message::First { text, .. } => text.clone(),
            Message::Task(id) => {
                let request = self.request(*id)?;
                let number = self.number_for(address, *id)?;
                let how = match self.has_tools(address) {
                    true => "When done, answer with the `reply` tool of intendo.",
                    // Its tools may be those of a service, of which nobody knows yet.
                    false => {
                        "When done, answer with the `reply` tool of intendo. If you don't have \
                         it, end with the complete answer, which is read from your screen then."
                    }
                };
                let mut text = format!(
                    "{}\n\n(Request {number} from {}. {how})",
                    request.task, request.from.name
                );
                if let Some(files) = self.files_to_leave_alone(address) {
                    text.push('\n');
                    text.push_str(&files);
                }
                text
            }
            Message::Reminder(id) => {
                let request = self.request(*id)?;
                let number = self.number_for(address, *id)?;
                format!(
                    "(Request {number} from {} is still open: {}\nAnswer it with the `reply` tool of \
                     intendo, also if you could not do it.)",
                    request.from.name,
                    util::truncate_and_trailoff(&request.task, 200)
                )
            }
            Message::Answer(id) => {
                let request = self.shown_request(*id, Shown::ToAsker)?;
                format!("You asked {}\n{}", request.in_short(), request.report())
            }
            Message::News(_) => return None,
        })
    }

    /// What an open request waits for, in words.
    pub fn note(&self, request: &Request, now_ms: u64) -> String {
        let name = &request.to.name;
        let agent = request.to.address.as_ref();
        let Some(terminal) = agent.and_then(|address| self.terminals.get(address)) else {
            return format!("{name} is starting");
        };
        let is_working_on_it = terminal.current == Some(request.id);
        match terminal.activity() {
            Activity::NeedsUser => format!("{name} is waiting for the user"),
            _ if is_working_on_it => format!("{name} is working on it"),
            Activity::Unknown if terminal.startup.is_some() => {
                format!(
                    "{name} has not said that it is ready, so it may be asking the user something"
                )
            }
            _ if terminal.startup.is_some() => format!("{name} is starting"),
            _ if terminal.is_about_to_begin(now_ms) || terminal.current.is_some() => {
                format!("{name} has something else to finish first")
            }
            Activity::Working => format!("{name} has something else to finish first"),
            Activity::Stopped | Activity::Unknown => format!("{name} is about to get it"),
        }
    }
}

pub(crate) fn project_place(root: &Path, place: &str) -> Option<String> {
    let place = place.trim();
    if place.chars().any(char::is_control) {
        return None;
    }
    let (file, line) = match place.rsplit_once(':') {
        Some((file, line)) => (file, Some(line.parse::<std::num::NonZeroUsize>().ok()?)),
        None => (place, None),
    };
    if file.contains(':') {
        return None;
    }
    let path = root.join(file);
    let relative = path.strip_prefix(root).ok()?;
    if relative
        .components()
        .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return None;
    }
    let file = relative.components().collect::<std::path::PathBuf>();
    let file = file.to_str()?;
    Some(match line {
        Some(line) => format!("{file}:{line}"),
        None => file.to_owned(),
    })
}
