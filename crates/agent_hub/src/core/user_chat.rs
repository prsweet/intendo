//! The chat of the user with each manager: see [`agent_hub_client::ChatMessage`].
//!
//! What the user wrote is part of the news of whoever has the seat, so it goes in when nothing
//! else is being done there, and a new manager gets what the one before left unanswered.

use agent_hub_client::{
    ChatMessage, MessageId, MessageState, Party, Seat, Speaker, TellUser, Tool, WriteToManager,
};
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use super::news::{News, Told};
use super::records::plan_of;
use super::{Caller, Core, Effect};

/// Of each chat. Those that were not given yet are never dropped.
const KEPT: usize = 300;
/// How much of a chat a manager is told that was not there or does not know it any more.
const TOLD_AGAIN: usize = 8;
const TOLD_OF_EACH: usize = 600;

const ANSWER_HERE: &str = "Answer with `tell_user`, all of it and only there: they don't see your \
                           terminal. If it needs a plan, the plan is your answer.";
const MAY_BE_KNOWN: &str = "(You may have this one already.)";
const NO_ANSWER_YET: &str = "The user has no answer from you to what they wrote in Intendo, and \
                             they don't see your terminal. Call `tell_user` with all of it.";
const READS_IT_THERE: &str = "The user talks to you in Intendo and does not see your terminal. If \
                              they have to know or decide something now, call `tell_user`.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedMessage {
    pub message: ChatMessage,
    pub(super) project: String,
    /// See [`WriteToManager::id`].
    pub(super) sent_as: String,
    /// The address of whoever got it. For anybody else it is new.
    pub(super) given_to: Option<String>,
    pub(super) reminder: Reminder,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Reminder {
    #[default]
    None,
    Due,
    Given,
}

impl SavedMessage {
    fn state(&self) -> Option<MessageState> {
        match self.message.from {
            Speaker::User { state } => Some(state),
            Speaker::Manager { .. } => None,
        }
    }

    fn set_state(&mut self, new: MessageState) {
        if let Speaker::User { state } = &mut self.message.from {
            *state = new;
        }
    }

    fn was_given_to(&self, address: &str) -> bool {
        self.given_to.as_deref() == Some(address)
    }

    fn is_new_to(&self, address: &str) -> bool {
        match self.state() {
            Some(MessageState::Waiting) => true,
            Some(MessageState::Given | MessageState::Uncertain) => !self.was_given_to(address),
            Some(MessageState::Answered | MessageState::NoAnswer) | None => false,
        }
    }

    /// It may have reached them or not.
    fn is_uncertain_for(&self, address: &str) -> bool {
        self.state() == Some(MessageState::Uncertain) && self.was_given_to(address)
    }

    fn waits_for(&self, address: &str) -> bool {
        self.state() == Some(MessageState::Given) && self.was_given_to(address)
    }

    fn is_from(&self, address: &str) -> bool {
        matches!(&self.message.from, Speaker::Manager { who } if who.address.as_deref() == Some(address))
    }
}

impl Core {
    pub fn write_to_manager(
        &mut self,
        caller: &Caller,
        write: WriteToManager,
        now_ms: u64,
    ) -> Result<ChatMessage> {
        let WriteToManager {
            directory,
            with,
            text,
            id: sent_as,
        } = write;
        if *caller != Caller::Editor {
            bail!("only the user writes to a manager like this");
        }
        let (_, project) = self.place_of(caller, Some(&directory))?;
        let mut known = self.chat.values();
        if let Some(known) = known.find(|it| !sent_as.is_empty() && it.sent_as == sent_as) {
            return Ok(known.message.clone());
        }
        match &with {
            Seat::ProjectManager => {}
            Seat::BranchManager { plan, branch } => {
                let plan = self.plan(*plan)?;
                let found = plan.branch(branch).filter(|_| plan.project == project.id());
                let found = found.with_context(|| format!("there is no branch {branch} here"))?;
                if found.manager.is_none() {
                    bail!("nobody leads {branch}. Write to the project manager");
                }
                if !plan.state.is_open() || found.state.is_over() {
                    bail!("{branch} is closed already");
                }
            }
            Seat::Employee { .. } => bail!("only a manager can be written to"),
        }
        let from = Speaker::User {
            state: MessageState::Waiting,
        };
        let id = self.add_message(project.id(), with, text, from, sent_as, now_ms)?;
        self.advance(now_ms);
        let saved = self.chat.get(&id).context("the message is gone")?;
        Ok(saved.message.clone())
    }

    pub fn tell_user(&mut self, caller: &Caller, tell: TellUser, now_ms: u64) -> Result<()> {
        self.allow(caller, Tool::TellUser)?;
        let Caller::Agent(address) = caller else {
            bail!("`tell_user` is for managers");
        };
        let (project, seat) = self
            .chat_of(address)
            .context("only a manager has a chat with the user")?;
        let who = self.party_of(caller)?;
        let from = Speaker::Manager { who };
        self.add_message(&project, seat, tell.text, from, String::new(), now_ms)?;
        self.has_answered(caller);
        self.advance(now_ms);
        Ok(())
    }

    /// The user has something to go by: a message, or a plan that they see.
    pub(super) fn has_answered(&mut self, caller: &Caller) {
        let Caller::Agent(address) = caller else {
            return;
        };
        let chat = self.chat_with(address);
        let is_open = |it: &SavedMessage| it.waits_for(address) || it.is_uncertain_for(address);
        let comes_late = !chat.iter().any(|it| is_open(it));
        let mut answered = chat.iter().rev();
        let answered = answered.find(|it| it.state() == Some(MessageState::Answered));
        let last_answered = answered.map(|it| it.message.id);
        self.change_messages(
            |it| {
                let is_late = comes_late
                    && it.state() == Some(MessageState::NoAnswer)
                    && it.was_given_to(address)
                    && Some(it.message.id) > last_answered;
                is_open(it) || is_late
            },
            |it| {
                it.set_state(MessageState::Answered);
                it.reminder = Reminder::None;
            },
        );
    }

    fn add_message(
        &mut self,
        project: &str,
        with: Seat,
        text: String,
        from: Speaker,
        sent_as: String,
        now_ms: u64,
    ) -> Result<MessageId> {
        let text = text.trim().to_owned();
        if text.is_empty() {
            bail!("the message is empty");
        }
        let last = self.chat.keys().next_back().map_or(0, |id| id.0);
        let id = MessageId(last + 1);
        let its = self.chat.values().filter(|it| {
            it.project == project
                && it.message.with == with
                && it.state() != Some(MessageState::Waiting)
        });
        let its = its.map(|it| it.message.id).collect::<Vec<_>>();
        for old in its.iter().take((its.len() + 1).saturating_sub(KEPT)) {
            self.chat.remove(old);
            self.effects.push(Effect::ForgetMessage(*old));
        }
        let saved = SavedMessage {
            message: ChatMessage {
                id,
                with,
                at_ms: now_ms,
                text,
                from,
            },
            project: project.to_owned(),
            sent_as,
            given_to: None,
            reminder: Reminder::None,
        };
        self.effects.push(Effect::SaveMessage(saved.clone()));
        self.chat.insert(id, saved);
        self.has_changed = true;
        Ok(id)
    }

    fn change_messages(
        &mut self,
        is_meant: impl Fn(&SavedMessage) -> bool,
        change: impl Fn(&mut SavedMessage),
    ) {
        for saved in self.chat.values_mut().filter(|it| is_meant(it)) {
            change(saved);
            self.effects.push(Effect::SaveMessage(saved.clone()));
            self.has_changed = true;
        }
    }

    /// Whose chat with the user this agent has: the project and the seat.
    fn chat_of(&self, address: &str) -> Option<(String, Seat)> {
        let seat = self.seat_of(address)?;
        let project = match &seat {
            Seat::ProjectManager => self.terminals.get(address)?.project.clone()?,
            Seat::BranchManager { .. } => {
                let saved = self.plans.get(&plan_of(&seat)?)?;
                saved.plan.project.clone()
            }
            Seat::Employee { .. } => return None,
        };
        Some((project, seat))
    }

    fn chat_with(&self, address: &str) -> Vec<&SavedMessage> {
        let Some((project, seat)) = self.chat_of(address) else {
            return Vec::new();
        };
        let messages = self.chat.values();
        messages
            .filter(|it| it.project == project && it.message.with == seat)
            .collect()
    }

    /// What the user wrote and this manager does not have yet, with what they may not have.
    /// The latter alone is no reason to type anything: it would be there twice.
    fn written_to(&self, address: &str) -> Option<(String, Vec<MessageId>)> {
        let chat = self.chat_with(address);
        chat.iter().find(|it| it.is_new_to(address))?;
        self.with_uncertain(&chat, address)
    }

    fn with_uncertain(
        &self,
        chat: &[&SavedMessage],
        address: &str,
    ) -> Option<(String, Vec<MessageId>)> {
        let new = chat
            .iter()
            .filter(|it| it.is_new_to(address) || it.is_uncertain_for(address));
        let new = new.collect::<Vec<_>>();
        if new.is_empty() {
            return None;
        }
        let knows_the_chat = chat
            .iter()
            .any(|it| it.was_given_to(address) || it.is_from(address));
        let before = (!knows_the_chat)
            .then(|| said_last(chat, address))
            .flatten();
        let before = before.map(|before| {
            format!(
                "What the user and whoever led before you said to each other in Intendo:\n\n\
                 {before}\n\n"
            )
        });
        let texts = new.iter().map(|it| {
            let text = &it.message.text;
            match it.is_uncertain_for(address) {
                true => format!("{MAY_BE_KNOWN}\n{text}"),
                false => text.clone(),
            }
        });
        let texts = texts.collect::<Vec<_>>();
        let text = format!(
            "{}The user writes to you in Intendo:\n\n{}\n\n{ANSWER_HERE}",
            before.unwrap_or_default(),
            texts.join("\n\n")
        );
        Some((text, new.iter().map(|it| it.message.id).collect()))
    }

    /// The same for one that is at work, which has it with this.
    pub(super) fn take_written(&mut self, caller: &Caller) -> Option<String> {
        let Caller::Agent(address) = caller else {
            return None;
        };
        let (text, ids) = self.with_uncertain(&self.chat_with(address), address)?;
        self.was_written(address, &ids);
        Some(text)
    }

    pub(super) fn news_of_chat(&self, address: &str, news: &mut News) {
        if let Some((text, ids)) = self.written_to(address) {
            return news.add(text, Told::Written(ids));
        }
        let chat = self.chat_with(address);
        if chat.iter().any(|it| it.state().is_some()) {
            let due = chat
                .iter()
                .filter(|it| it.waits_for(address) && it.reminder == Reminder::Due);
            let due = due.map(|it| it.message.id).collect::<Vec<_>>();
            if !due.is_empty() {
                news.add(NO_ANSWER_YET.to_owned(), Told::NoAnswerYet(due));
            } else if !news.is_empty() {
                news.parts.push(READS_IT_THERE.to_owned());
            }
        }
    }

    /// Nobody answers any more once a branch is closed.
    pub(super) fn close_chats(&mut self) {
        let plans = &self.plans;
        let is_over = |seat: &Seat| {
            let Seat::BranchManager { plan, branch } = seat else {
                return false;
            };
            let plan = plans.get(plan).map(|saved| &saved.plan);
            plan.is_none_or(|plan| {
                !plan.state.is_open() || plan.branch(branch).is_none_or(|it| it.state.is_over())
            })
        };
        let left = self.chat.iter().filter(|(_, it)| {
            !matches!(
                it.state(),
                None | Some(MessageState::Answered | MessageState::NoAnswer)
            ) && is_over(&it.message.with)
        });
        let left = left.map(|(id, _)| *id).collect::<Vec<_>>();
        self.change_messages(
            |it| left.contains(&it.message.id),
            |it| it.set_state(MessageState::NoAnswer),
        );
    }

    /// For a manager whose conversation was shortened.
    pub(super) fn last_said(&self, address: &str) -> Option<String> {
        let said = said_last(&self.chat_with(address), address)?;
        Some(format!(
            "What you and the user said to each other in Intendo last. Answer there, with \
             `tell_user`:\n\n{said}"
        ))
    }

    pub(super) fn was_written(&mut self, address: &str, ids: &[MessageId]) {
        self.change_messages(
            |it| {
                ids.contains(&it.message.id)
                    && (it.is_new_to(address) || it.is_uncertain_for(address))
            },
            |it| {
                it.set_state(MessageState::Given);
                it.given_to = Some(address.to_owned());
                it.reminder = Reminder::None;
            },
        );
    }

    pub(super) fn was_reminded_to_answer(&mut self, ids: &[MessageId]) {
        self.change_messages(
            |it| ids.contains(&it.message.id),
            |it| it.reminder = Reminder::Given,
        );
    }

    /// Nobody knows whether this has arrived. Gives back what is not of the chat.
    pub(super) fn leave_uncertain(&mut self, address: &str, mut told: Vec<Told>) -> Vec<Told> {
        let mut ids = Vec::new();
        told.retain(|told| match told {
            Told::Written(written) => {
                ids.extend(written.iter().copied());
                false
            }
            _ => true,
        });
        self.change_messages(
            |it| ids.contains(&it.message.id),
            |it| {
                it.set_state(MessageState::Uncertain);
                it.given_to = Some(address.to_owned());
            },
        );
        told
    }

    /// Whoever ends their turn without an answer is told once, and after that the user is.
    pub(super) fn seek_answer(&mut self, address: &str, now_ms: u64) {
        let Some(terminal) = self.terminals.get(address) else {
            return;
        };
        let is_due = self.chat.values().any(|it| it.waits_for(address))
            && self.has_tools(address)
            && !terminal.has_error()
            && !self.waits_for_others(address);
        if !is_due {
            return;
        }
        let Some(stopped_ms) = self.stopped_ms(terminal, now_ms) else {
            return;
        };
        if now_ms < stopped_ms {
            return self.wake_at(stopped_ms);
        }
        if let Some(until_ms) = self.waits_until(address, now_ms) {
            return self.wait_for_limits(until_ms);
        }
        self.change_messages(
            |it| it.waits_for(address) && it.reminder != Reminder::Due,
            |it| match it.reminder {
                Reminder::None => it.reminder = Reminder::Due,
                Reminder::Due | Reminder::Given => it.set_state(MessageState::NoAnswer),
            },
        );
    }

    /// Whether it ended its turn because an answer comes to it as a message.
    fn waits_for_others(&self, address: &str) -> bool {
        let asks_above = self.plan_of_seat(address).is_some_and(|(plan, seat)| {
            let talk = self.plans.get(&plan).and_then(|saved| saved.talk(&seat));
            talk.is_some_and(|talk| talk.question.is_some())
        });
        let is_its = |party: &Party| party.address.as_deref() == Some(address);
        let mut asked = self.requests.values().map(|it| &it.request);
        asks_above
            || asked.any(|it| is_its(&it.from) && it.outcome.is_open())
            || self
                .plans
                .values()
                .any(|it| it.open_try_out().is_some() && is_its(&it.plan.by))
    }
}

/// Without what comes to whoever is at `address` as a message of its own.
fn said_last(chat: &[&SavedMessage], address: &str) -> Option<String> {
    let known = chat.iter().rev().filter(|it| !it.is_new_to(address));
    let mut last = known.take(TOLD_AGAIN).collect::<Vec<_>>();
    last.reverse();
    let said = last.iter().map(|it| {
        let who = match it.message.from {
            Speaker::User { .. } => "User",
            Speaker::Manager { .. } => "Manager",
        };
        let text = &it.message.text;
        match text.char_indices().nth(TOLD_OF_EACH) {
            Some((end, _)) => format!("{who}: {} […]", &text[..end]),
            None => format!("{who}: {text}"),
        }
    });
    let said = said.collect::<Vec<_>>();
    (!said.is_empty()).then(|| said.join("\n\n"))
}
