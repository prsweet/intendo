//! What each agent of a plan used, for the user to see and for the next estimate.

use agent_hub_client::{AgentChoice, PlanId, Role, Seat, Spent, Typical, Used};
use agent_launch::AgentCli;

use super::records::{SavedPlan, plan_of};
use super::seats::session_of;
use super::terminals::Activity;
use super::{Caller, Core, Effect, Ticket};

/// One start of an agent for a seat of a plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeatStart {
    pub plan: PlanId,
    pub seat: Seat,
    /// Names the folder with its files too.
    pub start: Ticket,
    pub cli: &'static AgentCli,
}

impl Core {
    /// Asks what an agent has used, when it stopped for now or is about to go.
    pub(super) fn look_at_use(&mut self, address: &str) {
        let Some(terminal) = self.terminals.get(address) else {
            return;
        };
        // One that is asked to go has lost its seat already, but it worked for it.
        let (Some(seat), Some(start), Some(cli)) = (
            self.labelled_seat(terminal),
            session_of(terminal),
            terminal.last_cli,
        ) else {
            return;
        };
        let plans = match plan_of(&seat) {
            Some(plan) => vec![plan],
            None => {
                let led = self.plans.iter().filter(|(_, saved)| {
                    saved.plan.state.is_open() && saved.plan.by.address.as_deref() == Some(address)
                });
                led.map(|(id, _)| *id).collect()
            }
        };
        for plan in plans {
            let Some(saved) = self.plans.get(&plan) else {
                continue;
            };
            let since_ms = match seat {
                Seat::ProjectManager => saved.begun_ms,
                Seat::BranchManager { .. } | Seat::Employee { .. } => 0,
            };
            self.effects.push(Effect::ReadUse {
                start: SeatStart {
                    plan,
                    seat: seat.clone(),
                    start,
                    cli,
                },
                since_ms,
            });
        }
    }

    pub fn used(&mut self, start: SeatStart, spent: Spent) {
        if spent.is_nothing() {
            return;
        }
        let SeatStart {
            plan,
            seat,
            start,
            cli,
        } = start;
        let runs_on = self.plans.get(&plan).and_then(|saved| {
            let (role, choice) = who_sits(saved, &seat)?;
            let model = choice.and_then(|choice| self.model_of(&saved.plan.project, choice));
            Some((role, model))
        });
        self.change_plan_of(plan, |_, saved| {
            let mut known = saved.plan.used.iter_mut();
            let known = known.find(|used| used.start == start.0 && used.seat == seat);
            match (known, runs_on) {
                (Some(known), _) => known.spent = spent,
                (None, Some((role, model))) => saved.plan.used.push(Used {
                    seat,
                    start: start.0,
                    role,
                    cli: cli.id.to_owned(),
                    model,
                    spent,
                }),
                // The step is not there any more.
                (None, None) => {}
            }
        });
        self.learn_what_is_typical();
    }

    pub(super) fn learn_what_is_typical(&mut self) {
        let used = self.plans.values().flat_map(|saved| {
            let is_running = saved.plan.state.is_open();
            // Those who still work have not used all of it.
            saved.plan.used.iter().filter(move |used| {
                !is_running
                    || (used.seat != Seat::ProjectManager && saved.address_in(&used.seat).is_none())
            })
        });
        self.typical = Typical::of(used);
    }

    /// When the turn began that an agent is in.
    pub(super) fn turn_began_ms(&self, caller: &Caller) -> Option<u64> {
        let Caller::Agent(address) = caller else {
            return None;
        };
        let terminal = self.terminals.get(address)?;
        (terminal.activity() == Activity::Working).then_some(terminal.record.status_ms?)
    }

    fn model_of(&self, project: &str, choice: &AgentChoice) -> Option<String> {
        match choice {
            AgentChoice::New(agent) => agent.model.clone(),
            AgentChoice::Saved { name, model, .. } => {
                model
                    .clone()
                    .or_else(|| match &self.find_saved(project, name)?.program {
                        agent_files::Program::Cli { model, .. } => model.clone(),
                        agent_files::Program::Command(_) => None,
                    })
            }
        }
    }
}

/// What somebody in this seat does, and who that is by the plan.
fn who_sits<'a>(saved: &'a SavedPlan, seat: &Seat) -> Option<(Role, Option<&'a AgentChoice>)> {
    Some(match seat {
        Seat::ProjectManager => (Role::ProjectManager, None),
        Seat::BranchManager { branch, .. } => {
            let manager = saved.plan.branch(branch)?.manager.as_ref()?;
            (Role::BranchManager, Some(&manager.choice))
        }
        Seat::Employee { branch, step, .. } => {
            let draft = &saved.plan.branch(branch)?.step(step)?.draft;
            (draft.kind.role(), Some(&draft.who))
        }
    })
}
