//! What `intendo-agents status --json` says about the CLIs of the user.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    Connected,
    NotConnected,
    /// To another copy of Intendo, or to something else with this name.
    OtherPath,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    /// The id of its [`AgentCli`](crate::AgentCli).
    pub id: String,
    pub name: String,
    #[serde(rename = "status")]
    pub state: ConnectionState,
    /// The settings of the user that connecting adds one entry to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    /// Why it can't be connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_path: Option<String>,
    #[serde(default)]
    pub replies_allowed: bool,
}
