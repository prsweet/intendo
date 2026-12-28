//! What the rules ask to be done outside, and how it went.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use agent_hub_client::{
    Base, BranchPlace, MessageId, Permitted, Plan, Pushed, RequestId, StartedAgent,
};
use agent_launch::AgentCli;
use agent_worktrees::{BroughtIn, Changed, StepPlace, WorkCopy};

use super::merging::StepCheck;
use super::{Launch, SavedHub, SavedMessage, SavedPlan, SavedRequest, SeatStart, Ticket};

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
        /// That of a step before it, which nobody needs any more. It becomes the folder
        /// of this one, with all that was built there.
        goes_on_in: Option<StepPlace>,
    },
    /// Puts a copy of the work that a step judges beside the branch, or what is new into
    /// the one that is there.
    Copy {
        branch: BranchPlace,
        id: String,
        /// The folder of what is judged: that of a step, or of the branch itself.
        work: PathBuf,
        /// The commit that is in the copy, if there is one.
        before: Option<String>,
    },
    /// Puts a copy of the project as it is now into a folder of its own.
    CopyProject {
        /// Of the folder around it, among those of the branches.
        folder_name: String,
        id: String,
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
        /// The check that passed on the branch by itself, and the last commit it had then.
        passed: Option<(String, String)>,
    },
    Merge {
        branch: BranchPlace,
        message: String,
        /// The destination and branch commits that passed together.
        checked: Option<(String, String)>,
    },
    Push {
        branch: BranchPlace,
        from: Base,
    },
    RemoveStep {
        branch: BranchPlace,
        step: StepPlace,
    },
    /// With whatever was done in it.
    RemoveCopy {
        folder: PathBuf,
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
    Copied {
        copy: WorkCopy,
        /// All that is new in the work.
        changed: Vec<Changed>,
        /// What is new since the commit that was there before, if one was.
        since: Vec<Changed>,
    },
    Committed,
    BroughtIn(BroughtIn),
    Passed,
    Accepted {
        /// The one in the branch, if the step changed anything.
        commit: Option<String>,
        /// A screen can still refer to the existing revision if nothing was written.
        unchanged: Option<String>,
        /// By this step.
        changed: Vec<Changed>,
        /// By everybody, as the branch is now.
        in_branch: Vec<Changed>,
        /// See [`BranchPlace::started_from`].
        started_from: String,
    },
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
    /// One of the two branches has news since the checks ran.
    Moved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trial {
    NothingNew,
    Passed { onto: String, work: String },
    Failed { check: StepCheck, printed: String },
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
    SaveMessage(SavedMessage),
    ForgetMessage(MessageId),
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
    /// Reads it too, after its CLI said what is left of the user's limits.
    LookWhyStopped {
        address: String,
        cli: Option<String>,
    },
    /// Find out what an agent has used since then.
    ReadUse {
        start: SeatStart,
        since_ms: u64,
    },
    End(String),
    /// An empty one is taken away.
    Label {
        address: String,
        labels: BTreeMap<String, String>,
    },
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
    /// The CLI offers to switch models or wait for a new allowance.
    ModelLimit,
    /// Nothing was typed and nothing ever will be.
    Refused(String),
    /// The connection broke, so nobody knows.
    Unknown,
}
