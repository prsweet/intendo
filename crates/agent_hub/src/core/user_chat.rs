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
use super::{Caller, Core, Effect, Sent};

/// Of each chat, beside what is still open.
const KEPT: usize = 300;
/// How much of a chat a manager is told that was not there or does not know it any more.
const TOLD_AGAIN: usize = 8;
const TOLD_OF_EACH: usize = 600;

const ANSWER_HERE: &str = "Put your complete answer into `tell_user`, once: they don't see your \
                           terminal. A new or changed plan answers by itself.";
const MAY_BE_KNOWN: &str = "(You may have this one already.)";
const NO_ANSWER_YET: &str = "The user has no answer yet to what they wrote to you in Intendo. Put \
                             it into `tell_user`: they don't see your terminal.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedMessage {
    pub message: ChatMessage,
    pub(super) project: String,
    /// See [`WriteToManager::id`].
    pub(super) sent_as: String,
    /// Who got what the user wrote, or is getting it as long as it waits. It is written down
    /// before anything is typed, so another hub does not type it again. Of a message to the
    /// user, who wrote it.
    pub(super) held_by: Option<Holder>,
    pub(super) reminder: Reminder,
}

/// An address alone can be of somebody else later.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Holder {
    address: String,
    /// When the terminal was made.
    made_ms: u64,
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
    /// The hub that was typing it is gone.
    pub(super) fn taken_over(mut self) -> Self {
        if self.state() == Some(MessageState::Waiting) && self.held_by.is_some() {
            self.set_state(MessageState::Uncertain);
        }
        self
    }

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

    /// Whether nothing comes of it any more.
    fn is_over(&self) -> bool {
        matches!(
            self.state(),
            None | Some(MessageState::Answered | MessageState::NoAnswer)
        )
    }

    fn is_with(&self, holder: &Holder) -> bool {
        self.held_by.as_ref() == Some(holder)
    }

    fn is_new_to(&self, holder: &Holder) -> bool {
        let waits = self.state() == Some(MessageState::Waiting);
        waits || (!self.is_over() && !self.is_with(holder))
    }

    /// It may have reached them or not.
    fn is_uncertain_for(&self, holder: &Holder) -> bool {
        self.state() == Some(MessageState::Uncertain) && self.is_with(holder)
    }

    fn waits_for(&self, holder: &Holder) -> bool {
        self.state() == Some(MessageState::Given) && self.is_with(holder)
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
        let id = self.add_message(&project, seat, tell.text, from, String::new(), now_ms)?;
        let holder = self.holder(address);
        self.change_messages(&[id], |it| it.held_by = holder.clone());
        // The answer comes when it has heard from them.
        if !self.waits_for_others(address) {
            self.has_answered(caller);
        }
        self.advance(now_ms);
        Ok(())
    }

    /// The user has something to go by: a message, or what this manager has changed in a plan.
    pub(super) fn has_answered(&mut self, caller: &Caller) {
        let Caller::Agent(address) = caller else {
            return;
        };
        let answered = self.those_of(address, |it, holder| {
            it.waits_for(holder) || it.is_uncertain_for(holder)
        });
        self.change_messages(&answered, |it| it.set_state(MessageState::Answered));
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
        let over = self
            .chat
            .values()
            .filter(|it| it.project == project && it.message.with == with && it.is_over());
        let over = over.map(|it| it.message.id).collect::<Vec<_>>();
        for old in over.iter().take((over.len() + 1).saturating_sub(KEPT)) {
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
            held_by: None,
            reminder: Reminder::None,
        };
        self.effects.push(Effect::SaveMessage(saved.clone()));
        self.chat.insert(id, saved);
        self.has_changed = true;
        Ok(id)
    }

    fn change_messages(&mut self, ids: &[MessageId], change: impl Fn(&mut SavedMessage)) {
        for id in ids {
            let Some(saved) = self.chat.get_mut(id) else {
                continue;
            };
            let before = saved.clone();
            change(saved);
            if *saved != before {
                self.effects.push(Effect::SaveMessage(saved.clone()));
                self.has_changed = true;
            }
        }
    }

    fn holder(&self, address: &str) -> Option<Holder> {
        let terminal = self.terminals.get(address)?;
        Some(Holder {
            address: address.to_owned(),
            made_ms: terminal.record.created_ms,
        })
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

    /// The chat of whoever sits there, and as whom they hold messages.
    fn chat_with(&self, address: &str) -> Option<(Vec<&SavedMessage>, Holder)> {
        let (project, seat) = self.chat_of(address)?;
        let messages = self.chat.values();
        let messages = messages.filter(|it| it.project == project && it.message.with == seat);
        Some((messages.collect(), self.holder(address)?))
    }

    fn those_of(
        &self,
        address: &str,
        is_meant: impl Fn(&SavedMessage, &Holder) -> bool,
    ) -> Vec<MessageId> {
        let Some((chat, holder)) = self.chat_with(address) else {
            return Vec::new();
        };
        let meant = chat.into_iter().filter(|it| is_meant(it, &holder));
        meant.map(|it| it.message.id).collect()
    }

    /// Whether there is something that nobody in this seat has.
    pub(super) fn is_written_to(&self, project: &str, seat: &Seat) -> bool {
        self.chat.values().any(|it| {
            it.project == project
                && it.message.with == *seat
                && matches!(
                    it.state(),
                    Some(MessageState::Waiting | MessageState::Uncertain)
                )
        })
    }

    /// What the user wrote and this manager does not have, or may not have.
    fn written_to(&self, address: &str) -> Option<(String, Vec<MessageId>)> {
        let (chat, holder) = self.chat_with(address)?;
        let new = chat
            .iter()
            .filter(|it| it.is_new_to(&holder) || it.is_uncertain_for(&holder));
        let new = new.collect::<Vec<_>>();
        if new.is_empty() {
            return None;
        }
        let knows_the_chat = chat.iter().any(|it| {
            // It is with them already while it is being typed.
            it.is_with(&holder) && it.state() != Some(MessageState::Waiting)
        });
        let before = (!knows_the_chat)
            .then(|| said_last(&chat, &holder))
            .flatten();
        let before = before.map(|before| {
            format!(
                "What the user and whoever led before you said to each other in Intendo:\n\n\
                 {before}\n\n"
            )
        });
        let texts = new.iter().map(|it| {
            let text = &it.message.text;
            match it.is_uncertain_for(&holder) {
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
        let (text, ids) = self.written_to(address)?;
        let holder = self.holder(address);
        self.change_messages(&ids, |it| {
            it.held_by = holder.clone();
            it.set_state(MessageState::Given);
            it.reminder = Reminder::None;
        });
        Some(text)
    }

    pub(super) fn news_of_chat(&self, address: &str, news: &mut News) {
        // What may have arrived is no reason to type anything: it would be there twice.
        let new = self.those_of(address, SavedMessage::is_new_to);
        if let Some((text, ids)) = self.written_to(address).filter(|_| !new.is_empty()) {
            return news.add(text, Told::Written(ids));
        }
        let due = self.those_of(address, |it, holder| {
            it.waits_for(holder) && it.reminder == Reminder::Due
        });
        if !due.is_empty() {
            news.add(NO_ANSWER_YET.to_owned(), Told::NoAnswerYet(due));
        }
    }

    /// Nobody answers any more once a branch is closed.
    pub(super) fn close_chats(&mut self) {
        let plans = &self.plans;
        let is_closed = |seat: &Seat| {
            let Seat::BranchManager { plan, branch } = seat else {
                return false;
            };
            let plan = plans.get(plan).map(|saved| &saved.plan);
            plan.is_none_or(|plan| {
                !plan.state.is_open() || plan.branch(branch).is_none_or(|it| it.state.is_over())
            })
        };
        let open = self.chat.values().filter(|it| !it.is_over());
        let left = open.filter(|it| is_closed(&it.message.with));
        let left = left.map(|it| it.message.id).collect::<Vec<_>>();
        self.change_messages(&left, |it| it.set_state(MessageState::NoAnswer));
    }

    /// For a manager whose conversation was shortened.
    pub(super) fn last_said(&self, address: &str) -> Option<String> {
        let (chat, holder) = self.chat_with(address)?;
        let said = said_last(&chat, &holder)?;
        Some(format!(
            "What you and the user said to each other in Intendo last. Answer there, with \
             `tell_user`:\n\n{said}"
        ))
    }

    /// This is about to be typed.
    pub(super) fn is_being_written(&mut self, address: &str, told: &[Told]) {
        let Some(holder) = self.holder(address) else {
            return;
        };
        let new = self.among(told, |it| it.is_new_to(&holder));
        self.change_messages(&new, |it| {
            it.held_by = Some(holder.clone());
            it.set_state(MessageState::Waiting);
        });
    }

    /// What became of it. Somebody else may have the message by now, or have answered it.
    pub(super) fn was_written(&mut self, address: &str, told: &[Told], sent: &Sent) {
        let Some(holder) = self.holder(address) else {
            return;
        };
        let on_its_way = |it: &SavedMessage| {
            it.is_with(&holder)
                && matches!(
                    it.state(),
                    Some(MessageState::Waiting | MessageState::Uncertain)
                )
        };
        let ids = self.among(told, on_its_way);
        self.change_messages(&ids, |it| match sent {
            Sent::In { .. } => {
                it.set_state(MessageState::Given);
                it.reminder = Reminder::None;
            }
            Sent::Unknown | Sent::Refused(_) => it.set_state(MessageState::Uncertain),
            Sent::NotNow | Sent::Question => {
                if it.state() == Some(MessageState::Waiting) {
                    it.held_by = None;
                }
            }
        });
    }

    fn among(&self, told: &[Told], is_meant: impl Fn(&SavedMessage) -> bool) -> Vec<MessageId> {
        let ids = told.iter().filter_map(|told| match told {
            Told::Written(ids) => Some(ids),
            _ => None,
        });
        let ids = ids.flatten().copied();
        ids.filter(|id| self.chat.get(id).is_some_and(&is_meant))
            .collect()
    }

    pub(super) fn was_reminded_to_answer(&mut self, ids: &[MessageId]) {
        self.change_messages(ids, |it| {
            if it.reminder == Reminder::Due {
                it.reminder = Reminder::Given;
            }
        });
    }

    /// Whoever ends their turn without an answer is told once, and after that the user is.
    pub(super) fn seek_answer(&mut self, address: &str, now_ms: u64) {
        let asked = self.those_of(address, SavedMessage::waits_for);
        let Some(terminal) = self.terminals.get(address) else {
            return;
        };
        let is_due = !asked.is_empty()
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
        self.change_messages(&asked, |it| match it.reminder {
            Reminder::None => it.reminder = Reminder::Due,
            Reminder::Due => {}
            Reminder::Given => it.set_state(MessageState::NoAnswer),
        });
    }

    /// Whether an answer comes to it as a message, before which it can't say everything.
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

/// Without what comes to them as a message of its own.
fn said_last(chat: &[&SavedMessage], holder: &Holder) -> Option<String> {
    let known = chat.iter().rev().filter(|it| !it.is_new_to(holder));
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
