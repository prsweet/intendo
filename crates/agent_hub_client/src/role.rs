//! What an agent is started for, and what it is told about that. Its tools are in
//! [`Tool`](crate::Tool).

use serde::{Deserialize, Serialize};
use strum::{EnumString, IntoStaticStr, VariantArray};

/// What our tools are called in every CLI, whether Intendo passes them for one
/// session or the user has connected the CLI for good. With one name there is
/// never a second copy of them.
pub const TOOL_SERVER: &str = "intendo";

/// Tells the tools of an agent what it was started for, as [`Role::id`]. An agent
/// without it is the user's own and not a saved one.
pub const ROLE_VARIABLE: &str = "INTENDO_AGENTS_ROLE";
/// Tells our tools that Intendo started this chat of the user's own, with tools for it alone.
/// They serve no other chat, so they are in the terminal that they say.
pub const OWN_TOOLS_VARIABLE: &str = "INTENDO_AGENTS_OWN_TOOLS";
/// Tells our tools that they run inside the lock of an agent. A hub that they started
/// would be held to the same.
pub const LOCK_VARIABLE: &str = "INTENDO_AGENTS_LOCKED";
/// A CLI can start its tools in a different folder from the one it works in.
pub const FOLDER_VARIABLE: &str = "INTENDO_AGENTS_FOLDER";
/// Tells our tools the folder of the agent's start, where they note which
/// conversation calls them. Only for a CLI that tells them, and nobody else.
pub const SESSION_VARIABLE: &str = "INTENDO_AGENTS_SESSION";
/// Set to 1 to try the manager window that the app does not use.
pub const MANAGER_WINDOW_VARIABLE: &str = "INTENDO_MANAGER_WINDOW";

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum Role {
    /// Plans everything in a project.
    ProjectManager,
    /// Plans one branch.
    BranchManager,
    /// Changes files, in a folder of its own.
    Writer,
    /// Judges the work of a writer.
    Reviewer,
    /// Uses what is in a branch as its user would.
    Tester,
    /// Finds out for the project manager whether something is so in the project.
    Runner,
    /// Reads a branch and answers.
    Reader,
    /// A saved agent that the user works with directly, outside of any plan.
    Solo,
}

impl Role {
    pub const ALL: &[Self] = Self::VARIANTS;

    pub fn id(self) -> &'static str {
        self.into()
    }

    pub fn from_id(id: &str) -> Option<Self> {
        id.parse().ok()
    }

    /// In the folder that it is in.
    pub fn may_change_files(self) -> bool {
        self.has_a_copy() || matches!(self, Self::Writer | Self::Solo)
    }

    /// Whether its folder is a copy that is thrown away afterwards. It can run and try
    /// everything there, and nobody gets what it changes.
    pub fn has_a_copy(self) -> bool {
        self.judges() || self == Self::Runner
    }

    /// Whether it says if the work of others is good.
    pub fn judges(self) -> bool {
        matches!(self, Self::Reviewer | Self::Tester)
    }

    /// Whether somebody leads it, up to the user who approved the plan. Such an agent
    /// has our tools and none that the user has set up for their own agents.
    pub fn is_in_a_plan(self) -> bool {
        self != Self::Solo
    }

    /// Whether its folder is made for its work, and gone again soon.
    pub fn has_its_own_folder(self) -> bool {
        !matches!(self, Self::ProjectManager | Self::Solo)
    }

    /// Whether it works on one branch, which has notes of its own.
    pub fn is_on_a_branch(self) -> bool {
        self.has_its_own_folder() && self != Self::Runner
    }

    /// Whether it plans the work of others and does none itself.
    pub fn is_manager(self) -> bool {
        matches!(self, Self::ProjectManager | Self::BranchManager)
    }

    /// The rules of the role, for its standing instructions.
    pub fn instructions(self) -> &'static str {
        match self {
            Self::ProjectManager => include_str!("roles/project-manager.md"),
            Self::BranchManager => include_str!("roles/branch-manager.md"),
            Self::Writer => include_str!("roles/writer.md"),
            Self::Reviewer => include_str!("roles/reviewer.md"),
            Self::Tester => include_str!("roles/tester.md"),
            Self::Runner => include_str!("roles/runner.md"),
            Self::Reader => include_str!("roles/reader.md"),
            Self::Solo => include_str!("roles/solo.md"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_is_known_by_its_name() {
        for role in Role::ALL {
            assert_eq!(Role::from_id(role.id()), Some(*role));
            assert_eq!(serde_json::to_value(role).unwrap(), role.id());
        }
        assert_eq!(Role::from_id("boss"), None);
    }
}
