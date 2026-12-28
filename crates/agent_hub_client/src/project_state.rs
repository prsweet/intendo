//! What the hub says about a project, and how it changes.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{
    Agent, AgentChoice, BeingWritten, BranchId, ChatMessage, InstalledCli, OpenPoint, OpenTryOut,
    Party, Plan, PlanId, Request, Rules, SavedAgent, Seat, StepDraft, Typical,
};

/// What the user starts the project with, to try what a branch does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RunCommand {
    /// What the user said it is.
    pub saved: Option<String>,
    /// What the files of the project suggest.
    pub guess: Option<String>,
}

/// The steps of a branch that worked well, kept to be used again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTeam {
    pub name: String,
    pub purpose: String,
    pub manager: Option<AgentChoice>,
    pub steps: Vec<StepDraft>,
    pub limit: u32,
    pub for_all_projects: bool,
}

/// A file of the user's that can't be read as it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileProblem {
    pub path: PathBuf,
    /// What is wrong and what is allowed, for the user.
    pub problem: String,
}

/// A file that more than one agent changed since it was last committed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overlap {
    /// Relative to the top of the repository.
    pub path: PathBuf,
    pub agents: Vec<Party>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProjectState {
    pub project: String,
    pub root: PathBuf,
    /// Whether the hub is connected to Herdr. Without it nothing is known about
    /// which agents run.
    pub connected: bool,
    pub clis: Vec<InstalledCli>,
    pub agents: Vec<Agent>,
    pub saved: Vec<SavedAgent>,
    pub teams: Vec<SavedTeam>,
    pub problems: Vec<FileProblem>,
    pub requests: Vec<Request>,
    pub plans: Vec<Plan>,
    pub try_outs: Vec<OpenTryOut>,
    pub overlaps: Vec<Overlap>,
    /// What agents used in other plans, to tell what a new one will use. Those of this
    /// project if there were any, and otherwise those of all projects.
    #[serde(default)]
    pub typical: Vec<Typical>,
    #[serde(default)]
    pub run: RunCommand,
    pub rules: Option<Rules>,
    /// With all managers. See [`ProjectState::chat_with`].
    #[serde(default)]
    pub chat: Vec<ChatMessage>,
    #[serde(default)]
    pub points: Vec<OpenPoint>,
    /// What managers are writing now, of those whose CLI shows it.
    #[serde(default)]
    pub writing: Vec<BeingWritten>,
}

impl ProjectState {
    pub fn agent(&self, address: &str) -> Option<&Agent> {
        self.agents.iter().find(|agent| agent.address == address)
    }

    pub fn project_manager(&self) -> Option<&Agent> {
        self.in_seat(&Seat::ProjectManager)
    }

    pub fn branch_manager(&self, plan: PlanId, branch: &BranchId) -> Option<&Agent> {
        self.in_seat(&Seat::BranchManager {
            plan,
            branch: branch.clone(),
        })
    }

    /// Whoever works in a branch, without its manager.
    pub fn employees<'a>(
        &'a self,
        plan: PlanId,
        branch: &'a BranchId,
    ) -> impl Iterator<Item = &'a Agent> {
        self.agents.iter().filter(move |agent| {
            let seat = agent.seat.as_ref();
            seat.is_some_and(|seat| {
                matches!(seat, Seat::Employee { .. }) && seat.is_in(plan, branch)
            })
        })
    }

    /// Whoever tries something out, from when it is started.
    pub fn runner(&self, try_out: PlanId) -> Option<&Agent> {
        self.agents.iter().find(|agent| {
            let seat = agent.seat.as_ref();
            seat.is_some_and(|it| matches!(it, Seat::Employee { plan, .. } if *plan == try_out))
        })
    }

    /// Those outside of any plan.
    pub fn own_agents(&self) -> impl Iterator<Item = &Agent> {
        self.agents.iter().filter(|agent| agent.seat.is_none())
    }

    fn in_seat(&self, seat: &Seat) -> Option<&Agent> {
        self.agents
            .iter()
            .find(|agent| agent.seat.as_ref() == Some(seat))
    }

    pub fn apply(&mut self, change: ProjectChange) {
        match change.change {
            Change::Moved { state } => *self = *state,
            Change::Connected { connected } => self.connected = connected,
            Change::Clis { clis } => self.clis = clis,
            Change::Agents { agents } => self.agents = agents,
            Change::Saved {
                saved,
                teams,
                problems,
            } => {
                self.saved = saved;
                self.teams = teams;
                self.problems = problems;
            }
            Change::TryOuts { try_outs } => self.try_outs = try_outs,
            Change::Overlaps { overlaps } => self.overlaps = overlaps,
            Change::Typical { typical } => self.typical = typical,
            Change::Run { run } => self.run = run,
            Change::Rules { rules } => self.rules = rules,
            Change::Plan { plan } => match self.plans.binary_search_by_key(&plan.id, |it| it.id) {
                Ok(index) => self.plans[index] = plan,
                Err(index) => self.plans.insert(index, plan),
            },
            Change::Request { request } => {
                match self.requests.binary_search_by_key(&request.id, |it| it.id) {
                    Ok(index) => self.requests[index] = request,
                    Err(index) => self.requests.insert(index, request),
                }
            }
            Change::Chat { message } => {
                match self.chat.binary_search_by_key(&message.id, |it| it.id) {
                    Ok(index) => self.chat[index] = message,
                    Err(index) => self.chat.insert(index, message),
                }
            }
            Change::Writing { writing } => self.writing = writing,
            Change::Points { points } => self.points = points,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectChange {
    pub project: String,
    #[serde(flatten)]
    pub change: Change,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "changed", rename_all = "snake_case")]
pub enum Change {
    /// The agent that watches belongs to another project now, and hears of that one only.
    Moved {
        state: Box<ProjectState>,
    },
    Connected {
        connected: bool,
    },
    Clis {
        clis: Vec<InstalledCli>,
    },
    Agents {
        agents: Vec<Agent>,
    },
    Saved {
        saved: Vec<SavedAgent>,
        teams: Vec<SavedTeam>,
        problems: Vec<FileProblem>,
    },
    Request {
        request: Request,
    },
    Plan {
        plan: Plan,
    },
    TryOuts {
        try_outs: Vec<OpenTryOut>,
    },
    Overlaps {
        overlaps: Vec<Overlap>,
    },
    Typical {
        typical: Vec<Typical>,
    },
    Run {
        run: RunCommand,
    },
    Rules {
        rules: Option<Rules>,
    },
    Chat {
        message: ChatMessage,
    },
    Points {
        points: Vec<OpenPoint>,
    },
    Writing {
        writing: Vec<BeingWritten>,
    },
}

#[cfg(test)]
mod tests {
    use crate::{Outcome, RequestId};

    use super::*;

    #[test]
    fn changes_keep_requests_in_order() {
        let request = |id, outcome| Request {
            id: RequestId(id),
            project: "p".into(),
            from: Party {
                address: Some("t1".into()),
                name: "orc".into(),
            },
            to: Party {
                address: None,
                name: "worker".into(),
            },
            task: "Build it".into(),
            asked_ms: id,
            finished_ms: None,
            outcome,
        };
        let mut state = ProjectState {
            project: "p".into(),
            requests: vec![request(1, Outcome::Working), request(5, Outcome::Working)],
            ..ProjectState::default()
        };
        for (id, outcome) in [
            (3, Outcome::Waiting),
            (
                5,
                Outcome::Answered {
                    text: "ok".into(),
                    places: vec![],
                    sure: None,
                },
            ),
        ] {
            let change = ProjectChange {
                project: "p".into(),
                change: Change::Request {
                    request: request(id, outcome),
                },
            };
            let line = serde_json::to_string(&change).unwrap();
            state.apply(serde_json::from_str(&line).unwrap());
        }
        assert_eq!(
            state
                .requests
                .iter()
                .map(|request| (request.id.0, request.outcome.is_open()))
                .collect::<Vec<_>>(),
            [(1, true), (3, true), (5, false)]
        );
    }

    #[test]
    fn everybody_is_found_by_their_seat() {
        let branch = BranchId("pr-1".into());
        let employee = |branch: &BranchId, step: &str| Seat::Employee {
            plan: PlanId(1),
            branch: branch.clone(),
            step: crate::StepId(step.into()),
        };
        let seats = [
            Some(Seat::ProjectManager),
            Some(Seat::BranchManager {
                plan: PlanId(1),
                branch: branch.clone(),
            }),
            Some(employee(&branch, "api")),
            Some(employee(&BranchId("pr-2".into()), "api")),
            None,
        ];
        let agents = seats.into_iter().zip(1..).map(|(seat, number)| Agent {
            address: format!("t{number}"),
            seat,
            ..Agent::default()
        });
        let state = ProjectState {
            agents: agents.collect(),
            ..ProjectState::default()
        };
        let address = |agent: Option<&Agent>| agent.map(|agent| agent.address.clone());
        assert_eq!(address(state.project_manager()).as_deref(), Some("t1"));
        assert_eq!(
            address(state.branch_manager(PlanId(1), &branch)).as_deref(),
            Some("t2")
        );
        assert_eq!(address(state.branch_manager(PlanId(2), &branch)), None);
        assert_eq!(state.employees(PlanId(1), &branch).count(), 1);
        assert_eq!(address(state.own_agents().next()).as_deref(), Some("t5"));
    }
}
