//! What an agent is started for, which tools it gets for that, and what it is
//! told about them.
//!
//! This is the one place that says so. The hub checks every call against it, the
//! tool server offers what is listed here, and each command line agent is started
//! with permission for exactly these tools.

use serde::{Deserialize, Serialize};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    /// What the hub keeps for the caller. The one way to get it back in every CLI,
    /// whatever became of the conversation.
    MyWork,
    LeadProject,
    History,
    ListAgents,
    ProposePlan,
    ChangePlan,
    CheckPlan,
    TryOut,
    PlanBranch,
    CheckBranch,
    SendBack,
    Tell,
    TellUser,
    AskManager,
    Look,
    Finish,
    Remember,
    AskAgent,
    CheckRequest,
    Reply,
    StartAgent,
    StopAgent,
}

/// For an agent of the user's own that is not a saved one.
pub const OWN_TOOLS: &[Tool] = &[
    Tool::MyWork,
    Tool::Remember,
    Tool::LeadProject,
    Tool::History,
    Tool::ListAgents,
    Tool::AskAgent,
    Tool::CheckRequest,
    Tool::Reply,
    Tool::StartAgent,
    Tool::StopAgent,
    Tool::ProposePlan,
    Tool::ChangePlan,
    Tool::CheckPlan,
];

/// An existing chat can still answer requests it took before it began to lead.
pub fn adopted_tools() -> &'static [Tool] {
    static TOOLS: std::sync::LazyLock<Vec<Tool>> = std::sync::LazyLock::new(|| {
        let manager = Role::ProjectManager.tools();
        let extra = OWN_TOOLS
            .iter()
            .filter(|tool| **tool != Tool::LeadProject && !manager.contains(tool));
        manager.iter().chain(extra).copied().collect()
    });
    &TOOLS
}

impl Role {
    pub const ALL: [Self; 8] = [
        Self::ProjectManager,
        Self::BranchManager,
        Self::Writer,
        Self::Reviewer,
        Self::Tester,
        Self::Runner,
        Self::Reader,
        Self::Solo,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::ProjectManager => "project-manager",
            Self::BranchManager => "branch-manager",
            Self::Writer => "writer",
            Self::Reviewer => "reviewer",
            Self::Tester => "tester",
            Self::Runner => "runner",
            Self::Reader => "reader",
            Self::Solo => "solo",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.id() == id)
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

    pub fn tools(self) -> &'static [Tool] {
        const EMPLOYEE: &[Tool] = &[
            Tool::MyWork,
            Tool::History,
            Tool::Finish,
            Tool::AskManager,
            Tool::Remember,
        ];
        match self {
            Self::ProjectManager => &[
                Tool::MyWork,
                Tool::History,
                Tool::ListAgents,
                Tool::ProposePlan,
                Tool::ChangePlan,
                Tool::CheckPlan,
                Tool::TryOut,
                Tool::Tell,
                Tool::TellUser,
                Tool::SendBack,
                Tool::Remember,
            ],
            Self::BranchManager => &[
                Tool::MyWork,
                Tool::History,
                Tool::ListAgents,
                Tool::PlanBranch,
                Tool::CheckBranch,
                Tool::Tell,
                Tool::TellUser,
                Tool::SendBack,
                Tool::AskManager,
                Tool::Finish,
                Tool::Remember,
            ],
            Self::Reviewer | Self::Reader => EMPLOYEE,
            Self::Writer | Self::Tester => &[
                Tool::MyWork,
                Tool::History,
                Tool::Finish,
                Tool::AskManager,
                Tool::Remember,
                Tool::Look,
            ],
            Self::Runner => &[Tool::MyWork, Tool::Finish, Tool::Look],
            Self::Solo => &[
                Tool::MyWork,
                Tool::History,
                Tool::ListAgents,
                Tool::AskAgent,
                Tool::CheckRequest,
                Tool::Reply,
                Tool::StartAgent,
                Tool::StopAgent,
                Tool::ProposePlan,
                Tool::ChangePlan,
                Tool::CheckPlan,
                Tool::Remember,
            ],
        }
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

impl Tool {
    pub const ALL: [Self; 22] = [
        Self::MyWork,
        Self::LeadProject,
        Self::History,
        Self::ListAgents,
        Self::ProposePlan,
        Self::ChangePlan,
        Self::CheckPlan,
        Self::TryOut,
        Self::PlanBranch,
        Self::CheckBranch,
        Self::SendBack,
        Self::Tell,
        Self::TellUser,
        Self::AskManager,
        Self::Look,
        Self::Finish,
        Self::Remember,
        Self::AskAgent,
        Self::CheckRequest,
        Self::Reply,
        Self::StartAgent,
        Self::StopAgent,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::MyWork => "my_work",
            Self::LeadProject => "lead_project",
            Self::History => "history",
            Self::ListAgents => "list_agents",
            Self::ProposePlan => "propose_plan",
            Self::ChangePlan => "change_plan",
            Self::CheckPlan => "check_plan",
            Self::TryOut => "try_out",
            Self::PlanBranch => "plan_branch",
            Self::CheckBranch => "check_branch",
            Self::SendBack => "send_back",
            Self::Tell => "tell",
            Self::TellUser => "tell_user",
            Self::AskManager => "ask_manager",
            Self::Look => "look",
            Self::Finish => "finish",
            Self::Remember => "remember",
            Self::AskAgent => "ask_agent",
            Self::CheckRequest => "check_request",
            Self::Reply => "reply",
            Self::StartAgent => "start_agent",
            Self::StopAgent => "stop_agent",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_and_tools_are_known_by_their_names() {
        for role in Role::ALL {
            assert_eq!(Role::from_id(role.id()), Some(role));
            assert_eq!(serde_json::to_value(role).unwrap(), role.id());
        }
        for tool in Tool::ALL {
            assert_eq!(Tool::from_name(tool.name()), Some(tool));
        }
        assert_eq!(Role::from_id("boss"), None);
        assert_eq!(Tool::from_name("delete_everything"), None);
    }

    #[test]
    fn only_an_unassigned_chat_can_offer_to_lead() {
        assert!(OWN_TOOLS.contains(&Tool::LeadProject));
        assert!(!adopted_tools().contains(&Tool::LeadProject));
        for role in Role::ALL {
            assert!(!role.tools().contains(&Tool::LeadProject));
        }
        for tool in OWN_TOOLS.iter().chain(Role::ProjectManager.tools()) {
            assert!(*tool == Tool::LeadProject || adopted_tools().contains(tool));
        }
    }

    #[test]
    fn a_role_is_told_about_exactly_the_tools_it_has() {
        for role in Role::ALL {
            let told = role.instructions();
            for tool in Tool::ALL {
                assert_eq!(
                    told.contains(&format!("`{}`", tool.name())),
                    role.tools().contains(&tool),
                    "{} and {}",
                    role.id(),
                    tool.name()
                );
            }
        }
    }

    #[test]
    fn look_is_last_so_it_can_be_left_out_when_no_lock_is_available() {
        for role in Role::ALL {
            let tools = role.tools();
            assert_eq!(
                tools.contains(&Tool::Look),
                matches!(role, Role::Writer | Role::Tester | Role::Runner)
            );
            assert_eq!(tools.contains(&Tool::Look), tools.ends_with(&[Tool::Look]));
        }
        assert!(!OWN_TOOLS.contains(&Tool::Look));
    }

    #[test]
    fn whoever_can_plan_can_not_change_files() {
        for role in Role::ALL {
            assert!(
                !(role.is_manager() && role.may_change_files()),
                "{}",
                role.id()
            );
            assert_eq!(
                role.tools().contains(&Tool::Finish),
                !matches!(role, Role::ProjectManager | Role::Solo)
            );
        }
    }
}
