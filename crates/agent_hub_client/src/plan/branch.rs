//! A branch of a plan: what is proposed, how far it is, and where its work is.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::*;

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    /// Identifies the version the user made a decision about.
    #[serde(default)]
    pub revision: u64,
    /// Absent also for a wait that began before dates were recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_since_ms: Option<u64>,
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
    /// The last look at each hand-in, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screens: Vec<BranchScreen>,
    pub after: Vec<BranchId>,
    pub from: Base,
    pub limit: u32,
    pub state: BranchState,
    /// From when it is started until it is merged or dropped.
    pub place: Option<BranchPlace>,
}

/// A writer's accepted work or the copy tried by a tester. The file holds a [`TerminalScreen`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchScreen {
    pub step: StepId,
    /// A correction can go to somebody else without changing the earlier hand-ins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub who: Option<String>,
    pub commit: Option<String>,
    pub done_ms: u64,
    pub file: PathBuf,
    #[serde(
        default,
        alias = "outdated",
        deserialize_with = "ScreenChanges::read",
        skip_serializing_if = "ScreenChanges::is_empty"
    )]
    pub changes: ScreenChanges,
    #[serde(default)]
    pub joined: bool,
}

impl BranchScreen {
    pub fn outdated(&self) -> bool {
        self.joined || self.commit.is_none() || !self.changes.is_empty()
    }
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
        /// The branch commit tried with it. Older plans only recorded the destination.
        #[serde(default)]
        work: Option<String>,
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
        /// The folder goes away after a merge. Older plans didn't keep the destination.
        #[serde(default)]
        into: Option<String>,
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

impl Branch {
    /// Not started yet.
    pub fn new(draft: BranchDraft) -> Self {
        Self {
            revision: 0,
            waiting_since_ms: None,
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
            screens: Vec::new(),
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

    /// As it is once it follows `draft`.
    pub(super) fn follow(&self, draft: BranchDraft) -> Self {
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
            revision: self.revision,
            waiting_since_ms: self.waiting_since_ms,
            notes: self.notes.clone(),
            manager: draft.manager.map(|choice| match &self.manager {
                Some(manager) if manager.choice == choice => manager.clone(),
                _ => BranchManager {
                    choice,
                    agent: None,
                },
            }),
            screens: self.screens_for(&steps),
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

    /// A later hand-in can have no screen of its own.
    pub fn current_screen(&self) -> Option<&BranchScreen> {
        let latest = self.screens.iter().max_by_key(|screen| screen.done_ms)?;
        (!latest.outdated() && !self.changed_since(latest)).then_some(latest)
    }

    pub fn changed_since(&self, screen: &BranchScreen) -> bool {
        self.steps
            .iter()
            .flat_map(|step| &step.attempts)
            .any(|attempt| attempt.commit.is_some() && attempt.done_ms > screen.done_ms)
    }

    /// A new task may reuse the id of a step that was taken out.
    pub fn screens_for(&self, steps: &[Step]) -> Vec<BranchScreen> {
        self.screens
            .iter()
            .filter(|screen| {
                let Some(old) = self.step(&screen.step) else {
                    return false;
                };
                steps
                    .iter()
                    .any(|step| step.draft.id == screen.step && old.goes_on_with(&step.draft))
            })
            .cloned()
            .collect()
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
