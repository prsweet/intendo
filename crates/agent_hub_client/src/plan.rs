//! Plans: a tree of what is to be done. The project manager draws it, the user
//! approves it, and from then on the hub runs it.
//!
//! ```text
//! Plan ─┬─ Branch, led by a branch manager ─┬─ Step, done by an employee
//!       │                                   └─ Step
//!       └─ Branch ─── Step      a small job needs nobody to lead it
//! ```

mod agent_choice;
mod attempt;
mod branch;
mod calls;
mod comments;
mod standing;
mod step;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{Budget, Party, Role, Spent};

pub use agent_choice::*;
pub use attempt::*;
pub use branch::*;
pub use calls::*;
pub use comments::*;
pub use standing::*;
pub use step::*;

/// Counts up across all projects, so agents and people can say "plan 3".
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(transparent)]
pub struct PlanId(pub u64);

/// Names a branch within its plan, such as `pr-1`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BranchId(pub String);

/// Names a step within its branch, such as `tests`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StepId(pub String);

macro_rules! shown_as_what_it_holds {
    ($($id:ty),*) => {
        $(impl std::fmt::Display for $id {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(formatter)
            }
        })*
    };
}

shown_as_what_it_holds!(PlanId, BranchId, StepId);

/// Where an agent sits in the tree. An agent without one is the user's own.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Seat {
    ProjectManager,
    BranchManager {
        plan: PlanId,
        branch: BranchId,
    },
    Employee {
        plan: PlanId,
        branch: BranchId,
        step: StepId,
    },
}

impl Seat {
    pub fn is_in(&self, wanted_plan: PlanId, wanted_branch: &BranchId) -> bool {
        match self {
            Self::ProjectManager => false,
            Self::BranchManager { plan, branch } | Self::Employee { plan, branch, .. } => {
                *plan == wanted_plan && branch == wanted_branch
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub id: PlanId,
    /// [`Project::id`](crate::Project::id) of the project it is for.
    pub project: String,
    pub title: String,
    pub by: Party,
    pub proposed_ms: u64,
    pub state: PlanState,
    pub branches: Vec<Branch>,
    /// Another version of a running plan, which waits for the user.
    #[serde(default)]
    pub change: Option<PlanChange>,
    /// Why these agents, models and efforts, in the words of whoever proposed it.
    #[serde(default)]
    pub why_team: String,
    /// What each agent used for it, as far as their CLIs say.
    #[serde(default)]
    pub used: Vec<Used>,
    #[serde(default)]
    pub budget: Budget,
}

/// What one start of an agent used for a plan. Whoever has to begin anew in a seat is
/// another start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Used {
    pub seat: Seat,
    /// Tells the starts apart.
    pub start: u64,
    pub role: Role,
    pub cli: String,
    /// The saved agent that it was. None in plans from before this was kept.
    #[serde(default)]
    pub who: Option<String>,
    /// As it was chosen. The CLI's own choice if unset.
    pub model: Option<String>,
    pub spent: Spent,
    /// What its CLI calls the conversation it had, the last one if there were several.
    /// None if the CLI does not say.
    #[serde(default)]
    pub conversation: Option<String>,
    /// How many tokens that conversation had at the end. Whoever goes on with it reads
    /// them all again.
    #[serde(default)]
    pub context: Option<u64>,
    /// How many the model takes at most, if the CLI says so.
    #[serde(default)]
    pub window: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PlanState {
    /// Nothing of it has started. The user has to decide.
    Proposed,
    /// The user wants another one. The manager proposes it as a new plan.
    ChangesWanted {
        note: String,
    },
    Running,
    /// Every branch is merged or dropped.
    Done,
    Cancelled,
}

impl PlanState {
    pub fn is_open(&self) -> bool {
        matches!(self, Self::Proposed | Self::Running)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanChange {
    #[serde(default)]
    pub number: u32,
    pub by: Party,
    /// What is different, in a sentence for the user.
    pub why: String,
    /// All branches as they should be.
    pub branches: Vec<BranchDraft>,
    pub proposed_ms: u64,
}

impl Plan {
    pub fn proposed(&self) -> Proposed {
        match &self.change {
            Some(change) => Proposed::Change {
                number: change.number,
            },
            None => Proposed::Plan,
        }
    }

    /// Proposed, with nothing started.
    pub fn new(
        id: PlanId,
        project: String,
        title: String,
        by: Party,
        proposed_ms: u64,
        branches: Vec<Branch>,
    ) -> Self {
        Self {
            id,
            project,
            title,
            by,
            proposed_ms,
            state: PlanState::Proposed,
            branches,
            change: None,
            why_team: String::new(),
            used: Vec::new(),
            budget: Budget::default(),
        }
    }

    /// The branches whose work is in this one from the start. One that only looks has none
    /// of its own, but whatever it looked at, such as somebody's pull request. So those before
    /// it count in its place.
    pub fn builds_on(&self, branch: &Branch) -> Vec<&Branch> {
        let mut found = Vec::<&Branch>::new();
        let mut seen = BTreeSet::new();
        let mut next = branch.after.iter().rev().collect::<Vec<_>>();
        while let Some(id) = next.pop() {
            let Some(before) = self.branch(id).filter(|_| seen.insert(id)) else {
                continue;
            };
            match before.only_looks() {
                true => next.extend(before.after.iter().rev()),
                false => found.push(before),
            }
        }
        found
    }

    /// What was used in the seats that `is_wanted` says. `None` if nobody knows.
    pub fn used_by(&self, is_wanted: impl Fn(&Used) -> bool) -> Option<Spent> {
        let mut found = self.used.iter().filter(|used| is_wanted(used)).peekable();
        found.peek()?;
        Some(found.map(|used| used.spent).sum())
    }

    pub fn branch(&self, id: &BranchId) -> Option<&Branch> {
        self.branches.iter().find(|branch| branch.id == *id)
    }

    /// The branches as they are once they follow `drafts`, which is what the
    /// chart shows before a change is approved and what the hub does after it.
    /// A branch that has begun and is left out is dropped, not forgotten.
    pub fn follow(&self, drafts: Vec<BranchDraft>) -> Vec<Branch> {
        let mut branches = drafts
            .into_iter()
            .map(|draft| match self.branch(&draft.id) {
                Some(branch) if branch.state.is_over() => branch.clone(),
                Some(branch) => branch.follow(draft),
                None => Branch::new(draft),
            })
            .collect::<Vec<_>>();
        for (index, branch) in self.branches.iter().enumerate() {
            if branch.state == BranchState::Waiting
                || branches.iter().any(|kept| kept.id == branch.id)
            {
                continue;
            }
            let mut branch = branch.clone();
            if !branch.state.is_over() {
                branch.state = BranchState::Dropped;
            }
            branches.insert(index.min(branches.len()), branch);
        }
        branches
    }
}
