//! When a message goes into an agent.
//!
//! Nothing here reacts to single events. After whatever happened, [`Core::advance`]
//! looks at everything as it is now, so an event that is missed or comes twice
//! changes nothing.

use agent_hub_client::{Need, Outcome, RequestId};

use super::news::Told;
use super::records::plan_of;
use super::terminals::{Activity, Delivered, StopReport, Terminal};
use super::{Caller, Core, Delivery, Effect, Sent, TerminalId};

/// How long an agent that stopped may take to go on by itself, for example
/// because an answer it waited for arrives.
pub(super) const STOPPED_GRACE_MS: u64 = 2_000;
/// How long an agent may take to begin with a message it got.
pub(super) const BEGIN_LIMIT_MS: u64 = 30_000;
/// How long an agent that is ready may take to connect its tools.
pub(super) const TOOLS_GRACE_MS: u64 = 5_000;
/// How long Herdr may take to bring back an agent that it lost.
const LOST_LIMIT_MS: u64 = 60_000;
/// How long a program that can't say when it is ready gets to show its prompt.
const QUIET_START_MS: u64 = 3_000;
const RETRY_MS: u64 = 1_000;
/// How often it is looked whether the user has answered what stands on a screen.
const QUESTION_RETRY_MS: u64 = 3_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Message {
    Task(RequestId),
    /// What it was started for, once the agent at `after` is done.
    First {
        text: String,
        after: Option<String>,
    },
    /// It stopped without replying to this.
    Reminder(RequestId),
    /// The answer to what it asked and did not wait for.
    Answer(RequestId),
    /// From the plans, put together when it is typed. It never waits in a queue.
    News(Vec<Told>),
}

impl Core {
    /// Does whatever can be done now.
    pub fn advance(&mut self, now_ms: u64) {
        self.withdraw_questions(now_ms);
        if !self.is_connected {
            return;
        }
        self.wake_ms = None;
        self.end_broken_waits(now_ms);
        self.waits_for_limits = false;
        loop {
            self.has_changed = false;
            self.end_old_permissions(now_ms);
            self.advance_plans(now_ms);
            for address in self.terminals.keys().cloned().collect::<Vec<_>>() {
                // A CLI we do not recognise can ask through MCP. A connection
                // alone is never evidence that it is safe to type into a terminal.
                if !self.is_gone(&address, now_ms) {
                    self.notice_beginning(&address);
                    self.notice_answer(&address);
                    self.judge(&address, now_ms);
                    self.notice_stop(&address);
                    self.end_lost_turn(&address, now_ms);
                    self.deliver(&address, now_ms);
                } else if !self.has_tools(&address) {
                    continue;
                }
                let need = self.need_of(&address, now_ms);
                if let Some(terminal) = self.terminals.get_mut(&address) {
                    terminal.need = match need {
                        None | Some(Need::Screen | Need::Unfinished)
                            if terminal.stop == StopReport::ModelLimit =>
                        {
                            Some(Need::ModelLimit)
                        }
                        other => other,
                    };
                }
            }
            self.end_the_unseated();
            // What changed can let others go on that were looked at before.
            if !self.has_changed {
                break;
            }
        }
    }

    pub(super) fn wake_at(&mut self, at_ms: u64) {
        self.wake_ms = Some(self.wake_ms.map_or(at_ms, |wake_ms| wake_ms.min(at_ms)));
    }

    /// Whether no agent is in this terminal any more. Its requests end when
    /// that is certain: a restart looks the same at first.
    fn is_gone(&mut self, address: &str, now_ms: u64) -> bool {
        let Some(terminal) = self.terminals.get_mut(address) else {
            return true;
        };
        if terminal.is_agent() {
            terminal.gone_since_ms = None;
            return false;
        }
        let limit_ms = match terminal.is_live() {
            true => STOPPED_GRACE_MS,
            false => LOST_LIMIT_MS,
        };
        let given_up_ms = *terminal.gone_since_ms.get_or_insert(now_ms) + limit_ms;
        if now_ms < given_up_ms {
            if terminal.current.is_some() || !terminal.messages.is_empty() {
                self.wake_at(given_up_ms);
            }
            return true;
        }
        let party = terminal.party();
        terminal.messages.clear();
        self.fail_requests_to(&party, "ended before it answered", now_ms);
        true
    }

    /// What was on the command line counts as given once the agent is at work.
    fn notice_beginning(&mut self, address: &str) {
        let Some(terminal) = self.terminals.get_mut(address) else {
            return;
        };
        let has_begun = match terminal.activity() {
            Activity::Working => true,
            Activity::NeedsUser | Activity::Stopped => terminal.turn() > 0,
            // It will never say.
            Activity::Unknown => terminal.cli().is_some_and(|cli| !cli.reports_status),
        };
        let startup = terminal.startup.as_mut().filter(|_| has_begun);
        let Some(told) = startup.and_then(|startup| startup.on_the_line.take()) else {
            return;
        };
        terminal.startup = None;
        terminal
            .messages
            .retain(|message| !matches!(message, Message::First { .. }));
        let turn = terminal.turn();
        self.mark_told(address, told, turn);
    }

    fn deliver(&mut self, address: &str, now_ms: u64) {
        let Some(terminal) = self.terminals.get(address) else {
            return;
        };
        if terminal.sending.is_some() || self.is_being_checked(address) {
            return;
        }
        let next = terminal.messages.iter().position(|message| match message {
            Message::Reminder(_) | Message::Answer(_) | Message::News(_) => true,
            Message::Task(_) => terminal.current.is_none(),
            Message::First { after, .. } => {
                terminal.current.is_none()
                    && after
                        .as_ref()
                        .and_then(|after| self.terminals.get(after))
                        .is_none_or(|after| after.is_done(now_ms))
            }
        });
        let (message, text) = match next.and_then(|next| terminal.messages.get(next)) {
            Some(message) => (message.clone(), self.text_of(address, message)),
            None if terminal.current.is_some() || terminal.unconfirmed_letters => return,
            None => {
                let news = self.news_for(address);
                if news.is_empty() {
                    self.remind(address, now_ms);
                    return self.seek_answer(address, now_ms);
                }
                // It would only answer that nothing is left of its limits.
                if let Some(until_ms) = self.waits_until(address, now_ms) {
                    return self.wait_for_limits(until_ms);
                }
                (Message::News(news.told), Some(news.parts.join("\n\n")))
            }
        };
        match self.ready_at(address, now_ms) {
            Some(ready_ms) if ready_ms <= now_ms => {}
            Some(ready_ms) => return self.wake_at(ready_ms),
            None => return,
        }
        let Some(text) = text else {
            return;
        };
        if let Message::Task(id) = &message
            && let Some(saved) = self
                .requests
                .get(id)
                .filter(|saved| saved.from_plan.is_some())
        {
            if !self.has_tools(address) && now_ms < self.judge_from_ms {
                return self.wake_at(self.judge_from_ms);
            }
            let request = &saved.request;
            if let Err(error) = self.check_chat(&request.project, &terminal.id(), &request.to.name)
            {
                return self.finish_request(
                    *id,
                    Outcome::Failed {
                        reason: error.to_string(),
                    },
                    now_ms,
                );
            }
            // A restart can lose the receipt. Resume this request instead of typing it twice.
            let turn = terminal.turn();
            self.update_request(*id, |request| {
                request.request.outcome = Outcome::Working;
                request.sent_ms = now_ms;
                request.turn = turn;
            });
        }
        if let Some(terminal) = self.terminals.get_mut(address)
            && let Some(next) = next
        {
            terminal.messages.remove(next);
        }
        self.send(address, message, text);
    }

    pub(super) fn send(&mut self, address: &str, message: Message, text: String) {
        let Some(terminal) = self.terminals.get_mut(address) else {
            return;
        };
        let introduction = terminal
            .startup
            .as_ref()
            .and_then(|startup| startup.introduction.as_ref());
        let text = match introduction {
            Some(introduction) => format!("{introduction}\n\n{text}"),
            None => text,
        };
        let (only_if_idle, cli) = (
            terminal.record.status.as_deref() == Some("idle"),
            terminal.cli(),
        );
        let target = terminal.id();
        terminal.sending = Some(message.clone());
        terminal.is_typed(&message, &text);
        if let Message::News(told) = &message {
            self.is_being_written(address, told);
        }
        self.effects.push(Effect::Send {
            terminal: target,
            text,
            only_if_idle,
            cli,
        });
    }

    /// When a message can go into an agent, as far as time alone decides that.
    pub(super) fn ready_at(&self, address: &str, now_ms: u64) -> Option<u64> {
        let terminal = self.terminals.get(address)?;
        let mut ready_ms = terminal.retry_ms;
        match terminal.activity() {
            Activity::Working | Activity::NeedsUser => return None,
            Activity::Stopped => {
                if let Some(delivered) = terminal.delivered
                    && terminal.is_about_to_begin(now_ms)
                {
                    ready_ms = ready_ms.max(delivered.at_ms + BEGIN_LIMIT_MS);
                }
                if let Some(startup) = &terminal.startup {
                    let grace_ms = match &startup.on_the_line {
                        Some(_) => BEGIN_LIMIT_MS,
                        None if self.has_tools(address) => 0,
                        None => TOOLS_GRACE_MS,
                    };
                    let reported_ms = terminal.record.status_ms.unwrap_or(0);
                    ready_ms = ready_ms.max(reported_ms.max(startup.since_ms) + grace_ms);
                }
            }
            Activity::Unknown => {
                if let Some(startup) = &terminal.startup {
                    let is_silent = startup.ready_when_quiet
                        || terminal.cli().is_some_and(|cli| !cli.reports_status);
                    if !is_silent {
                        // What it shows could be a dialog, which typing would answer.
                        return None;
                    }
                    ready_ms = ready_ms.max(startup.since_ms + QUIET_START_MS);
                }
            }
        }
        Some(ready_ms)
    }

    /// Since when an agent has stopped for good, as far as can be told. `None` while
    /// it is at work or about to be.
    pub(super) fn stopped_ms(&self, terminal: &Terminal, now_ms: u64) -> Option<u64> {
        let is_quiet = terminal.activity() == Activity::Stopped
            && terminal.sending.is_none()
            && !terminal.is_about_to_begin(now_ms);
        is_quiet.then(|| {
            let stopped_ms = terminal.record.status_ms.unwrap_or(0) + STOPPED_GRACE_MS;
            stopped_ms.max(self.judge_from_ms)
        })
    }
}

/// What became of the effects.
impl Core {
    /// Whether something is on its way into this agent, and nobody knows yet if it arrived.
    pub fn is_being_told(&self, caller: &Caller) -> bool {
        let Caller::Agent(address) = caller else {
            return false;
        };
        let terminal = self.terminals.get(address);
        terminal.is_some_and(|terminal| terminal.sending.is_some())
    }

    #[cfg(test)]
    pub fn sent(&mut self, address: &str, sent: Sent, now_ms: u64) {
        let target = self.terminal_id(address).expect("the terminal is there");
        self.sent_to(&target, sent, now_ms);
    }

    pub fn sent_to(&mut self, target: &TerminalId, sent: Sent, now_ms: u64) {
        let address = &target.address;
        let Some(terminal) = self
            .terminals
            .get_mut(address)
            .filter(|it| it.record.created_ms == target.created_ms)
        else {
            return;
        };
        let Some(message) = terminal.sending.take() else {
            return;
        };
        if !matches!(sent, Sent::In { .. } | Sent::Unknown) {
            terminal.was_not_typed();
        }
        if let Message::News(told) = &message {
            self.was_written(address, told, &sent);
        }
        let Some(terminal) = self.terminals.get_mut(address) else {
            return;
        };
        if matches!(sent, Sent::Refused(_) | Sent::Unknown)
            && let Message::News(told) = &message
            && let Some((seat, first)) = told.iter().find_map(|part| match part {
                Told::Letters(seat, letters) => Some((seat, letters.start)),
                _ => None,
            })
        {
            // Keep them for finish without typing a possibly delivered message twice.
            let saved = plan_of(seat).and_then(|plan| self.plans.get(&plan));
            terminal.unconfirmed_letters = saved
                .and_then(|saved| saved.talk(seat))
                .is_some_and(|talk| talk.first_waiting == first);
            log::warn!("delivery to {address} was not confirmed: {sent:?}");
            return self.advance(now_ms);
        }
        if sent == Sent::ModelLimit {
            terminal.stop = StopReport::ModelLimit;
        } else if terminal.stop == StopReport::ModelLimit {
            terminal.stop = StopReport::Known;
        }
        // A reply can replace a screen while it is on its way. Its own delivery
        // must survive the result of the earlier send, even if that send failed.
        let superseded = match &message {
            Message::Answer(id) => {
                terminal.messages.contains(&message)
                    || self
                        .requests
                        .get(id)
                        .is_none_or(|saved| saved.delivery != Delivery::Later)
            }
            Message::Task(id) | Message::Reminder(id) => self
                .requests
                .get(id)
                .is_none_or(|saved| !saved.request.outcome.is_open()),
            _ => false,
        };
        let unknown = sent == Sent::Unknown;
        let turn = match sent {
            Sent::In { turn } => turn,
            // Typing it twice would be worse than looking whether it arrived.
            Sent::Unknown => terminal.turn(),
            sent @ (Sent::NotNow | Sent::Question | Sent::ModelLimit) => {
                let waiting = match &message {
                    Message::Task(id) if !superseded => Some(*id),
                    _ => None,
                };
                if !superseded && !matches!(message, Message::News(_)) {
                    terminal.messages.push_front(message);
                }
                terminal.is_asking = sent == Sent::Question;
                let wait_ms = if sent == Sent::NotNow {
                    RETRY_MS
                } else {
                    QUESTION_RETRY_MS
                };
                terminal.retry_ms = now_ms + wait_ms;
                if let Some(id) = waiting
                    && self
                        .requests
                        .get(&id)
                        .is_some_and(|request| request.from_plan.is_some())
                {
                    self.update_request(id, |request| {
                        request.request.outcome = Outcome::Waiting;
                        request.sent_ms = 0;
                    });
                }
                return self.advance(now_ms);
            }
            Sent::Refused(reason) => {
                if !superseded {
                    self.refused(address, message, reason, now_ms);
                }
                return self.advance(now_ms);
            }
        };

        terminal.is_asking = false;
        terminal.startup = None;
        terminal.delivered = Some(Delivered {
            turn,
            at_ms: now_ms,
        });
        let is_open = |id: &RequestId| {
            self.requests
                .get(id)
                .is_some_and(|saved| saved.request.outcome.is_open())
        };
        match message {
            Message::Task(id) | Message::Reminder(id) if is_open(&id) => {
                terminal.current = Some(id);
                self.update_request(id, |saved| {
                    saved.turn = turn;
                    saved.sent_ms = now_ms;
                    saved.request.outcome = Outcome::Working;
                });
            }
            Message::Answer(id) if !superseded => {
                self.update_request(id, |saved| {
                    saved.delivery = if unknown {
                        Delivery::Unconfirmed
                    } else {
                        Delivery::None
                    }
                });
            }
            Message::News(told) => self.mark_told(address, told, turn),
            // It was answered while the message was on its way.
            Message::Task(_)
            | Message::Reminder(_)
            | Message::First { .. }
            | Message::Answer(_) => {}
        }
        self.advance(now_ms);
    }

    fn refused(&mut self, address: &str, message: Message, reason: String, now_ms: u64) {
        match message {
            Message::Task(id) => {
                return self.finish_request(id, Outcome::Failed { reason }, now_ms);
            }
            Message::Answer(id) => {
                self.update_request(id, |saved| saved.delivery = Delivery::Unconfirmed)
            }
            Message::News(told) => self.mark_told(address, told, 0),
            Message::First { .. } | Message::Reminder(_) => {}
        }
        log::warn!("a message did not reach {address}: {reason}");
    }

    pub fn screen_read(&mut self, address: &str, screen: String, now_ms: u64) {
        self.knows_why(address, &screen, now_ms);
        if let Some(terminal) = self.terminals.get_mut(address)
            && let Some(id) = terminal.reading.take()
            && terminal.current == Some(id)
            // It may have gone on in the meantime.
            && matches!(terminal.activity(), Activity::Stopped | Activity::Unknown)
        {
            self.finish_request(id, Outcome::NoReply { screen }, now_ms);
        }
        self.advance(now_ms);
    }
}
