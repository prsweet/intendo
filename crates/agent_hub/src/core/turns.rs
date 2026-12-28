//! What managers answer when their CLI hands it over, see [`agent_hub_client::ReportTurn`].
//!
//! A CLI tells about all of its turns, and not all of them are for the user: when another chat
//! has asked, that one gets the answer with `reply`, and what the user types into the terminal
//! is answered there. So a turn counts only if it began with exactly what Intendo has typed.

use agent_hub_client::{
    BeingWritten, MessageId, MessageState, ReportTurn, Seat, TurnEvent, TurnId,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::delivery::{Message, STOPPED_GRACE_MS};
use super::news::Told;
use super::terminals::Terminal;
use super::user_chat::WRITES_TO_YOU;
use super::{Caller, Core};

/// Of a terminal whose CLI was started so that it hands over what a manager answers.
pub(super) const TURNS_LABEL: &str = "intendo.turns";

/// Where a message of the user is answered, or where a manager has said something.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum SaidIn {
    /// `tell_user`, whenever that is called.
    #[default]
    Tool,
    /// The turn that begins with this message.
    NextTurn,
    Turn(TurnId),
    /// One that begins when somebody else has answered. There was a turn before that.
    LaterTurn,
}

/// How many texts can still be without a turn. A command never begins one, and a CLI that only
/// tells when it has ended does so while the next one may be typed already.
const TYPED_KEPT: usize = 4;

/// What was typed, until a turn has begun with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Typed {
    text: String,
    /// Not of a task or of what goes with one, which is answered to somebody else.
    is_for_user: bool,
    asks: Vec<MessageId>,
}

impl Typed {
    fn of(message: &Message, text: &str) -> Self {
        let mut is_for_user = true;
        let asks = match message {
            Message::News(told) => {
                let written = told.iter().filter_map(|told| match told {
                    Told::Written(ids) => Some(ids),
                    _ => None,
                });
                written.flatten().copied().collect()
            }
            Message::Answer(_) => Vec::new(),
            Message::Task(_) | Message::First { .. } | Message::Reminder(_) => {
                is_for_user = false;
                Vec::new()
            }
        };
        Self {
            text: without_spaces(text),
            is_for_user,
            asks,
        }
    }
}

/// The one that a manager is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Turn {
    id: TurnId,
    began_ms: u64,
    is_for_user: bool,
    /// The message that is being written, in the words of the CLI, and how many pieces of it
    /// are here.
    message: String,
    pieces: u64,
    /// Everything that was written so far.
    text: String,
}

impl Terminal {
    /// Whether what a manager says here reaches the user without `tell_user`.
    pub(super) fn hands_over(&self) -> bool {
        self.record.labels.contains_key(TURNS_LABEL)
    }

    /// Whether the user has stopped it. Those CLIs say that a turn is done if it has come to
    /// its end, and else that they are idle.
    pub(super) fn was_stopped(&self) -> bool {
        self.hands_over() && self.record.status.as_deref() == Some("idle")
    }

    /// This is about to be typed.
    pub(super) fn is_typed(&mut self, message: &Message, text: &str) {
        if !self.hands_over() {
            return;
        }
        self.typed.push_back(Typed::of(message, text));
        while self.typed.len() > TYPED_KEPT {
            self.typed.pop_front();
        }
    }

    /// Nothing went in after all.
    pub(super) fn was_not_typed(&mut self) {
        self.typed.pop_back();
    }

    /// What one that begins like this was typed for. Nothing that went in before comes later.
    fn take_typed(&mut self, prompt: &str) -> Option<Typed> {
        let at = self.typed.iter().position(|typed| typed.text == prompt)?;
        self.typed.drain(..=at).next_back()
    }

    /// Whether what it says now can be meant for a message that is answered there.
    pub(super) fn can_answer(&self, said_in: &SaidIn) -> bool {
        match said_in {
            SaidIn::Tool | SaidIn::LaterTurn => true,
            // It does not have it yet, unless its CLI only tells about the end.
            SaidIn::NextTurn => self.reported.is_none(),
            SaidIn::Turn(asked) => {
                let turn = self.turn_for_user();
                turn.is_none_or(|turn| turn == asked)
            }
        }
    }

    /// The turn that it is in, if that is one for the user.
    pub(super) fn turn_for_user(&self) -> Option<&TurnId> {
        let turn = self.reported.as_ref().filter(|turn| turn.is_for_user)?;
        Some(&turn.id)
    }
}

impl Core {
    pub fn turn_reported(
        &mut self,
        caller: &Caller,
        report: ReportTurn,
        now_ms: u64,
    ) -> Result<()> {
        let Caller::Agent(address) = caller else {
            return Ok(());
        };
        if self.chat_of(address).is_none() {
            return Ok(());
        }
        let ReportTurn { turn, event } = report;
        match event {
            TurnEvent::Began { prompt } => self.turn_began(address, turn, &prompt, now_ms),
            TurnEvent::Writing {
                message,
                piece,
                text,
            } => {
                self.goes_on(address, &turn, message, piece, &text);
                // Nobody waits for this, and there is a lot of it.
                return Ok(());
            }
            TurnEvent::Ended { prompt, said } => {
                if let Some(prompt) = prompt {
                    self.turn_began(address, turn.clone(), &prompt, now_ms);
                }
                self.turn_ended(address, &turn, said.unwrap_or_default().trim(), now_ms)?;
            }
            TurnEvent::Stopped => self.turn_stopped(address, &turn),
        }
        self.advance(now_ms);
        Ok(())
    }

    pub(super) fn being_written(&self, project: &str) -> Vec<BeingWritten> {
        let writing = self.terminals.iter().filter_map(|(address, terminal)| {
            let turn = terminal.reported.as_ref()?;
            if !turn.is_for_user || turn.text.is_empty() {
                return None;
            }
            let (of, with) = self.chat_of(address)?;
            (of == project).then(|| BeingWritten {
                with,
                text: turn.text.clone(),
            })
        });
        writing.collect()
    }

    fn turn_began(&mut self, address: &str, id: TurnId, prompt: &str, now_ms: u64) {
        // Codex can say again how an earlier one has ended.
        if !self.those_in(address, &id).is_empty() {
            return;
        }
        let prompt = without_spaces(prompt);
        let Some(terminal) = self.terminals.get_mut(address) else {
            return;
        };
        let typed = terminal.take_typed(&prompt);
        let is_ours = typed.as_ref().is_some_and(|typed| typed.is_for_user);
        let mut asked = match typed {
            Some(typed) => typed.asks,
            None => self.typed_by_another_hub(address, &prompt),
        };
        if is_ours {
            asked.extend(self.those_of(address, |it, holder| {
                it.waits_for(holder) && it.said_in == SaidIn::LaterTurn
            }));
        }
        // A branch manager hears of every step, and the user reads that in the chart.
        let is_told_all = is_ours && self.seat_of(address) == Some(Seat::ProjectManager);
        let is_for_user = is_told_all || !asked.is_empty();
        self.change_messages(&asked, |it| {
            it.said_in = SaidIn::Turn(id.clone());
            it.set_state(MessageState::Given);
        });
        if let Some(terminal) = self.terminals.get_mut(address) {
            terminal.reported = Some(Turn {
                id,
                began_ms: now_ms,
                is_for_user,
                message: String::new(),
                pieces: 0,
                text: String::new(),
            });
        }
    }

    /// The words that went in with it are not known any more.
    fn typed_by_another_hub(&self, address: &str, prompt: &str) -> Vec<MessageId> {
        let typed = self.those_of(address, |it, holder| {
            let may_have_it = matches!(
                it.state(),
                Some(MessageState::Uncertain | MessageState::Given)
            );
            may_have_it && it.is_with(holder) && it.said_in == SaidIn::NextTurn && !it.is_command()
        });
        let texts = typed.iter().filter_map(|id| self.chat.get(id));
        let texts = texts.map(|it| without_spaces(&it.message.text));
        let texts = texts.collect::<String>();
        let beside_news = without_spaces(WRITES_TO_YOU) + &texts;
        match prompt == texts || prompt.contains(&beside_news) {
            true => typed,
            false => Vec::new(),
        }
    }

    fn goes_on(&mut self, address: &str, id: &TurnId, message: String, piece: u64, text: &str) {
        let terminal = self.terminals.get_mut(address);
        // The last piece can come after the end, which has all of it.
        let Some(turn) = terminal
            .and_then(|it| it.reported.as_mut())
            .filter(|it| it.id == *id && it.is_for_user)
        else {
            return;
        };
        if turn.message != message {
            turn.text.truncate(turn.text.trim_end().len());
            if !turn.text.is_empty() {
                turn.text.push_str("\n\n");
            }
            turn.message = message;
            turn.pieces = 0;
        }
        if piece >= turn.pieces {
            turn.pieces = piece + 1;
            turn.text.push_str(text);
        }
    }

    fn turn_ended(&mut self, address: &str, id: &TurnId, said: &str, now_ms: u64) -> Result<()> {
        let turn = self.take_turn(address, id);
        let (asked, known) = self
            .those_in(address, id)
            .into_iter()
            .partition::<Vec<_>, _>(|id| self.chat.get(id).is_some_and(|it| it.state().is_some()));
        if asked.is_empty() && known.is_empty() && !turn.is_some_and(|turn| turn.is_for_user) {
            return Ok(());
        }
        if !said.is_empty() {
            self.hand_over(address, id, known, said, now_ms)?;
        }
        let is_open = self.waits_for_others(address);
        self.change_messages(&asked, |it| match it.state() {
            Some(MessageState::Answered) => {}
            // The answer comes when it has heard from them.
            _ if is_open => it.said_in = SaidIn::LaterTurn,
            _ if !said.is_empty() => it.set_state(MessageState::Answered),
            // Most of them only do something.
            _ if it.is_command() => {}
            _ => it.set_state(MessageState::NoAnswer),
        });
        Ok(())
    }

    /// `known`: what it has said in this turn already. Something can make it go on after its
    /// end, and then it ends again.
    fn hand_over(
        &mut self,
        address: &str,
        id: &TurnId,
        mut known: Vec<MessageId>,
        said: &str,
        now_ms: u64,
    ) -> Result<()> {
        if known.is_empty() {
            let own = self.those_of(address, |_, _| true);
            let last = own.last().and_then(|id| self.chat.get(id));
            // With `tell_user`.
            if last.is_some_and(|it| it.state().is_none() && it.message.text == said) {
                return Ok(());
            }
            known.push(self.add_said(address, said.to_owned(), now_ms)?);
        }
        self.change_messages(&known, |it| {
            it.message.text = said.to_owned();
            it.said_in = SaidIn::Turn(id.clone());
        });
        Ok(())
    }

    fn turn_stopped(&mut self, address: &str, id: &TurnId) {
        self.take_turn(address, id);
        let asked = self.those_in(address, id);
        self.change_messages(&asked, |it| {
            if it.state() != Some(MessageState::Answered) {
                it.set_state(MessageState::Stopped);
            }
        });
    }

    fn take_turn(&mut self, address: &str, id: &TurnId) -> Option<Turn> {
        let terminal = self.terminals.get_mut(address)?;
        terminal.reported.take_if(|turn| turn.id == *id)
    }

    /// What was asked and said in it, unless the user has stopped it.
    fn those_in(&self, address: &str, id: &TurnId) -> Vec<MessageId> {
        self.those_of(address, |it, holder| {
            let is_in_it = matches!(&it.said_in, SaidIn::Turn(turn) if turn == id);
            is_in_it && it.is_with(holder) && it.state() != Some(MessageState::Stopped)
        })
    }

    /// Nothing says any more that this one has ended.
    pub(super) fn end_lost_turn(&mut self, address: &str, now_ms: u64) {
        let Some(terminal) = self.terminals.get(address) else {
            return;
        };
        let Some(turn) = &terminal.reported else {
            return;
        };
        // The CLI can report the new turn while Herdr still shows the previous stop.
        if terminal
            .record
            .status_ms
            .is_some_and(|at| at < turn.began_ms)
        {
            return;
        }
        let Some(stopped_ms) = self.stopped_ms(terminal, now_ms) else {
            return;
        };
        // Without a date on the stop, allow the same grace from the beginning of the turn.
        let stopped_ms = stopped_ms.max(turn.began_ms + STOPPED_GRACE_MS);
        if now_ms < stopped_ms {
            return self.wake_at(stopped_ms);
        }
        if let Some(terminal) = self.terminals.get_mut(address) {
            terminal.reported = None;
        }
    }
}

/// A CLI may break the lines of what is typed into it.
fn without_spaces(text: &str) -> String {
    text.split_whitespace().collect()
}
