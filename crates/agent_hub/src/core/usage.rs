//! What each agent of a plan used, for the user to see and for the next estimate.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::PathBuf;

use agent_files::Program;
use agent_hub_client::{AgentChoice, Plan, PlanId, Role, Seat, Typical, Used};
use agent_launch::{AgentCli, Usage, known_agents};

use super::directory::SAVED_AS_LABEL;
use super::records::{SavedPlan, plan_of};
use super::seats::{MODEL_LABEL, session_of};
use super::starts::CLI_LABEL;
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
    /// Some CLIs keep conversations by the folder the writer worked in.
    pub folder: Option<PathBuf>,
    /// The saved agent that it is.
    pub who: Option<String>,
    /// As it was chosen in the plan.
    pub model: Option<String>,
}

/// How large a project is and how heavy its rules are has much to do with what agents use.
#[derive(Default)]
pub(super) struct TypicalByProject {
    projects: BTreeMap<String, Vec<Typical>>,
    all: Vec<Typical>,
}

impl TypicalByProject {
    /// What is known from the project itself, and from all others only for the roles that
    /// nobody had there yet.
    pub(super) fn of(&self, project: &str) -> Vec<Typical> {
        let mut typical = self.projects.get(project).cloned().unwrap_or_default();
        let elsewhere = self.all.iter().filter(|other| {
            let mut here = self.projects.get(project).into_iter().flatten();
            !here.any(|typical| typical.role == other.role)
        });
        typical.extend(elsewhere.cloned());
        typical
    }
}

impl Core {
    /// Asks what an agent has used, when it stopped for now or is about to go.
    pub(super) fn look_at_use(&mut self, address: &str) {
        let Some(terminal) = self.terminals.get(address) else {
            return;
        };
        // One that is asked to go has lost its seat already, but it worked for it.
        let (Some(seat), Some(start)) = (self.labelled_seat(terminal), session_of(terminal)) else {
            return;
        };
        // Whoever is done at once has not shown its program yet.
        let planned = plan_of(&seat).and_then(|plan| self.planned(plan, &seat));
        let (planned_cli, model) = planned.map_or((None, None), |it| (it.cli, it.model));
        let find_cli = |id: String| known_agents().iter().find(|cli| cli.id == id);
        let launched = terminal.record.labels.get(CLI_LABEL).cloned();
        let cli = launched.and_then(find_cli);
        let Some(cli) = cli
            .or(terminal.last_cli)
            .or_else(|| planned_cli.and_then(find_cli))
        else {
            return;
        };
        let model = match &seat {
            Seat::ProjectManager => None,
            _ => terminal.record.labels.get(MODEL_LABEL).cloned().or(model),
        };
        let plans = match plan_of(&seat) {
            Some(plan) => vec![plan],
            None => {
                let led = self.plans.iter().filter(|(_, saved)| {
                    saved.plan.state.is_open()
                        && !saved.is_try_out
                        && saved.plan.by.address.as_deref() == Some(address)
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
                // It may go on with the conversation of an earlier one, whose use is counted
                // there. Two never work in one seat at the same time.
                Seat::BranchManager { .. } | Seat::Employee { .. } => terminal.record.created_ms,
            };
            let folder = match &seat {
                Seat::Employee { branch, step, .. }
                    if matches!(who_sits(saved, &seat), Some((Role::Writer, _))) =>
                {
                    let folder = saved
                        .step(branch, step)
                        .and_then(|(step, _)| step.folder.clone());
                    Some(folder.unwrap_or_else(|| terminal.directory().to_owned()))
                }
                _ => None,
            };
            self.effects.push(Effect::ReadUse {
                start: SeatStart {
                    plan,
                    seat: seat.clone(),
                    start,
                    cli,
                    folder,
                    who: terminal.record.labels.get(SAVED_AS_LABEL).cloned(),
                    model: model.clone(),
                },
                since_ms,
            });
        }
    }

    pub fn used(&mut self, start: SeatStart, usage: Usage) {
        let Usage {
            spent,
            conversation,
            context,
            window,
        } = usage;
        if spent.is_nothing() {
            return;
        }
        let SeatStart {
            plan,
            seat,
            start,
            cli,
            who,
            model,
            ..
        } = start;
        let role = self.plans.get(&plan).and_then(|saved| {
            let (role, _) = who_sits(saved, &seat)?;
            Some(role)
        });
        self.change_plan_of(plan, |_, saved| {
            let mut known = saved.plan.used.iter_mut();
            let known = known.find(|used| used.start == start.0 && used.seat == seat);
            match (known, role) {
                (Some(known), _) => {
                    known.spent = spent;
                    known.conversation = conversation;
                    known.context = context;
                    known.window = window;
                }
                (None, Some(role)) => saved.plan.used.push(Used {
                    seat,
                    start: start.0,
                    role,
                    cli: cli.id.to_owned(),
                    who,
                    model,
                    spent,
                    conversation,
                    context,
                    window,
                }),
                // The step is not there any more.
                (None, None) => {}
            }
        });
        self.learn_what_is_typical();
    }

    pub(super) fn learn_what_is_typical(&mut self) {
        let mut projects = BTreeMap::<&str, Vec<&Used>>::new();
        for saved in self.plans.values() {
            let is_running = saved.plan.state.is_open();
            // Those who still work have not used all of it.
            let used = saved.plan.used.iter().filter(|used| {
                !is_running
                    || (used.seat != Seat::ProjectManager && saved.address_in(&used.seat).is_none())
            });
            projects
                .entry(&saved.plan.project)
                .or_default()
                .extend(used);
        }
        self.typical = TypicalByProject {
            all: Typical::of(projects.values().flatten().copied()),
            projects: projects
                .into_iter()
                .map(|(project, used)| (project.to_owned(), Typical::of(used.into_iter())))
                .collect(),
        };
    }

    /// When the turn began that an agent is in.
    pub(super) fn turn_began_ms(&self, caller: &Caller) -> Option<u64> {
        let Caller::Agent(address) = caller else {
            return None;
        };
        let terminal = self.terminals.get(address)?;
        (terminal.activity() == Activity::Working).then_some(terminal.record.status_ms?)
    }

    /// What the plan says about whoever has this seat.
    pub(super) fn planned(&self, plan: PlanId, seat: &Seat) -> Option<RunsOn> {
        let saved = self.plans.get(&plan)?;
        let (_, choice) = who_sits(saved, seat)?;
        Some(self.runs_on(&saved.plan.project, choice?))
    }

    /// A step can be given to another agent, and an agent can change its CLI. Keep the history,
    /// but offer only conversations of the current writer that it can use, both in the editor and
    /// when starting it: another agent has other instructions.
    pub(super) fn for_comments<'a>(&self, plan: &'a Plan) -> Cow<'a, Plan> {
        let mut shown = Cow::Borrowed(plan);
        for (index, used) in plan.used.iter().enumerate() {
            if used.role != Role::Writer || used.conversation.is_none() {
                continue;
            }
            let Seat::Employee { branch, step, .. } = &used.seat else {
                continue;
            };
            let writer = plan.branch(branch).and_then(|branch| branch.step(step));
            let cli = writer.and_then(|step| self.runs_on(&plan.project, &step.draft.who).cli);
            let is_another = used
                .who
                .as_deref()
                .zip(writer)
                .is_some_and(|(who, writer)| who != writer.draft.who.name());
            let installed = self
                .clis
                .iter()
                .any(|it| it.id == used.cli && it.roles.contains(&Role::Writer));
            if (!installed || is_another || cli.as_ref() != Some(&used.cli))
                && let Some(used) = shown.to_mut().used.get_mut(index)
            {
                used.conversation = None;
            }
        }
        shown
    }

    pub(super) fn runs_on(&self, project: &str, choice: &AgentChoice) -> RunsOn {
        match choice {
            AgentChoice::New(agent) => RunsOn {
                cli: Some(agent.cli.clone()),
                model: agent.model.clone(),
            },
            AgentChoice::Saved { name, model, .. } => {
                let program = self.find_saved(project, name).map(|agent| &agent.program);
                let (cli, usual_model) = match program {
                    Some(Program::Cli { id, model, .. }) => (Some(id.clone()), model.clone()),
                    Some(Program::Command(_)) | None => (None, None),
                };
                RunsOn {
                    cli,
                    model: model.clone().or(usual_model),
                }
            }
        }
    }
}

/// The CLI and the model of an agent, as far as they are chosen.
pub(super) struct RunsOn {
    pub(super) cli: Option<String>,
    pub(super) model: Option<String>,
}

/// What somebody in this seat does, and who that is by the plan.
pub(super) fn who_sits<'a>(
    saved: &'a SavedPlan,
    seat: &Seat,
) -> Option<(Role, Option<&'a AgentChoice>)> {
    Some(match seat {
        Seat::ProjectManager => (Role::ProjectManager, None),
        Seat::BranchManager { branch, .. } => {
            let manager = saved.plan.branch(branch)?.manager.as_ref()?;
            (Role::BranchManager, Some(&manager.choice))
        }
        Seat::Employee { branch, step, .. } => {
            let step = saved.plan.branch(branch)?.step(step)?;
            (saved.role_of(step), Some(&step.draft.who))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_is_told_from_its_own_agents_first() {
        let typical = |role, tokens| Typical {
            role,
            cli: "claude".into(),
            model: None,
            tokens,
            seats: 1,
        };
        let own = typical(Role::Writer, 90_000);
        let reviewer = typical(Role::Reviewer, 20_000);
        let known = TypicalByProject {
            projects: [("large".to_owned(), vec![own.clone()])].into(),
            all: vec![typical(Role::Writer, 40_000), reviewer.clone()],
        };
        assert_eq!(known.of("large"), [own, reviewer]);
        assert_eq!(known.of("new"), known.all);
    }
}
