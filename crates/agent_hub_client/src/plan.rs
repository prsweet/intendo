//! Plans: a tree of what is to be done. The project manager draws it, the user
//! approves it, and from then on the hub runs it.
//!
//! ```text
//! Plan ─┬─ Branch, led by a branch manager ─┬─ Step, done by an employee
//!       │                                   └─ Step
//!       └─ Branch ─── Step      a small job needs nobody to lead it
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{Agent, AgentStatus, Budget, Party, Role, Spent};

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

/// Who does something.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentChoice {
    /// An agent that is saved, on another model or effort than its own if set.
    Saved {
        name: String,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<String>,
        /// Why not on its own ones, for the user. `None` if the user chose these.
        #[serde(default)]
        why: Option<String>,
    },
    /// One that does not exist yet. It is saved, for this and the next time,
    /// when the user approves it.
    New(NewAgent),
}

impl AgentChoice {
    /// On its own model and effort.
    pub fn saved(name: impl Into<String>) -> Self {
        Self::Saved {
            name: name.into(),
            model: None,
            effort: None,
            why: None,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Saved { name, .. } => name,
            Self::New(agent) => &agent.name,
        }
    }

    /// Whether the same agent runs on the same in both, whatever was said for it.
    pub fn runs_like(&self, other: &Self) -> bool {
        let without_reason = |choice: &Self| {
            let mut choice = choice.clone();
            match &mut choice {
                Self::Saved { why, .. } => *why = None,
                Self::New(agent) => agent.why.clear(),
            }
            choice
        };
        without_reason(self) == without_reason(other)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewAgent {
    /// What it is, not what it does this time: `reviewer`, not `review-pr-1`.
    pub name: String,
    /// The id of a known command line agent, such as `claude`.
    pub cli: String,
    /// The CLI's own choice if unset.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    /// Who it is and how it works, for every task it will ever get.
    #[serde(default)]
    pub instructions: String,
    /// Why nobody that exists fits, for the user.
    #[serde(default)]
    pub why: String,
}

impl NewAgent {
    /// Whether both mean the same one. Its model and effort may differ from step to
    /// step: it is saved with the first.
    pub fn is_same(&self, other: &Self) -> bool {
        self.name == other.name
            && self.cli == other.cli
            && self.instructions.trim() == other.instructions.trim()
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
    /// As it was chosen. The CLI's own choice if unset.
    pub model: Option<String>,
    pub spent: Spent,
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
    pub by: Party,
    /// What is different, in a sentence for the user.
    pub why: String,
    /// All branches as they should be.
    pub branches: Vec<BranchDraft>,
    pub proposed_ms: u64,
}

/// What a manager proposes for one branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchDraft {
    pub id: BranchId,
    /// A few words, for the chart.
    pub title: String,
    /// What it is for. Whoever works on it is told this.
    pub goal: String,
    /// What the user wants about who does the work. Only the manager is told, because
    /// an employee would take it for its own task.
    #[serde(default)]
    pub staffing: Option<String>,
    /// Leads the branch. `None` for a small job, whose steps then simply run.
    #[serde(default)]
    pub manager: Option<AgentChoice>,
    /// May be empty if there is a manager, who then plans them.
    #[serde(default)]
    pub steps: Vec<StepDraft>,
    /// The branches whose work it builds on. It starts when they are ready.
    #[serde(default)]
    pub after: Vec<BranchId>,
    #[serde(default)]
    pub from: Base,
    /// How many employees may work at the same time.
    #[serde(default = "default_limit")]
    pub limit: u32,
}

pub fn default_limit() -> u32 {
    3
}

/// What a branch starts from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Base {
    /// The last commit of what the project has checked out.
    #[default]
    Project,
    /// Another branch, a tag or a commit.
    Commit(String),
    /// The number of a pull request on the project's `origin`.
    PullRequest(u64),
}

/// What a manager proposes for one step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepDraft {
    pub id: StepId,
    /// A few words, for the chart.
    pub title: String,
    /// Everything the employee needs to know. It sees nothing else, except the
    /// goal of the branch and the answers of the steps in `after`.
    pub task: String,
    pub who: AgentChoice,
    #[serde(flatten)]
    pub kind: StepKind,
    /// The steps of the same branch that have to be done first.
    #[serde(default)]
    pub after: Vec<StepId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "does", rename_all = "snake_case")]
pub enum StepKind {
    /// Changes files, in a folder of its own. Its work goes into the branch once
    /// the check and every review of it passed.
    Write {
        /// A command that has to succeed in its folder, such as `cargo test`.
        /// What it prints goes back to the employee when it fails.
        #[serde(default)]
        check: Option<String>,
    },
    /// Judges what another step made, before that goes into the branch. If it is not
    /// good, it goes back to whoever made it.
    Review { reviews: StepId },
    /// Uses what is in the branch as its user would, and says whether it works. If it
    /// does not, the manager of the branch decides what to do about it. Without one, it
    /// goes back to whoever wrote last.
    Test,
    /// Reads the branch and answers. It changes nothing.
    Read,
}

impl StepKind {
    pub fn check(&self) -> Option<&str> {
        match self {
            Self::Write { check } => check.as_deref(),
            Self::Review { .. } | Self::Test | Self::Read => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    pub id: BranchId,
    pub title: String,
    pub goal: String,
    #[serde(default)]
    pub staffing: Option<String>,
    /// What everybody on it goes by besides the goal, the newest last: decisions of the
    /// user, and what was tried and does not work. Agents keep them with [`Remember`].
    #[serde(default)]
    pub notes: Vec<String>,
    pub manager: Option<BranchManager>,
    pub steps: Vec<Step>,
    pub after: Vec<BranchId>,
    pub from: Base,
    pub limit: u32,
    pub state: BranchState,
    /// From when it is started until it is merged or dropped.
    pub place: Option<BranchPlace>,
}

/// How far a merge is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Merging {
    /// The checks of its steps run on what it would result in, away from the project.
    Checking,
    /// It goes into the project.
    Joining {
        /// The commit of the project that the checks passed on top of. `None` if there
        /// are no checks, or the user did not want them.
        onto: Option<String>,
    },
    /// Nothing was merged.
    Refused(Refusal),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub reason: String,
    /// What the check printed that did not pass. The user can merge in spite of it.
    pub printed: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchManager {
    pub choice: AgentChoice,
    /// From when it is started.
    pub agent: Option<Party>,
}

/// Where the accepted work of a branch is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchPlace {
    pub folder: PathBuf,
    /// Such as `intendo/pr-1`.
    pub git_branch: String,
    /// The commit to tell by what is new in it: the one it started from, or what the
    /// project had when it was brought in last.
    pub started_from: String,
    /// The git branch that it is merged into.
    pub into: String,
    #[serde(default)]
    pub pushed: Option<Pushed>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pushed {
    /// What was the last commit then. There is more to push if there is a newer.
    pub commit: String,
    /// Where to open or see its pull request, if git said so.
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BranchState {
    /// For the user's approval, or for the branches in `after`.
    Waiting,
    Working,
    /// Everything is done, and it is the user's turn to look and merge.
    Ready {
        summary: String,
        /// From when the user asks for it.
        #[serde(default)]
        merging: Option<Merging>,
    },
    Merged {
        /// What was reported when it was ready.
        #[serde(default)]
        summary: String,
        /// Everything that it changed, in the git branch that it was merged into.
        #[serde(default)]
        commit: Option<String>,
    },
    /// The user has read what it found out. There was nothing to merge: see
    /// [`Branch::only_looks`].
    Finished {
        summary: String,
    },
    /// The user closed it without merging: it was not wanted, or it goes on
    /// elsewhere since it was pushed.
    Dropped,
    Failed {
        reason: String,
    },
}

impl BranchState {
    pub fn ready(summary: impl Into<String>) -> Self {
        Self::Ready {
            summary: summary.into(),
            merging: None,
        }
    }

    /// Whether nothing more happens to it.
    pub fn is_over(&self) -> bool {
        matches!(
            self,
            Self::Merged { .. } | Self::Finished { .. } | Self::Dropped
        )
    }

    /// Whether other branches can go on from it.
    pub fn can_be_built_on(&self) -> bool {
        matches!(
            self,
            Self::Ready { .. } | Self::Merged { .. } | Self::Finished { .. }
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    #[serde(flatten)]
    pub draft: StepDraft,
    pub state: StepState,
    /// Who does it, for as long as it is there.
    pub agent: Option<Party>,
    /// Where it works, for as long as that folder exists.
    pub folder: Option<PathBuf>,
    /// How often its work was sent back by a check, a review or a test.
    #[serde(default)]
    pub returned: u32,
    /// Everything that it changed, once that is in the branch.
    #[serde(default)]
    pub commit: Option<String>,
    /// Whether the user chose who does it, which the manager of the branch keeps to.
    #[serde(default)]
    pub is_users_choice: bool,
    /// Why the manager of the branch added or changed it when the branch had steps
    /// already. The user approved the branch, and not this.
    #[serde(default)]
    pub why_later: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum StepState {
    /// For approval, for what comes before it, or for a free place in the branch.
    Waiting,
    Working,
    /// Its check runs.
    Checking,
    /// Its check passed, and others read its work now.
    InReview {
        answer: String,
    },
    /// Its work is in the branch, or its answer is there.
    Done {
        answer: String,
        /// Of a step that [judges](StepKind::judges).
        #[serde(default)]
        verdict: Option<Verdict>,
    },
    Failed {
        reason: String,
    },
}

impl StepState {
    /// Whether it can be given to somebody else, who goes on with what is there.
    pub fn can_change_hands(&self) -> bool {
        matches!(self, Self::Waiting | Self::Working | Self::Failed { .. })
    }

    /// Without a verdict.
    pub fn done(answer: impl Into<String>) -> Self {
        Self::Done {
            answer: answer.into(),
            verdict: None,
        }
    }

    pub fn answer(&self) -> Option<&str> {
        match self {
            Self::InReview { answer } | Self::Done { answer, .. } => Some(answer),
            _ => None,
        }
    }

    /// What a review or a test found, if it found that something has to change.
    pub fn found(&self) -> Option<&str> {
        match self {
            Self::Done {
                answer,
                verdict: Some(Verdict::NeedsChanges),
            } => Some(answer),
            _ => None,
        }
    }
}

/// How a branch or a step stands, the most urgent first. The sidebar, the chart
/// and the board all show this, so that they never disagree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Standing {
    NeedsYou,
    Failed,
    /// Only a branch: done, and not merged.
    Ready,
    InReview,
    Checking,
    Working,
    Waiting,
    /// Only a step: a review or a test that is done and found what has to change.
    Found,
    /// A step that is done, or a branch that is merged.
    Done,
    /// Only a branch.
    Dropped,
}

impl Step {
    pub fn standing(&self, agents: &[Agent]) -> Standing {
        let address = self.agent.as_ref().and_then(|party| party.address.as_ref());
        let agent = agents.iter().find(|agent| Some(&agent.address) == address);
        let status = agent.map(|agent| &agent.status);
        let needs_you = status.is_some_and(AgentStatus::needs_user);
        match &self.state {
            StepState::Done { .. } if self.state.found().is_some() => Standing::Found,
            StepState::Done { .. } => Standing::Done,
            StepState::Failed { .. } => Standing::Failed,
            _ if needs_you => Standing::NeedsYou,
            StepState::InReview { .. } => Standing::InReview,
            StepState::Checking => Standing::Checking,
            StepState::Working if status == Some(&AgentStatus::AtLimit) => Standing::Waiting,
            StepState::Working => Standing::Working,
            StepState::Waiting => Standing::Waiting,
        }
    }
}

impl Branch {
    /// Not started yet.
    pub fn new(draft: BranchDraft) -> Self {
        Self {
            id: draft.id,
            title: draft.title,
            goal: draft.goal,
            staffing: draft.staffing,
            notes: Vec::new(),
            manager: draft.manager.map(|choice| BranchManager {
                choice,
                agent: None,
            }),
            steps: draft.steps.into_iter().map(Step::new).collect(),
            after: draft.after,
            from: draft.from,
            limit: draft.limit,
            state: BranchState::Waiting,
            place: None,
        }
    }

    /// Whether nobody was to change anything in it, such as in the review of a pull
    /// request. Then there is nothing to merge, and what it started from is not the
    /// user's to merge here.
    pub fn only_looks(&self) -> bool {
        let mut steps = self.steps.iter();
        !steps.any(|step| matches!(step.draft.kind, StepKind::Write { .. }))
    }

    pub fn merging(&self) -> Option<&Merging> {
        match &self.state {
            BranchState::Ready { merging, .. } => merging.as_ref(),
            _ => None,
        }
    }

    pub fn is_merging(&self) -> bool {
        matches!(
            self.merging(),
            Some(Merging::Checking | Merging::Joining { .. })
        )
    }

    pub fn draft(&self) -> BranchDraft {
        BranchDraft {
            id: self.id.clone(),
            title: self.title.clone(),
            goal: self.goal.clone(),
            staffing: self.staffing.clone(),
            manager: self.manager.as_ref().map(|manager| manager.choice.clone()),
            steps: self.steps.iter().map(|step| step.draft.clone()).collect(),
            after: self.after.clone(),
            from: self.from.clone(),
            limit: self.limit,
        }
    }

    pub fn step(&self, id: &StepId) -> Option<&Step> {
        self.steps.iter().find(|step| step.draft.id == *id)
    }

    /// `agents`: those of the project.
    pub fn standing(&self, plan: PlanId, agents: &[Agent]) -> Standing {
        match &self.state {
            BranchState::Merged { .. } | BranchState::Finished { .. } => return Standing::Done,
            BranchState::Dropped => return Standing::Dropped,
            _ => {}
        }
        let here = agents.iter().filter(|agent| {
            let seat = agent.seat.as_ref();
            seat.is_some_and(|seat| seat.is_in(plan, &self.id))
        });
        let here = here.map(|agent| &agent.status).collect::<Vec<_>>();
        let needs_you = here.iter().any(|status| status.needs_user());
        // And nobody else gets on with it meanwhile.
        let is_at_limit = here.contains(&&AgentStatus::AtLimit)
            && !here.contains(&&AgentStatus::Working)
            && !self.steps.iter().any(|it| it.state == StepState::Checking);
        match &self.state {
            _ if needs_you => Standing::NeedsYou,
            BranchState::Failed { .. } => Standing::Failed,
            BranchState::Ready { merging, .. } => match merging {
                Some(Merging::Refused(_)) => Standing::NeedsYou,
                Some(Merging::Checking | Merging::Joining { .. }) => Standing::Checking,
                None => Standing::Ready,
            },
            BranchState::Waiting => Standing::Waiting,
            // If somebody leads the branch, a failed step is theirs to deal with.
            _ if self.manager.is_none()
                && self
                    .steps
                    .iter()
                    .any(|step| matches!(step.state, StepState::Failed { .. })) =>
            {
                Standing::Failed
            }
            _ if is_at_limit => Standing::Waiting,
            _ => Standing::Working,
        }
    }

    /// As it is once it follows `draft`.
    fn follow(&self, draft: BranchDraft) -> Self {
        let has_manager = draft.manager.is_some();
        let steps = if has_manager && draft.steps.is_empty() {
            // They are for its manager to plan, who may have done so by now.
            self.steps.clone()
        } else {
            self.follow_steps(draft.steps)
        };
        // Only a manager can make something of another goal.
        let has_more_to_do = has_manager && draft.goal != self.goal;
        let goes_on = has_more_to_do
            || steps
                .iter()
                .any(|step| !matches!(step.state, StepState::Done { .. }));
        Self {
            id: draft.id,
            title: draft.title,
            goal: draft.goal,
            staffing: draft.staffing,
            notes: self.notes.clone(),
            manager: draft.manager.map(|choice| match &self.manager {
                Some(manager) if manager.choice == choice => manager.clone(),
                _ => BranchManager {
                    choice,
                    agent: None,
                },
            }),
            steps,
            after: draft.after,
            // It has started from somewhere already.
            from: match self.place {
                Some(_) => self.from.clone(),
                None => draft.from,
            },
            limit: draft.limit,
            state: match &self.state {
                BranchState::Ready { .. } | BranchState::Failed { .. } if goes_on => {
                    BranchState::Working
                }
                state => state.clone(),
            },
            place: self.place.clone(),
        }
    }

    /// What is done stays done, also when it is left out.
    pub fn follow_steps(&self, drafts: Vec<StepDraft>) -> Vec<Step> {
        let mut steps = drafts
            .into_iter()
            .map(|draft| match self.step(&draft.id) {
                Some(step) => step.follow(draft),
                None => Step::new(draft),
            })
            .collect::<Vec<_>>();
        for (index, step) in self.steps.iter().enumerate() {
            let is_done = matches!(step.state, StepState::Done { .. });
            if is_done && !steps.iter().any(|kept| kept.draft.id == step.draft.id) {
                steps.insert(index.min(steps.len()), step.clone());
            }
        }
        steps
    }
}

impl Step {
    /// Not started yet.
    pub fn new(draft: StepDraft) -> Self {
        Self {
            draft,
            state: StepState::Waiting,
            agent: None,
            folder: None,
            returned: 0,
            commit: None,
            is_users_choice: false,
            why_later: None,
        }
    }

    /// The same work goes on, also when somebody else is to do it. Other work starts
    /// again.
    pub fn follow(&self, draft: StepDraft) -> Self {
        if self.draft == draft {
            self.clone()
        } else if self.goes_on_with(&draft) {
            let mut step = Self {
                draft,
                agent: None,
                is_users_choice: false,
                ..self.clone()
            };
            if let StepState::Failed { .. } = step.state {
                step.begin_again();
            }
            step
        } else {
            self.anew(draft)
        }
    }

    /// Whether what is there is of use for `draft`.
    pub fn goes_on_with(&self, draft: &StepDraft) -> bool {
        let by_another = StepDraft {
            who: draft.who.clone(),
            ..self.draft.clone()
        };
        self.draft == *draft || (self.state.can_change_hands() && by_another == *draft)
    }

    /// Work goes on after it has failed.
    pub fn begin_again(&mut self) {
        self.returned = 0;
        let writes = matches!(self.draft.kind, StepKind::Write { .. });
        self.state = match writes && self.folder.is_none() {
            true => StepState::Waiting,
            false => StepState::Working,
        };
    }

    /// To be done from the start, as `draft` says now.
    pub fn anew(&self, draft: StepDraft) -> Self {
        Self {
            is_users_choice: self.is_users_choice && self.draft.who == draft.who,
            why_later: self.why_later.clone(),
            ..Self::new(draft)
        }
    }
}

impl Plan {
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

/// From the project manager, or from an agent that is not part of a plan.
/// Returns at once, with the plan `Proposed`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposePlan {
    pub title: String,
    #[serde(default)]
    pub why_team: String,
    pub branches: Vec<BranchDraft>,
}

/// From whoever proposed a plan that runs now: the plan as it should be. It
/// waits for the user in [`Plan::change`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangePlan {
    pub id: PlanId,
    pub why: String,
    pub branches: Vec<BranchDraft>,
}

/// From a branch manager, about its own branch: all steps as they should be.
/// Needs no approval, as the user approved the branch with its limit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeBranch {
    pub steps: Vec<StepDraft>,
    /// What is new or different and why, for the user. Not for the first plan.
    #[serde(default)]
    pub why: String,
}

/// Only for the editor: somebody else for a step or a branch of a running plan, which
/// did not begin yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChooseAgent {
    pub plan: PlanId,
    pub chosen: ChosenAgent,
}

/// Only for the editor: a plan is the user's to decide about. If a change to it
/// waits, this is about the change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecidePlan {
    pub id: PlanId,
    pub decision: Decision,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum Decision {
    Approve {
        /// Whoever the user gave a branch or a step to, if not as proposed.
        #[serde(default)]
        choices: Vec<ChosenAgent>,
        /// Other limits than proposed.
        #[serde(default)]
        limits: BTreeMap<BranchId, u32>,
    },
    AskForChanges {
        note: String,
    },
    /// Drops the change, or stops the plan with everybody who works on it. What
    /// they made stays in the branches.
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChosenAgent {
    pub branch: BranchId,
    /// The manager of the branch if unset.
    #[serde(default)]
    pub step: Option<StepId>,
    pub who: AgentChoice,
}

/// Only for the editor, except that the project manager may send a branch back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecideBranch {
    pub plan: PlanId,
    pub branch: BranchId,
    pub decision: BranchDecision,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum BranchDecision {
    /// Into [`BranchPlace::into`], in the project's own folder, once the checks of its
    /// steps pass on what that results in. Its folder and its git branch are gone
    /// afterwards. [`Branch::merging`] says how it goes.
    Merge,
    /// The same without these checks, also while they run.
    MergeUnchecked,
    /// Ends the checks of a merge, and merges nothing.
    StopMerge,
    /// To `origin`: to its pull request if it started from one, otherwise as a
    /// new git branch.
    Push,
    /// Back to its manager with what to change, or to who wrote last in it.
    SendBack { note: String },
    /// The user has read what a branch found out that changes nothing. Its folder goes.
    Close,
    /// Stops everybody who works on it. Its folder goes, its git branch stays.
    Drop,
}

/// Only for the editor, except that the manager of the branch may send a step
/// back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecideStep {
    pub plan: PlanId,
    pub branch: BranchId,
    pub step: StepId,
    pub decision: StepDecision,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum StepDecision {
    /// It is good as it is, whatever the check or a review says.
    Accept,
    /// It has to be done again, with what to change.
    SendBack { note: String },
}

/// From a branch manager or an employee: its work is done. A branch manager can
/// only say so when all steps of its branch are done.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finish {
    /// The complete answer. Others see nothing else.
    pub answer: String,
    /// Only for a step that [judges](StepKind::judges), and always for one. What a runner
    /// tried is good if it is so, and has no verdict if that did not become clear.
    #[serde(default)]
    pub verdict: Option<Verdict>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Good,
    NeedsChanges,
}

/// From an employee to the manager of its branch, or from a branch manager to
/// whoever made the plan. The answer comes as a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskManager {
    pub question: String,
}

/// From a manager to somebody who works for it: the id of a branch from the
/// project manager, the id of a step from a branch manager.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tell {
    pub to: String,
    pub message: String,
}

/// From a saved agent: something to know later as well.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remember {
    /// Empty if one is only taken back.
    pub fact: String,
    /// A fact, or a part of it, that is not true any more.
    #[serde(default)]
    pub instead_of: Option<String>,
    #[serde(default)]
    pub about: About,
}

/// Who has to know a fact, and with that for how long it is kept.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum About {
    /// Everybody who works in the project, from now on.
    #[default]
    Project,
    /// Everybody on the branch of the agent, until it is merged.
    Branch,
    /// Only the agent itself, whatever it does in the project.
    Yourself,
}

#[cfg(test)]
mod tests {
    use crate::{AgentStatus, Need};

    use super::*;

    fn saved(name: &str) -> AgentChoice {
        AgentChoice::saved(name)
    }

    fn step(id: &str, task: &str) -> StepDraft {
        StepDraft {
            id: StepId(id.into()),
            title: id.into(),
            task: task.into(),
            who: saved("writer"),
            kind: StepKind::Write { check: None },
            after: vec![],
        }
    }

    fn branch(id: &str, steps: Vec<StepDraft>) -> BranchDraft {
        BranchDraft {
            id: BranchId(id.into()),
            title: id.into(),
            goal: "Make it work".into(),
            staffing: None,
            manager: Some(saved("lead")),
            steps,
            after: vec![],
            from: Base::Project,
            limit: default_limit(),
        }
    }

    fn plan(branches: Vec<Branch>) -> Plan {
        Plan {
            state: PlanState::Running,
            ..Plan::new(
                PlanId(1),
                "p".into(),
                "Everything".into(),
                Party {
                    address: None,
                    name: "manager".into(),
                },
                0,
                branches,
            )
        }
    }

    fn done() -> StepState {
        StepState::done("ok")
    }

    #[test]
    fn a_branch_that_only_looks_hands_on_what_is_before_it() {
        let look = |id: &str| StepDraft {
            kind: StepKind::Read,
            ..step(id, "Look")
        };
        let after = |id: &str, steps: Vec<StepDraft>, before: &[&str]| {
            Branch::new(BranchDraft {
                after: before.iter().map(|id| BranchId((*id).into())).collect(),
                ..branch(id, steps)
            })
        };
        let plan = plan(vec![
            after("api", vec![step("code", "Write")], &[]),
            after("docs", vec![step("text", "Write")], &[]),
            after("pull-request", vec![look("read")], &[]),
            after("review", vec![look("read")], &["api", "docs"]),
            after("repair", vec![step("code", "Write")], &["pull-request"]),
            after("rest", vec![step("code", "Write")], &["review", "docs"]),
        ]);
        let builds_on = |id: &str| {
            let branch = plan.branch(&BranchId(id.into())).unwrap();
            let before = plan.builds_on(branch).into_iter();
            before.map(|it| it.id.0.as_str()).collect::<Vec<_>>()
        };
        assert_eq!(builds_on("review"), ["api", "docs"]);
        assert!(builds_on("repair").is_empty());
        assert_eq!(builds_on("rest"), ["api", "docs"], "each of them once");
    }

    #[test]
    fn what_is_said_for_an_agent_does_not_make_it_another_one() {
        let on = |model: &str, why: Option<&str>| AgentChoice::Saved {
            name: "writer".into(),
            model: Some(model.into()),
            effort: None,
            why: why.map(str::to_owned),
        };
        assert!(on("opus", Some("It is hard")).runs_like(&on("opus", None)));
        assert!(!on("opus", None).runs_like(&on("haiku", None)));
        assert!(!on("opus", None).runs_like(&saved("writer")));
    }

    #[test]
    fn a_step_reads_as_one_object() {
        let mut step = Step::new(StepDraft {
            kind: StepKind::Review {
                reviews: StepId("api".into()),
            },
            ..step("look", "Is it right?")
        });
        step.state = StepState::InReview {
            answer: "Added".into(),
        };
        let json = serde_json::to_value(&step).unwrap();
        assert_eq!(json["id"], "look");
        assert_eq!(json["does"], "review");
        assert_eq!(json["reviews"], "api");
        assert_eq!(json["who"]["name"], "writer");
        assert_eq!(json["agent"], serde_json::Value::Null);
        assert_eq!(json["state"]["step"], "in_review");
        assert_eq!(serde_json::from_value::<Step>(json).unwrap(), step);
    }

    #[test]
    fn a_change_leaves_the_same_steps_alone_and_starts_different_ones_again() {
        let mut before = Branch::new(branch(
            "pr-1",
            vec![
                step("done", "a"),
                step("same", "b"),
                step("other", "c"),
                step("gone", "d"),
            ],
        ));
        before.state = BranchState::Working;
        before.steps[0].state = done();
        before.steps[1].state = StepState::Working;
        before.steps[2].state = StepState::Working;
        let plan = plan(vec![before.clone()]);

        let mut draft = before.draft();
        draft.steps = vec![step("same", "b"), step("other", "c2"), step("new", "e")];
        let after = plan.follow(vec![draft]);

        assert_eq!(
            after[0]
                .steps
                .iter()
                .map(|step| (step.draft.id.0.as_str(), &step.state))
                .collect::<Vec<_>>(),
            [
                ("done", &done()),
                ("same", &StepState::Working),
                ("other", &StepState::Waiting),
                ("new", &StepState::Waiting),
            ]
        );
    }

    #[test]
    fn a_ready_branch_with_a_new_step_works_again() {
        let mut ready = Branch::new(branch("pr-1", vec![step("api", "a")]));
        ready.state = BranchState::ready("All there");
        ready.steps[0].state = done();
        let plan = plan(vec![ready.clone()]);

        assert_eq!(plan.follow(vec![ready.draft()]), [ready.clone()]);

        let mut more = ready.draft();
        more.steps.push(step("docs", "b"));
        assert_eq!(plan.follow(vec![more])[0].state, BranchState::Working);
    }

    #[test]
    fn a_change_from_above_keeps_what_the_manager_planned() {
        let mut led = Branch::new(branch("pr-1", vec![]));
        led.state = BranchState::Working;
        let proposed = led.draft();
        led.steps = vec![Step::new(step("api", "a")), Step::new(step("docs", "b"))];
        led.steps[0].state = StepState::Working;
        let plan = plan(vec![led.clone()]);
        assert_eq!(plan.follow(vec![proposed.clone()]), [led.clone()]);

        led.state = BranchState::ready("All there");
        for step in &mut led.steps {
            step.state = done();
        }
        let plan = self::plan(vec![led.clone()]);
        assert_eq!(plan.follow(vec![proposed.clone()])[0].state, led.state);
        let more = BranchDraft {
            goal: "Make it work on Sundays too".into(),
            ..proposed
        };
        let after = plan.follow(vec![more]);
        assert_eq!(after[0].state, BranchState::Working);
        assert_eq!(after[0].steps, led.steps);
    }

    #[test]
    fn a_branch_that_is_left_out_is_dropped_once_it_has_begun() {
        let mut begun = Branch::new(branch("pr-1", vec![step("api", "a")]));
        begun.state = BranchState::Working;
        let waiting = Branch::new(branch("pr-2", vec![step("api", "a")]));
        let mut merged = Branch::new(branch("pr-3", vec![step("api", "a")]));
        merged.state = BranchState::Merged {
            summary: String::new(),
            commit: None,
        };
        let plan = plan(vec![begun, waiting, merged]);

        let after = plan.follow(vec![branch("pr-4", vec![step("api", "a")])]);
        assert_eq!(
            after
                .iter()
                .map(|branch| (branch.id.0.as_str(), &branch.state))
                .collect::<Vec<_>>(),
            [
                ("pr-1", &BranchState::Dropped),
                ("pr-4", &BranchState::Waiting),
                (
                    "pr-3",
                    &BranchState::Merged {
                        summary: String::new(),
                        commit: None,
                    }
                ),
            ]
        );
    }

    #[test]
    fn a_branch_shows_what_is_most_urgent_in_it() {
        let mut branch = Branch::new(branch("pr-1", vec![step("api", "a"), step("docs", "b")]));
        branch.manager = None;
        branch.state = BranchState::Working;
        branch.steps[0].state = StepState::Failed {
            reason: "no".into(),
        };
        let seated = |status, branch: &str| Agent {
            address: "t1".into(),
            name: "pr-1-docs".into(),
            status,
            seat: Some(Seat::Employee {
                plan: PlanId(1),
                branch: BranchId(branch.into()),
                step: StepId("docs".into()),
            }),
            ..Agent::default()
        };
        let asks = AgentStatus::NeedsUser(Need::Screen);

        assert_eq!(branch.standing(PlanId(1), &[]), Standing::Failed);
        assert_eq!(
            branch.standing(PlanId(1), &[seated(asks.clone(), "pr-1")]),
            Standing::NeedsYou
        );
        for elsewhere in [
            branch.standing(PlanId(1), &[seated(asks.clone(), "pr-2")]),
            branch.standing(PlanId(2), &[seated(asks, "pr-1")]),
        ] {
            assert_eq!(elsewhere, Standing::Failed);
        }
        branch.manager = Some(BranchManager {
            choice: saved("lead"),
            agent: None,
        });
        assert_eq!(branch.standing(PlanId(1), &[]), Standing::Working);

        let at_limit = seated(AgentStatus::AtLimit, "pr-1");
        let works = seated(AgentStatus::Working, "pr-1");
        let agents = [at_limit, works];
        assert_eq!(branch.standing(PlanId(1), &agents), Standing::Working);
        assert_eq!(branch.standing(PlanId(1), &agents[..1]), Standing::Waiting);
    }
}
