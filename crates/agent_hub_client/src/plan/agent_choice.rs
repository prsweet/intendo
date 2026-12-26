//! Who does something.

use serde::{Deserialize, Serialize};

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
