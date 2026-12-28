//! A step of a branch, which one agent does.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::*;

/// An existing answer or a question approved with this step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Advice {
    Answer(crate::RequestId),
    Ask {
        chat: crate::TerminalId,
        name: String,
        question: String,
    },
}

impl Advice {
    pub fn request(&self, asked: Option<crate::RequestId>) -> Option<crate::RequestId> {
        match self {
            Self::Answer(id) => Some(*id),
            Self::Ask { .. } => asked,
        }
    }

    /// The name is only what the user sees, and the chat can get another one.
    pub fn asks_the_same(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Ask { chat, question, .. },
                Self::Ask {
                    chat: other_chat,
                    question: other_question,
                    ..
                },
            ) => chat == other_chat && question == other_question,
            (one, other) => one == other,
        }
    }
}

/// Only in the editor's view. The answer itself is kept with the request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdviceStatus {
    Waiting,
    Answered(crate::RequestId),
}

/// What a manager proposes for one step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepDraft {
    pub id: StepId,
    /// A few words, for the chart.
    pub title: String,
    /// What the employee has to do.
    pub task: String,
    /// Shown to the user before approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advice: Option<Advice>,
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
    /// Every time that its work went into the branch, the first one first.
    #[serde(
        default,
        alias = "commit",
        deserialize_with = "super::attempt::attempts_or_commit"
    )]
    pub attempts: Vec<Attempt>,
    /// From the plan's history, only in the editor's view of an open branch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sent_comments: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advice_status: Option<AdviceStatus>,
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

impl Step {
    /// Not started yet.
    pub fn new(draft: StepDraft) -> Self {
        Self {
            draft,
            state: StepState::Waiting,
            agent: None,
            folder: None,
            returned: 0,
            attempts: Vec::new(),
            sent_comments: Vec::new(),
            advice_status: None,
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

    /// Whether it is still the same step, or another one under its id. A task is often written
    /// anew because of what the user said about the step, and keeps its title.
    pub fn is_still(&self, draft: &StepDraft) -> bool {
        self.draft.title == draft.title || self.draft.task == draft.task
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
