//! A plan as the hub keeps it: the tree that everybody sees, and beside it what
//! only the hub has to know to go on with it, also after a restart.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use agent_hub_client::{
    Branch, BranchId, BranchPlace, BranchWait, Chat, Correction, Party, Plan, PlanId, PlanState,
    RequestId, Seat, Step, StepId, StepKind, StepState,
};
use agent_worktrees::{Changed, StepPlace};
use serde::{Deserialize, Serialize};

use super::Job;
use super::comments::Corrected;
use super::past::Moment;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPlan {
    #[serde(default)]
    pub(super) last_change: u32,
    #[serde(default)]
    pub(super) last_revision: u64,
    pub plan: Plan,
    /// The top folder of the project.
    pub(super) root: PathBuf,
    /// One for each branch, with one for each of its steps.
    pub(super) branches: BTreeMap<BranchId, BranchRecord>,
    /// To whoever proposed it, and not given yet.
    pub(super) letters: Vec<String>,
    pub(super) leftovers: Vec<Leftover>,
    /// When the proposing turn began. Earlier usage was for something else.
    #[serde(default)]
    pub(super) begun_ms: u64,
    /// See [`TryOut`](agent_hub_client::TryOut). The user never sees it as a plan.
    #[serde(default)]
    pub(super) is_try_out: bool,
    #[serde(default)]
    pub(super) past: Vec<Moment>,
    /// In which it was proposed, if that has no terminal.
    #[serde(default)]
    pub(super) chat: Option<Chat>,
    /// Who proposed it, once somebody else has taken that place in [`Plan::by`].
    #[serde(default)]
    pub(super) first_by: Option<Party>,
}

// Older plans recorded a name even for branches whose actual folder could differ.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum Folder {
    Named(String),
    ByOwner {},
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct BranchRecord {
    /// Recovered from the branch on load. Only the date needs saving.
    #[serde(skip)]
    last_wait: Option<BranchWait>,
    #[serde(alias = "folder_name")]
    pub(super) folder: Option<Folder>,
    /// Files in conflict. The next writer gets both versions to sort out.
    pub(super) conflicts: Vec<PathBuf>,
    /// The step whose check did not pass on it joined with what is new in the project.
    /// The next one who writes in it gets that too.
    #[serde(default)]
    pub(super) fails_joined_in: Option<StepId>,
    /// Why somebody works on it again without its manager, who does not know that yet.
    #[serde(default)]
    pub(super) past_manager: Option<String>,
    pub(super) last_writer: Option<StepId>,
    /// Where the last writer's check is in [`SavedPlan::past`], if it ran.
    #[serde(default)]
    pub(super) passed_at: Option<usize>,
    /// A merge hook can change the files even when both parents stayed the same.
    #[serde(default)]
    pub(super) tried_tree: Option<String>,
    /// Set from when the user comments on a branch that was ready until it is so again.
    #[serde(default)]
    pub(super) corrected: Option<Corrected>,
    #[serde(default)]
    pub(super) comment_ids: Vec<String>,
    /// All that is new in it, until whoever proposed the plan has been told.
    #[serde(default)]
    pub(super) changed: Vec<Changed>,
    /// With its manager.
    pub(super) talk: Talk,
    /// Whether the one who proposed the plan knows how it ended.
    pub(super) is_told: bool,
    pub(super) steps: BTreeMap<StepId, StepRecord>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct StepRecord {
    /// A live question belongs to this task, including any corrections to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) asked: Option<RequestId>,
    pub(super) talk: Talk,
    /// Of a step that writes, for as long as it has a folder.
    pub(super) git_branch: Option<String>,
    /// From when its work is handed in until it is in the branch or goes back.
    pub(super) handover: Option<Handover>,
    /// Of a step that judges, for as long as it has a folder.
    #[serde(default)]
    pub(super) copy: Option<CopyOfWork>,
    /// Whether it is the one that joins the branch with what is new in the project,
    /// because of [`BranchRecord::conflicts`] or [`BranchRecord::fails_joined_in`].
    pub(super) joins: bool,
    /// Whether the one who leads the branch knows how it ended.
    pub(super) is_told: bool,
    /// What the manager told whoever did the step, which its reviewer goes by too.
    #[serde(default)]
    pub(super) heard: Vec<String>,
    /// What it changed in the branch, until whoever leads that has been told.
    #[serde(default)]
    pub(super) changed: Vec<Changed>,
    /// What the check printed each time that it did not pass.
    #[serde(default)]
    pub(super) failed_checks: Vec<String>,
    /// The user's comments that it is done again for.
    #[serde(default)]
    pub(super) correction: Option<Correction>,
    /// Entries before this point in `SavedPlan::past` had been dealt with when the
    /// user next sent comments on the branch.
    #[serde(default)]
    pub(super) comments_from: usize,
}

/// What a step that judges has before it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct CopyOfWork {
    pub(super) commit: String,
    /// The commit to tell by what is new in it.
    pub(super) started_from: String,
    pub(super) changed: Vec<Changed>,
    /// Whether it is to be judged again since, and may have gone on.
    pub(super) is_old: bool,
}

/// How many of the letters to a seat are kept once they are given.
const GIVEN_KEPT: usize = 5;

/// For whoever has said something about its work and then does more.
pub(super) const SAY_WHAT_IS_NEW: &str =
    "Say only what is new there: what was said before is kept.";

/// What passes between the hub and whoever has a seat.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Talk {
    /// Whether it got its first message.
    pub(super) has_begun: bool,
    /// Whether somebody else began before it.
    pub(super) takes_over: bool,
    /// Not given yet, the oldest first.
    pub(super) letters: Vec<String>,
    /// The last ones that were given, for whoever has to be told again.
    #[serde(default)]
    pub(super) given: Vec<String>,
    /// A receipt can arrive after `finish` gave those letters. Receipts live only in this hub.
    #[serde(skip)]
    pub(super) first_waiting: usize,
    pub(super) question: Option<Question>,
    /// Whether it was told that it stopped without handing in its work.
    pub(super) is_reminded: bool,
    /// What was said about work that then went on, the oldest first.
    #[serde(default)]
    pub(super) said: Vec<String>,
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
    #[serde(default)]
    pub(super) start: Option<u64>,
    #[serde(default)]
    pub(super) screen: Option<agent_hub_client::BranchScreen>,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Needs {
    CheckAndReviews,
    Reviews {
        checked_tree: String,
    },
    /// The user said that it is good as it is.
    Nothing,
}

/// A folder that goes as soon as nobody is in it any more.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Leftover {
    pub(super) branch: BranchId,
    /// None if there is only the copy of a try-out.
    pub(super) place: Option<BranchPlace>,
    /// The folder of this step. That of the branch itself if unset.
    pub(super) step: Option<LeftoverStep>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct LeftoverStep {
    pub(super) id: StepId,
    pub(super) folder: PathBuf,
    /// Not for a copy, which nobody's work is in.
    pub(super) git_branch: Option<String>,
}

impl Leftover {
    pub(super) fn removal(&self) -> Option<Job> {
        let branch = self.place.clone();
        let Some(step) = &self.step else {
            return Some(Job::RemoveBranch { branch: branch? });
        };
        Some(match self.place() {
            Some(step) => Job::RemoveStep {
                branch: branch?,
                step,
            },
            None => Job::RemoveCopy {
                folder: step.folder.clone(),
            },
        })
    }

    /// Of a step that somebody wrote in.
    pub(super) fn place(&self) -> Option<StepPlace> {
        let step = self.step.as_ref()?;
        Some(StepPlace {
            folder: step.folder.clone(),
            git_branch: step.git_branch.clone()?,
        })
    }
}

impl StepRecord {
    /// Work that was handed in goes on, and what was said about it stays true.
    pub(super) fn take_back(&mut self) {
        if let Some(handover) = self.handover.take() {
            self.talk.keep_said(handover.answer);
        }
    }
}

impl LeftoverStep {
    /// Takes its folder away from a step, if it has one.
    pub(super) fn of(step: &mut Step, record: &mut StepRecord) -> Option<Self> {
        record.copy = None;
        let git_branch = record.git_branch.take();
        Some(Self {
            id: step.draft.id.clone(),
            folder: step.folder.take()?,
            git_branch,
        })
    }
}

impl BranchRecord {
    /// Whether something came up when it was to be merged that only shows with what is
    /// new in the project.
    pub(super) fn needs_joining(&self) -> bool {
        !self.conflicts.is_empty() || self.fails_joined_in.is_some()
    }

    /// Whoever proposed the plan knows them now, or does not need them any more.
    pub(super) fn forget_changes(&mut self) {
        self.changed.clear();
        for step in self.steps.values_mut() {
            step.changed.clear();
        }
    }

    pub(super) fn forget_obstacles(&mut self) {
        self.conflicts.clear();
        self.fails_joined_in = None;
    }
}

impl Talk {
    /// A late letter belongs to the seat, even when another agent will do the work.
    pub(super) fn end(&mut self) {
        *self = Self {
            letters: std::mem::take(&mut self.letters),
            first_waiting: self.first_waiting,
            ..Self::default()
        };
    }

    /// The oldest letters have reached whoever sits there.
    pub(super) fn has_given(&mut self, count: usize) {
        let given = self.letters.drain(..count.min(self.letters.len()));
        self.first_waiting += given.len();
        self.given.extend(given);
        let excess = self.given.len().saturating_sub(GIVEN_KEPT);
        self.given.drain(..excess);
    }

    /// Some say all of it again, and nobody has to read it twice.
    pub(super) fn keep_said(&mut self, answer: String) {
        self.said.retain(|before| !answer.contains(before.as_str()));
        if !self.said.iter().any(|before| before.contains(&answer)) {
            self.said.push(answer);
        }
    }

    /// The last answer with all that was said before, as others read nothing but that.
    pub(super) fn said_in_all(&mut self, answer: String) -> String {
        self.keep_said(answer);
        std::mem::take(&mut self.said).join("\n\n")
    }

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
            last_change: 0,
            last_revision: 0,
            begun_ms: plan.proposed_ms,
            plan,
            root,
            branches: BTreeMap::new(),
            letters: Vec::new(),
            leftovers: Vec::new(),
            is_try_out: false,
            past: Vec::new(),
            chat: None,
            first_by: None,
        };
        saved.match_records();
        saved
    }

    /// On load there is no time to give a wait that already existed.
    pub(super) fn date_branch_waits(&mut self, now_ms: Option<u64>) {
        for branch in &mut self.plan.branches {
            let Some(record) = self.branches.get_mut(&branch.id) else {
                continue;
            };
            let wait = match self.plan.state {
                PlanState::Running => branch.wait_for_user(self.plan.id),
                _ => None,
            };
            if wait.is_none() {
                branch.waiting_since_ms = None;
            } else if wait != record.last_wait
                && let Some(now_ms) = now_ms
            {
                branch.waiting_since_ms = Some(now_ms);
            }
            record.last_wait = wait;
        }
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
        StepKind::Write { .. } | StepKind::Test | StepKind::Read => None,
    }
}

/// Whether `later` begins after `earlier` is done, if only because of others between them.
pub(super) fn comes_after(branch: &Branch, later: &StepId, earlier: &StepId) -> bool {
    let mut known = BTreeSet::new();
    let mut open = vec![later];
    while let Some(step) = open.pop().and_then(|id| branch.step(id)) {
        for before in step.draft.after.iter().chain(reviewed_by(step)) {
            if before == earlier {
                return true;
            }
            if known.insert(before) {
                open.push(before);
            }
        }
    }
    false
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
