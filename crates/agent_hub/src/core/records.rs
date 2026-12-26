//! A plan as the hub keeps it: the tree that everybody sees, and beside it what
//! only the hub has to know to go on with it, also after a restart.

use std::collections::BTreeMap;
use std::path::PathBuf;

use agent_hub_client::{
    Branch, BranchId, BranchPlace, Plan, PlanId, PlanState, Seat, Step, StepId, StepKind,
    StepState, Verdict,
};
use agent_worktrees::StepPlace;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPlan {
    pub plan: Plan,
    /// The top folder of the project.
    pub(super) root: PathBuf,
    /// One for each branch, with one for each of its steps.
    pub(super) branches: BTreeMap<BranchId, BranchRecord>,
    /// To whoever proposed it, and not given yet.
    pub(super) letters: Vec<String>,
    pub(super) leftovers: Vec<Leftover>,
    /// When the turn began in which it was proposed. What its manager used before was
    /// for something else.
    #[serde(default)]
    pub(super) begun_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct BranchRecord {
    /// What its folder is called, from when that is being made.
    pub(super) folder_name: Option<String>,
    /// The files that kept it from being merged. The next one who writes in it gets
    /// both versions of them to sort out.
    pub(super) conflicts: Vec<PathBuf>,
    /// Whether a check did not pass on it joined with what is new in the project. The
    /// next one who writes in it gets that too.
    #[serde(default)]
    pub(super) fails_joined: bool,
    pub(super) last_writer: Option<StepId>,
    /// The check that passed on exactly what is in the branch now.
    #[serde(default)]
    pub(super) passed: Option<String>,
    /// With its manager.
    pub(super) talk: Talk,
    /// Whether the one who proposed the plan knows how it ended.
    pub(super) is_told: bool,
    pub(super) steps: BTreeMap<StepId, StepRecord>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct StepRecord {
    pub(super) talk: Talk,
    /// Of a step that writes, for as long as it has a folder.
    pub(super) git_branch: Option<String>,
    /// From when its work is handed in until it is in the branch or goes back.
    pub(super) handover: Option<Handover>,
    /// Of a review that is done.
    pub(super) verdict: Option<Verdict>,
    /// Whether it is the one that joins the branch with what is new in the project,
    /// because of [`BranchRecord::conflicts`] or [`BranchRecord::fails_joined`].
    pub(super) joins: bool,
    /// Whether the one who leads the branch knows how it ended.
    pub(super) is_told: bool,
    /// What the manager told whoever did the step, which its reviewer goes by too.
    #[serde(default)]
    pub(super) heard: Vec<String>,
    /// What the check printed each time that it did not pass.
    #[serde(default)]
    pub(super) failed_checks: Vec<String>,
}

/// What passes between the hub and whoever has a seat.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Talk {
    /// Whether it got its first message.
    pub(super) has_begun: bool,
    /// Whether somebody else began before it.
    pub(super) takes_over: bool,
    /// Not given yet, the oldest first.
    pub(super) letters: Vec<String>,
    pub(super) question: Option<Question>,
    /// Whether it was told that it stopped without handing in its work.
    pub(super) is_reminded: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Question {
    pub(super) text: String,
    /// The last turn that it did not begin because of an answer.
    pub(super) turn: u64,
    /// Whether the one who has to answer knows of it.
    pub(super) is_told: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Handover {
    pub(super) answer: String,
    pub(super) stage: Stage,
    pub(super) needs: Needs,
}

/// What has to be done next with work that was handed in. Each can be done a
/// second time, as the hub may end before it hears how it went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Stage {
    Commit,
    BringIn,
    Check,
    Review,
    Accept,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Needs {
    CheckAndReviews,
    /// The user said that it is good as it is.
    Nothing,
}

/// A folder that goes as soon as nobody is in it any more.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Leftover {
    pub(super) branch: BranchId,
    pub(super) place: BranchPlace,
    /// The folder of this step. That of the branch itself if unset.
    pub(super) step: Option<LeftoverStep>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct LeftoverStep {
    pub(super) id: StepId,
    pub(super) folder: PathBuf,
    pub(super) git_branch: String,
}

impl LeftoverStep {
    pub(super) fn place(&self) -> StepPlace {
        StepPlace {
            folder: self.folder.clone(),
            git_branch: self.git_branch.clone(),
        }
    }
}

impl BranchRecord {
    /// Whether something came up when it was to be merged that only shows with what is
    /// new in the project.
    pub(super) fn needs_joining(&self) -> bool {
        !self.conflicts.is_empty() || self.fails_joined
    }

    pub(super) fn forget_obstacles(&mut self) {
        self.conflicts.clear();
        self.fails_joined = false;
    }
}

impl Talk {
    /// Whoever was here is gone. The next one gets what this one was not told.
    pub(super) fn vacate(&mut self) {
        self.takes_over |= self.has_begun;
        self.has_begun = false;
        self.question = None;
        self.is_reminded = false;
    }
}

impl SavedPlan {
    pub(super) fn new(plan: Plan, root: PathBuf) -> Self {
        let mut saved = Self {
            begun_ms: plan.proposed_ms,
            plan,
            root,
            branches: BTreeMap::new(),
            letters: Vec::new(),
            leftovers: Vec::new(),
        };
        saved.match_records();
        saved
    }

    /// Whether there is anything left to do about it.
    pub(super) fn is_active(&self) -> bool {
        self.plan.state == PlanState::Running || !self.leftovers.is_empty()
    }

    /// Gives every branch and step its record, and drops those of others.
    pub(super) fn match_records(&mut self) {
        let mut records = std::mem::take(&mut self.branches);
        for branch in &self.plan.branches {
            let mut record = records.remove(&branch.id).unwrap_or_default();
            let mut steps = std::mem::take(&mut record.steps);
            for step in &branch.steps {
                let id = &step.draft.id;
                let step = steps.remove(id).unwrap_or_default();
                record.steps.insert(id.clone(), step);
            }
            self.branches.insert(branch.id.clone(), record);
        }
    }

    pub(super) fn record(&self, branch: &BranchId) -> Option<&BranchRecord> {
        self.branches.get(branch)
    }

    pub(super) fn branch_mut(&mut self, id: &BranchId) -> Option<(&mut Branch, &mut BranchRecord)> {
        let mut branches = self.plan.branches.iter_mut();
        Some((
            branches.find(|branch| branch.id == *id)?,
            self.branches.get_mut(id)?,
        ))
    }

    pub(super) fn step(&self, branch: &BranchId, id: &StepId) -> Option<(&Step, &StepRecord)> {
        Some((
            self.plan.branch(branch)?.step(id)?,
            self.branches.get(branch)?.steps.get(id)?,
        ))
    }

    pub(super) fn step_mut(
        &mut self,
        branch: &BranchId,
        id: &StepId,
    ) -> Option<(&mut Step, &mut StepRecord)> {
        let (branch, record) = self.branch_mut(branch)?;
        let mut steps = branch.steps.iter_mut();
        Some((
            steps.find(|step| step.draft.id == *id)?,
            record.steps.get_mut(id)?,
        ))
    }

    /// For the reviewer of a step: what the manager told whoever did it, if anything.
    pub(super) fn told_by_manager(&self, branch: &BranchId, step: &StepId) -> String {
        let heard = self.step(branch, step).map(|(_, record)| &record.heard);
        match heard {
            Some(heard) if !heard.is_empty() => format!(
                "\n\nThe manager told whoever did it the following. Go by it too:\n{}",
                heard.join("\n\n")
            ),
            _ => String::new(),
        }
    }

    /// The address of whoever sits there. `None` also for the seat of another plan.
    pub(super) fn address_in(&self, seat: &Seat) -> Option<&str> {
        let party = match seat {
            Seat::ProjectManager => return None,
            Seat::BranchManager { plan, branch } if *plan == self.plan.id => {
                let manager = self.plan.branch(branch)?.manager.as_ref()?;
                manager.agent.as_ref()?
            }
            Seat::Employee { plan, branch, step } if *plan == self.plan.id => {
                let step = self.plan.branch(branch)?.step(step)?;
                step.agent.as_ref()?
            }
            Seat::BranchManager { .. } | Seat::Employee { .. } => return None,
        };
        party.address.as_deref()
    }

    pub(super) fn talk(&self, seat: &Seat) -> Option<&Talk> {
        match seat {
            Seat::ProjectManager => None,
            Seat::BranchManager { branch, .. } => Some(&self.branches.get(branch)?.talk),
            Seat::Employee { branch, step, .. } => {
                Some(&self.branches.get(branch)?.steps.get(step)?.talk)
            }
        }
    }

    pub(super) fn talk_mut(&mut self, seat: &Seat) -> Option<&mut Talk> {
        match seat {
            Seat::ProjectManager => None,
            Seat::BranchManager { branch, .. } => Some(&mut self.branches.get_mut(branch)?.talk),
            Seat::Employee { branch, step, .. } => {
                let record = self.branches.get_mut(branch)?;
                Some(&mut record.steps.get_mut(step)?.talk)
            }
        }
    }

    pub(super) fn manager_seat(&self, branch: &BranchId) -> Seat {
        Seat::BranchManager {
            plan: self.plan.id,
            branch: branch.clone(),
        }
    }

    pub(super) fn employee_seat(&self, branch: &BranchId, step: &StepId) -> Seat {
        Seat::Employee {
            plan: self.plan.id,
            branch: branch.clone(),
            step: step.clone(),
        }
    }

    /// Every seat of a branch that somebody sits in.
    pub(super) fn taken_seats(&self, branch: &BranchId) -> Vec<Seat> {
        let steps = self.plan.branch(branch).into_iter();
        let steps = steps.flat_map(|it| it.steps.iter());
        let seats = steps.map(|step| self.employee_seat(branch, &step.draft.id));
        seats
            .chain([self.manager_seat(branch)])
            .filter(|seat| self.address_in(seat).is_some())
            .collect()
    }

    pub(super) fn has_leftover(&self, branch: &BranchId, step: &StepId) -> bool {
        self.leftovers.iter().any(|leftover| {
            leftover.branch == *branch && leftover.step.as_ref().is_some_and(|it| it.id == *step)
        })
    }
}

/// The steps that review `step`.
pub(super) fn reviews_of(branch: &Branch, step: &StepId) -> Vec<StepId> {
    let steps = branch.steps.iter();
    steps
        .filter(|review| reviewed_by(review) == Some(step))
        .map(|review| review.draft.id.clone())
        .collect()
}

pub(super) fn reviewed_by(step: &Step) -> Option<&StepId> {
    match &step.draft.kind {
        StepKind::Review { reviews } => Some(reviews),
        StepKind::Write { .. } | StepKind::Read => None,
    }
}

/// Whether others can go on from it. A review has its say while the work is not
/// in the branch yet, which could still go back.
pub(super) fn is_settled(branch: &Branch, id: &StepId) -> bool {
    let Some(step) = branch.step(id) else {
        return false;
    };
    let reviewed = reviewed_by(step).and_then(|reviewed| branch.step(reviewed));
    is_done(step) && reviewed.is_none_or(is_done)
}

pub(super) fn is_done(step: &Step) -> bool {
    matches!(step.state, StepState::Done { .. })
}

/// The plan that a seat belongs to.
pub(super) fn plan_of(seat: &Seat) -> Option<PlanId> {
    match seat {
        Seat::ProjectManager => None,
        Seat::BranchManager { plan, .. } | Seat::Employee { plan, .. } => Some(*plan),
    }
}
