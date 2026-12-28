//! What is kept of a plan for whoever asks about it when everybody who worked on it is gone:
//! what the user said and decided, and which check passed on which commit.
//!
//! Only what the user typed in Intendo counts as said by the user. What they typed in a chat is
//! only known as the agent quotes it, and says so. How an agent understood it is in the plan and
//! in the answers, and is never written down here as if it were the same.

use agent_hub_client::{BranchId, Comment, Decision, StepId};
use serde::{Deserialize, Serialize};

use super::records::{BranchRecord, SavedPlan};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Moment {
    pub(super) at_ms: u64,
    /// None for what concerns the whole plan.
    pub(super) branch: Option<BranchId>,
    /// None for what concerns the whole branch.
    pub(super) step: Option<StepId>,
    #[serde(flatten)]
    pub(super) what: What,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "what", rename_all = "snake_case")]
pub(super) enum What {
    /// By the user, word for word.
    Said {
        text: String,
        /// The lines or the screen that it is about.
        about: Option<String>,
    },
    /// By the user in a chat, as whoever planned it quotes them.
    Quoted {
        text: String,
    },
    /// The plan, or a change to it.
    Approved,
    /// Only a change to the plan, which went on as it was.
    ChangeDiscarded,
    /// The plan was cancelled.
    Stopped,
    /// The user took the work of a step as it was.
    Accepted,
    /// A branch that changed nothing was read.
    Closed,
    Dropped,
    Merged {
        /// None if all of it was in the project before.
        commit: Option<String>,
        /// Whether the checks of the branch passed on exactly what this resulted in.
        is_checked: bool,
    },
    /// The step is another one under the same id now, or is gone. What was said about it
    /// before is not about the new one.
    Replaced,
    /// This command ended without an error on exactly the files of this commit.
    Passed {
        check: String,
        commit: String,
    },
}

/// Enough for what the user wants, and not for a file that they pasted with it.
const QUOTE_LENGTH: usize = 2_000;

impl What {
    pub(super) fn quoted(text: &str) -> Option<Self> {
        let text = util::truncate_and_trailoff(text.trim(), QUOTE_LENGTH);
        (!text.is_empty()).then_some(Self::Quoted { text })
    }

    pub(super) fn said(text: &str) -> Self {
        Self::Said {
            text: text.trim().to_owned(),
            about: None,
        }
    }

    pub(super) fn comment(comment: &Comment) -> Self {
        Self::Said {
            text: comment.text.trim().to_owned(),
            about: Some(comment.about.place()),
        }
    }

    pub(super) fn decided(decision: &Decision, is_change: bool) -> Self {
        match decision {
            Decision::Approve { .. } => Self::Approved,
            Decision::AskForChanges { note } => Self::said(note),
            Decision::Cancel if is_change => Self::ChangeDiscarded,
            Decision::Cancel | Decision::Stop => Self::Stopped,
        }
    }
}

impl SavedPlan {
    pub(super) fn passed(&self, record: &BranchRecord) -> Option<(&str, &str)> {
        match &self.past.get(record.passed_at?)?.what {
            What::Passed { check, commit } => Some((check, commit)),
            _ => None,
        }
    }

    pub(super) fn keep(
        &mut self,
        at_ms: u64,
        branch: Option<&BranchId>,
        step: Option<&StepId>,
        what: What,
    ) {
        self.past.push(Moment {
            at_ms,
            branch: branch.cloned(),
            step: step.cloned(),
            what,
        });
    }
}
