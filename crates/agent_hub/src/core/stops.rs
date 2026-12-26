//! Somebody in a plan stopped before they handed in their work. First it is found out why:
//! nothing may be left of the user's limits, or their CLI reports an error. Not every CLI
//! calls the first an error, so all of them are asked.

use agent_hub_client::{Role, Seat, Tool};

use super::terminals::StopReport;
use super::{Core, Effect};

/// How much of a screen is passed on with an error.
const ERROR_LINES: usize = 5;
const LIMIT_IS_NEW: &str = "You were stopped because the user's subscription was used up. It is \
                            new again. Go on where you stopped.";
const NOT_FINISHED: &str = "You stopped without calling `finish`. Call it with your answer, also \
                            if you could not do all of it";

impl Core {
    /// An error is looked at right away. Whoever only stopped may have something to read
    /// first.
    pub(super) fn notice_error(&mut self, address: &str) {
        let has_error = self.terminals.get(address).is_some_and(|it| it.has_error());
        if has_error && self.plan_of_seat(address).is_some() {
            self.look_why(address);
        }
    }

    /// Whether that is known already.
    fn look_why(&mut self, address: &str) -> bool {
        let cli = self.runs_on_now(address).cli;
        let Some(terminal) = self.terminals.get_mut(address) else {
            return false;
        };
        if terminal.stop == StopReport::Nothing {
            terminal.stop = StopReport::Looking;
            self.effects.push(Effect::LookWhyStopped {
                address: address.to_owned(),
                cli,
            });
        }
        terminal.stop != StopReport::Looking
    }

    /// Whoever stopped without handing in their work is told once.
    pub(super) fn remind(&mut self, address: &str, now_ms: u64) {
        let Some((plan, seat)) = self.plan_of_seat(address) else {
            return;
        };
        let (Some(saved), Some(terminal)) = (self.plans.get(&plan), self.terminals.get(address))
        else {
            return;
        };
        let is_due = saved
            .talk(&seat)
            .is_some_and(|talk| talk.has_begun && !talk.is_reminded)
            && self.owes(saved, &seat)
            && self.has_tools(address)
            // Whatever stopped it would stop it again.
            && !terminal.has_error();
        if !is_due {
            return;
        }
        let Some(stopped_ms) = self.stopped_ms(terminal, now_ms) else {
            return;
        };
        if now_ms < stopped_ms {
            return self.wake_at(stopped_ms);
        }
        if !self.look_why(address) {
            return;
        }
        let tools = self.role_of(address).map_or(&[][..], Role::tools);
        let or_ask = match tools.contains(&Tool::AskManager) {
            true => ", or `ask_manager` if you need something",
            false => "",
        };
        self.change_plan_of(plan, |_, saved| {
            if let Some(talk) = saved.talk_mut(&seat) {
                talk.is_reminded = true;
                talk.letters.push(format!("{NOT_FINISHED}{or_ask}."));
            }
        });
    }

    /// `screen`: the end of what is on it. By now it is known what is left of the limits.
    pub(super) fn knows_why(&mut self, address: &str, screen: &str, now_ms: u64) {
        let waits = self.waits_until(address, now_ms).is_some();
        let Some(terminal) = self.terminals.get_mut(address) else {
            return;
        };
        if terminal.stop != StopReport::Looking {
            return;
        }
        terminal.stop = match waits {
            true => StopReport::AtLimit,
            false => StopReport::Known,
        };
        let has_error = terminal.has_error();
        let name = terminal.party().name;
        let Some((plan, seat)) = self.plan_of_seat(address) else {
            return;
        };
        if waits {
            // It arrives when it is true.
            self.change_plan_of(plan, |_, saved| {
                if let Some(talk) = saved.talk_mut(&seat)
                    && !talk.letters.iter().any(|letter| letter == LIMIT_IS_NEW)
                {
                    talk.letters.push(LIMIT_IS_NEW.to_owned());
                }
            });
            return;
        }
        if !has_error {
            return;
        }
        let lines = screen.lines().rev().filter(|line| !line.trim().is_empty());
        let mut lines = lines.take(ERROR_LINES).collect::<Vec<_>>();
        lines.reverse();
        self.change_plan_of(plan, |_, saved| {
            let otherwise = match saved.is_try_out {
                true => "call `try_out` again with that one",
                false => "change the plan",
            };
            let letter = format!(
                "{name} reports an error and can't go on. The end of its screen:\n{}\n\nThe user \
                 can put it right in its terminal. If another agent or model would help, \
                 {otherwise}.",
                lines.join("\n")
            );
            let leader = match &seat {
                Seat::Employee { branch, .. } => {
                    let has_leader = saved
                        .plan
                        .branch(branch)
                        .is_some_and(|it| it.manager.is_some());
                    has_leader.then(|| saved.manager_seat(branch))
                }
                Seat::BranchManager { .. } | Seat::ProjectManager => None,
            };
            match leader.and_then(|leader| saved.talk_mut(&leader)) {
                Some(talk) => talk.letters.push(letter),
                None => saved.letters.push(letter),
            }
        });
    }
}
