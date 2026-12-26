//! How much of what an agent uses goes to the rules of the project.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::tokens_in_words;

/// Above this, they are more than half of what a small step uses.
const HEAVY_TOKENS: u64 = 8_000;

/// The heaviest file with rules for agents that a project has, such as `CLAUDE.md`. A CLI
/// that reads it gives all of it to each of its agents, whatever the task is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    /// Relative to the top of the project.
    pub file: PathBuf,
    /// About, with the files that it includes.
    pub tokens: u64,
}

impl Rules {
    pub fn are_heavy(&self) -> bool {
        self.tokens >= HEAVY_TOKENS
    }

    /// What one agent uses for them: they are kept once, and read again for a tenth with
    /// each of its eight requests or so.
    pub fn used_by_an_agent(&self) -> u64 {
        self.tokens * 2
    }

    pub fn in_words(&self) -> String {
        format!(
            "{} is about {} tokens, which every agent that reads it carries through all its work.",
            self.file.display(),
            tokens_in_words(self.tokens)
        )
    }
}
