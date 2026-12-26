//! What the rules ask to be done outside, and how it went.

use std::collections::BTreeSet;
use std::path::PathBuf;

use agent_hub_client::{Base, BranchPlace, Permitted, Plan, Pushed, RequestId, StartedAgent};
use agent_launch::AgentCli;
use agent_worktrees::{BroughtIn, StepPlace};

use super::merging::StepCheck;
use super::{Launch, SavedHub, SavedPlan, SavedRequest, SeatStart, Ticket};

/// What is done outside, in a folder of a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    StartBranch {
        /// The name of its folder.
        name: String,
        from: Base,
        builds_on: Vec<BranchPlace>,
    },
    StartStep {
        branch: BranchPlace,
        id: String,
        /// Brought in as soon as the folder is there.
        bring_in: Option<String>,
    },
    Commit {
        folder: PathBuf,
        message: String,
    },
    BringIn {
        folder: PathBuf,
        git_branch: String,
    },
    Check {
        folder: PathBuf,
        command: String,
    },
    /// Brings in what is new in the branch, and puts the step into it if there was
    /// nothing.
    Accept {
        branch: BranchPlace,
        step: StepPlace,
        message: String,
    },
    /// Runs checks on what a merge would result in, in a folder that is gone again
    /// afterwards.
    TryMerge {
        branch: BranchPlace,
        checks: Vec<StepCheck>,
        /// The check that passed on what is in the branch by itself.
        passed: Option<String>,
    },
    Merge {
        branch: BranchPlace,
        message: String,
        /// Only if this is still the last commit of what it is merged into.
        onto: Option<String>,
    },
    Push {
        branch: BranchPlace,
        from: Base,
    },
    RemoveStep {
        branch: BranchPlace,
        step: StepPlace,
    },
    RemoveBranch {
        branch: BranchPlace,
    },
    /// A folder that an earlier hub was making for something that is not wanted
    /// any more. It stays if anything in it is not committed.
    RemoveAbandoned {
        /// Of the branch, among the folders of the project.
        folder_name: String,
        /// That of a step, or `branch`.
        name: String,
    },
}

/// How a [`Job`] went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Done {
    BranchStarted(BranchPlace),
    StepStarted {
        place: StepPlace,
        /// Files with both versions in them, to be sorted out.
        conflicts: Vec<PathBuf>,
    },
    Committed,
    BroughtIn(BroughtIn),
    Passed,
    /// With the commit in the branch, if it changed anything.
    Accepted(Option<String>),
    /// The branch had news. Nothing was accepted.
    Moved(BroughtIn),
    Tried(Trial),
    Merged(Merge),
    Pushed(Pushed),
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Merge {
    /// With the commit that did it, unless it was merged before.
    Done(Option<String>),
    Conflict(Vec<PathBuf>),
    /// What it is merged into has news since the checks ran.
    Moved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trial {
    Passed {
        /// The last commit of what it is merged into, unless it was merged before.
        onto: Option<String>,
    },
    Failed {
        check: StepCheck,
        printed: String,
    },
    Conflict(Vec<PathBuf>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Started(StartedAgent),
    Plan(Plan),
    Permitted(Permitted),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Save(SavedRequest),
    Forget(RequestId),
    SavePlan(SavedPlan),
    SaveHub(SavedHub),
    Send {
        address: String,
        text: String,
        /// Whether Herdr should refuse if the agent started on something else.
        only_if_idle: bool,
        /// What runs there, which says how its questions look.
        cli: Option<&'static AgentCli>,
    },
    Launch(Ticket, Launch),
    Do {
        ticket: Ticket,
        root: PathBuf,
        job: Job,
    },
    /// A call that was answered later is over.
    Answer(Ticket, Result<Answer, String>),
    ReadScreen(String),
    /// Find out what an agent has used since then.
    ReadUse {
        start: SeatStart,
        since_ms: u64,
    },
    End(String),
    /// Stop the job with this ticket, which still reports that it is over.
    Stop(Ticket),
    /// Remove the folders of starts that no agent or start uses.
    ClearSessions {
        in_use: BTreeSet<Ticket>,
    },
}

/// How sending a message went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sent {
    /// It went in during this turn.
    In { turn: u64 },
    /// Nothing was typed, but it may work later.
    NotNow,
    /// Nothing was typed, as it would have answered a question on the screen.
    Question,
    /// Nothing was typed and nothing ever will be.
    Refused(String),
    /// The connection broke, so nobody knows.
    Unknown,
}
