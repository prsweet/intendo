//! What an agent waits for from the user: to be allowed something, to be answered,
//! or to be looked at.

use std::collections::BTreeMap;

use agent_hub_client::{AnswerPermission, AskPermission, Need, Permission, Permitted, Seat};
use anyhow::{Result, bail};

use super::delivery::BEGIN_LIMIT_MS;
use super::terminals::Activity;
use super::terminals::ErrorReport;
use super::{Answer, Caller, Core, Effect, Ticket};

/// How long an agent may take to say anything before it is taken to ask something first.
const READY_LIMIT_MS: u64 = 25_000;

/// A permission that the user has not decided about.
pub(super) struct Asked {
    pub(super) address: String,
    tool: String,
    detail: String,
    until_ms: u64,
    was_blocked: bool,
}

/// How much of a screen is passed on with an error.
const ERROR_LINES: usize = 5;

impl Core {
    pub fn ask_permission(
        &mut self,
        caller: &Caller,
        ask: AskPermission,
        now_ms: u64,
    ) -> Result<Ticket> {
        let Caller::Agent(address) = caller else {
            bail!("only an agent asks for permission");
        };
        let ticket = self.next_ticket();
        let asked = Asked {
            address: address.clone(),
            tool: ask.tool,
            detail: ask.detail,
            until_ms: now_ms.saturating_add(ask.seconds.saturating_mul(1_000)),
            was_blocked: false,
        };
        self.permissions.insert(ticket.0, asked);
        self.advance(now_ms);
        Ok(ticket)
    }

    pub fn answer_permission(
        &mut self,
        caller: &Caller,
        answer: AnswerPermission,
        now_ms: u64,
    ) -> Result<()> {
        if *caller != Caller::Editor {
            bail!("only the user can allow that");
        }
        if !self.permissions.contains_key(&answer.id) {
            bail!("nothing waits for that answer any more");
        }
        self.end_permission(answer.id, Some(answer.allow));
        self.advance(now_ms);
        Ok(())
    }

    fn end_permission(&mut self, id: u64, allowed: Option<bool>) {
        if self.permissions.remove(&id).is_some() {
            let answer = Answer::Permitted(Permitted { allowed });
            self.effects.push(Effect::Answer(Ticket(id), Ok(answer)));
        }
    }

    pub(super) fn end_old_permissions(&mut self, now_ms: u64) {
        let mut over = Vec::new();
        let mut blocked = BTreeMap::new();
        for (id, asked) in &self.permissions {
            let activity = self.terminals.get(&asked.address).map(|it| it.activity());
            // The user answered in the terminal.
            let went_on = asked.was_blocked
                && matches!(activity, Some(Activity::Working | Activity::Stopped));
            if now_ms >= asked.until_ms || went_on {
                over.push(*id);
            } else if activity == Some(Activity::NeedsUser) {
                blocked.insert(*id, true);
            }
        }
        for id in over {
            self.end_permission(id, None);
        }
        for (id, is_blocked) in blocked {
            if let Some(asked) = self.permissions.get_mut(&id) {
                asked.was_blocked = is_blocked;
            }
        }
        let next = self.permissions.values().map(|asked| asked.until_ms).min();
        if let Some(next) = next {
            self.wake_at(next);
        }
    }

    pub(super) fn withdraw_permissions_of(&mut self, address: &str) {
        let gone = self
            .permissions
            .iter()
            .filter(|(_, asked)| asked.address == address)
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in gone {
            self.end_permission(id, None);
        }
    }

    /// What an agent needs the user for, the most pressing first.
    pub(super) fn need_of(&mut self, address: &str, now_ms: u64) -> Option<Need> {
        let permission = self
            .permissions
            .iter()
            .find(|(_, asked)| asked.address == address);
        if let Some((id, asked)) = permission {
            return Some(Need::Permission(Permission {
                id: *id,
                tool: asked.tool.clone(),
                detail: asked.detail.clone(),
            }));
        }
        let terminal = self.terminals.get(address)?;
        if terminal.activity() == Activity::NeedsUser || terminal.is_asking {
            return Some(Need::Screen);
        }
        let is_quiet = terminal.record.status.is_none()
            && terminal.startup.is_some()
            && terminal.cli().is_none_or(|cli| cli.reports_status);
        if is_quiet {
            let limit_ms = terminal.startup.as_ref()?.since_ms + READY_LIMIT_MS;
            if now_ms >= limit_ms {
                return Some(Need::Start);
            }
            self.wake_at(limit_ms);
            return None;
        }
        let seat = self.seat_of(address)?;
        let (plan, seat) = self
            .plan_of_seat(address)
            .unwrap_or((Default::default(), seat));
        if seat == Seat::ProjectManager {
            return None;
        }
        let saved = self.plans.get(&plan)?;
        let talk = saved.talk(&seat)?;
        if let Some(question) = &talk.question {
            let is_alone = self.manager_of(saved, &seat).is_none();
            return is_alone.then(|| Need::Answer {
                question: question.text.clone(),
            });
        }
        let is_unfinished = talk.is_reminded
            && talk.letters.is_empty()
            && self.owes(saved, &seat)
            && !terminal.has_error();
        if !is_unfinished {
            return None;
        }
        let terminal = self.terminals.get(address)?;
        // Nothing may happen any more, so the hub has to look again by itself.
        let at_ms = match self.stopped_ms(terminal, now_ms) {
            Some(stopped_ms) if now_ms >= stopped_ms => return Some(Need::Unfinished),
            Some(stopped_ms) => stopped_ms,
            None if terminal.is_about_to_begin(now_ms) => {
                terminal.delivered?.at_ms + BEGIN_LIMIT_MS
            }
            None => return None,
        };
        self.wake_at(at_ms);
        None
    }

    /// Reads what went wrong off the screen of an agent of a plan, once each time
    /// that its CLI reports an error, to tell whoever leads it.
    pub(super) fn notice_error(&mut self, address: &str) {
        if self.plan_of_seat(address).is_none() {
            return;
        }
        if let Some(terminal) = self.terminals.get_mut(address)
            && terminal.has_error()
            && terminal.error == ErrorReport::Nothing
        {
            terminal.error = ErrorReport::ReadingScreen;
            self.effects.push(Effect::ReadScreen(address.to_owned()));
        }
    }

    pub(super) fn tell_of_error(&mut self, address: &str, screen: &str) {
        let Some(terminal) = self.terminals.get_mut(address) else {
            return;
        };
        if terminal.error != ErrorReport::ReadingScreen {
            return;
        }
        terminal.error = ErrorReport::Told;
        let name = terminal.party().name;
        let Some((plan, seat)) = self.plan_of_seat(address) else {
            return;
        };
        let lines = screen.lines().rev().filter(|line| !line.trim().is_empty());
        let mut lines = lines.take(ERROR_LINES).collect::<Vec<_>>();
        lines.reverse();
        let letter = format!(
            "{name} reports an error and can't go on. The end of its screen:\n{}\n\nThe user can \
             put it right in its terminal. If another agent or model would help, change the plan.",
            lines.join("\n")
        );
        self.change_plan_of(plan, |_, saved| match seat {
            Seat::Employee { branch, .. } => {
                let manager = saved.manager_seat(&branch);
                if let Some(talk) = saved.talk_mut(&manager) {
                    talk.letters.push(letter);
                }
            }
            Seat::BranchManager { .. } => saved.letters.push(letter),
            Seat::ProjectManager => {}
        });
    }
}
