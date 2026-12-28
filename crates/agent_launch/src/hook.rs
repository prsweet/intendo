//! What a CLI asks before it uses a tool, and the answer in its own words. The
//! CLI runs our program for that, with the question on stdin and the answer on
//! stdout. Some also say this way what the chat in it answers.

use agent_hub_client::{ReportTurn, Role};
use anyhow::{Context as _, Result};

use crate::AgentCli;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hook {
    /// Clear from the role alone. This goes to stdout.
    Decided(String),
    /// The CLI would stop to ask the user now.
    AsksUser {
        /// The tool it wants to use, in the words of the CLI.
        tool: String,
        /// What it wants to do with it, such as the command.
        detail: String,
    },
    /// It asks nothing.
    Turn(ReportTurn),
}

impl Hook {
    /// Neither a question nor of use to anybody.
    pub(crate) fn nothing() -> Self {
        Self::Decided(String::new())
    }
}

pub fn read_hook(cli: &AgentCli, role: Option<Role>, question: &str) -> Result<Hook> {
    cli.recipe
        .read_hook(role, question)
        .with_context(|| format!("reading what {} asks", cli.name))
}

/// What goes to stdout once the user decided. `None` if they did not: the CLI then
/// asks by itself.
pub fn answer_hook(cli: &AgentCli, allowed: Option<bool>) -> Result<String> {
    cli.recipe
        .answer_hook(allowed)
        .with_context(|| format!("answering {}", cli.name))
}
