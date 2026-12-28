//! An agent, as everybody sees it.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::Seat;

/// The label of a terminal with what the user calls the chat in it.
pub const NAME_LABEL: &str = "intendo.name";

/// The label of a terminal with the folder of the project that its chat belongs to, if it
/// is not the one that it runs in.
pub const PROJECT_LABEL: &str = "intendo.project";

/// One side of a request, as it was then. Its program may be gone since.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Party {
    /// Its Herdr address, such as `t7`. `None` for an assistant outside Herdr
    /// and for an agent that is still being started.
    pub address: Option<String>,
    pub name: String,
}

impl Party {
    pub fn is(&self, other: &Party) -> bool {
        match (&self.address, &other.address) {
            (Some(address), Some(other)) => address == other,
            (None, None) => self.name == other.name,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Working,
    NeedsUser(Need),
    Idle,
    /// The user's subscription is used up. It goes on by itself when that is new again.
    AtLimit,
    Error,
    /// Its program does not report what it is doing.
    #[default]
    Unknown,
}

impl AgentStatus {
    /// Whether it goes on only when the user does something.
    pub fn needs_user(&self) -> bool {
        matches!(self, Self::NeedsUser(_) | Self::Error)
    }
}

/// What an agent needs the user for.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "need", rename_all = "snake_case")]
pub enum Need {
    /// It asks something on its screen, which can only be answered there.
    Screen,
    /// The CLI reports a model limit but gives the hub no time to resume.
    ModelLimit,
    /// It wants to be allowed something. The user can answer from anywhere.
    Permission(Permission),
    /// It asked a question, and there is nobody above it but the user.
    Answer { question: String },
    /// It stopped without handing in its work.
    Unfinished,
    /// It does not get ready. Most likely it asks something first, such as
    /// whether to trust its folder.
    Start,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Permission {
    pub id: u64,
    /// The tool it wants to use, in the words of its CLI.
    pub tool: String,
    /// What it wants to do with it, such as the command.
    pub detail: String,
}

/// Herdr can give the address to another terminal after a restart.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TerminalId {
    pub address: String,
    #[serde(rename = "made_ms")]
    pub created_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Agent {
    #[serde(default)]
    pub created_ms: u64,
    pub address: String,
    pub name: String,
    /// The saved agent it was started from.
    pub saved_as: Option<String>,
    /// Which known command line agent it runs, such as `claude`.
    pub cli: Option<String>,
    pub purpose: Option<String>,
    pub status: AgentStatus,
    /// When this particular need began, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_user_since_ms: Option<u64>,
    pub parent: Option<String>,
    pub directory: PathBuf,
    /// Whether it can answer with the reply tool.
    pub has_tools: bool,
    /// The address of the agent that has to be done before this one begins.
    pub waits_for: Option<String>,
    /// Its place in the tree. `None` for an agent of the user's own.
    #[serde(default)]
    pub seat: Option<Seat>,
    /// Whether the user took it into this project from another folder.
    #[serde(default)]
    pub is_elsewhere: bool,
}

/// An agent that can be started by name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SavedAgent {
    pub name: String,
    /// `None` if it runs a command of the user's own. It can't be part of a plan
    /// then, as nothing is known about how to set it up.
    pub cli: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    pub purpose: Option<String>,
    pub for_all_projects: bool,
}
