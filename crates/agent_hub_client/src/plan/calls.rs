//! What agents and the user ask of the hub about a plan.

use serde::{Deserialize, Serialize};

use super::*;

pub const STALE: &str = "This was changed meanwhile. Have a look at it again.";

/// From the project manager, or from an agent that is not part of a plan.
/// Returns at once, with the plan `Proposed`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposePlan {
    pub title: String,
    /// What the user wrote that led to this, as the caller quotes it.
    #[serde(default)]
    pub asked: String,
    #[serde(default)]
    pub why_team: String,
    pub branches: Vec<BranchDraft>,
}

/// From whoever proposed a plan that runs now: the plan as it should be. It
/// waits for the user in [`Plan::change`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangePlan {
    pub id: PlanId,
    /// As in [`ProposePlan`]. Empty if the user did not ask for the change.
    #[serde(default)]
    pub asked: String,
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
    pub revision: u64,
    pub plan: PlanId,
    pub chosen: ChosenAgent,
}

/// What the user had before them. Another one may have taken its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Proposed {
    Plan,
    Change { number: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecidePlan {
    pub about: Proposed,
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
    /// Declines the proposal.
    Cancel,
    /// Stops work on a running plan.
    Stop,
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
    pub revision: u64,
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
    pub revision: u64,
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
    /// Added by the tool server, never an argument of the model's tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<TerminalScreen>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenChanges {
    pub paths: Vec<String>,
    pub total: usize,
    #[serde(default)]
    pub unknown: bool,
}

impl ScreenChanges {
    pub const LIMIT: usize = 5;

    pub fn is_empty(&self) -> bool {
        self.total == 0 && !self.unknown
    }

    pub fn names(&self) -> Option<String> {
        if self.paths.is_empty() {
            return None;
        }
        let mut names = self.paths.join(", ");
        if names.chars().any(char::is_control) {
            names = names.escape_debug().to_string();
        }
        if self.total > self.paths.len() {
            names.push_str(&format!(" ({} files total)", self.total));
        }
        Some(names)
    }

    pub(super) fn read<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Earlier(bool),
            Now(ScreenChanges),
        }
        Ok(match Saved::deserialize(input)? {
            Saved::Earlier(unknown) => Self {
                unknown,
                ..Self::default()
            },
            Saved::Now(changes) => changes,
        })
    }
}

/// The visible grid at the last look, without terminal history or input.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalScreen {
    pub command: String,
    pub columns: u16,
    pub rows: u16,
    pub ansi: String,
    #[serde(
        default,
        alias = "outdated",
        deserialize_with = "ScreenChanges::read",
        skip_serializing_if = "ScreenChanges::is_empty"
    )]
    pub changes: ScreenChanges,
}

impl TerminalScreen {
    pub const MAX_BYTES: usize = 64 * 1024;

    pub fn fits(&self) -> bool {
        (2..=500).contains(&self.columns)
            && (1..=200).contains(&self.rows)
            && self.changes.paths.len() <= ScreenChanges::LIMIT
            && !self.ansi.is_empty()
            && self.ansi.len() + self.command.len() <= Self::MAX_BYTES
            && serde_json::to_vec(self).is_ok_and(|bytes| bytes.len() <= Self::MAX_BYTES)
    }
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
    /// What the user said, if it holds because they decided it.
    #[serde(default)]
    pub users_words: String,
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
mod screen_tests {
    use super::*;

    #[test]
    fn both_versions_can_read_the_other_tools_finish() {
        #[derive(Deserialize)]
        struct Before {
            answer: String,
            verdict: Option<Verdict>,
        }
        let mut finish: Finish = serde_json::from_str(r#"{"answer":"done"}"#).unwrap();
        assert!(finish.screen.is_none());
        assert!(
            serde_json::to_value(&finish)
                .unwrap()
                .get("screen")
                .is_none()
        );
        finish.screen = Some(TerminalScreen {
            command: "demo".into(),
            columns: 80,
            rows: 18,
            ansi: "Here".into(),
            changes: Default::default(),
        });
        let before: Before = serde_json::from_value(serde_json::to_value(finish).unwrap()).unwrap();
        assert_eq!(before.answer, "done");
        assert_eq!(before.verdict, None);
    }

    #[test]
    fn old_screens_without_paths_keep_their_warning() {
        for old in [true, false] {
            let screen: TerminalScreen = serde_json::from_value(serde_json::json!({
                "command":"demo", "columns":80, "rows":20, "ansi":"Hi", "outdated":old
            }))
            .unwrap();
            assert_eq!(screen.changes.unknown, old);
            assert!(screen.changes.names().is_none());
            let saved: BranchScreen = serde_json::from_value(serde_json::json!({
                "step":"demo","commit":"abc","done_ms":12,"file":"a","outdated":old
            }))
            .unwrap();
            assert_eq!(saved.outdated(), old);
            assert!(!saved.joined);
        }
    }

    #[test]
    fn the_screen_limit_includes_escaped_bytes_and_the_command() {
        let mut screen = TerminalScreen {
            command: "show".into(),
            columns: 80,
            rows: 18,
            ansi: "x".into(),
            changes: Default::default(),
        };
        assert!(screen.fits());
        screen.ansi = "\x1b[0m".repeat(8000);
        assert!(!screen.fits());
        screen.ansi = "x".into();
        screen.command = "x".repeat(TerminalScreen::MAX_BYTES);
        assert!(!screen.fits());
    }
}
