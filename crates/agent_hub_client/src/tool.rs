//! Our tools: what each is called, who has it, and whether it only reads.
//!
//! This is the one place that says so. The hub checks every call against it, the tool
//! server offers what is listed here, and each command line agent is started with
//! permission for exactly these tools. What an AI is told about a tool and what a call
//! does is in `agent_tools`, which builds only if it says that for every tool.

use strum::{EnumString, IntoStaticStr, VariantArray};

use crate::Role;

/// An AI knows a tool by the name of the variant, such as `my_work`, and gets them in
/// this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, EnumString, IntoStaticStr, VariantArray)]
#[strum(serialize_all = "snake_case")]
pub enum Tool {
    /// What the hub keeps for the caller. The one way to get it back in every CLI,
    /// whatever became of the conversation.
    MyWork,
    LeadProject,
    History,
    OpenPoints,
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
    Finish,
    Remember,
    AskAgent,
    CheckRequest,
    Reply,
    StartAgent,
    StopAgent,
    NameAgent,
    Look,
}

/// Who calls, as far as it decides about the tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audience {
    /// An agent that Intendo started, and what for.
    Role(Role),
    /// A chat of the user's own that is not a saved agent.
    Own,
    /// Such a chat as long as it leads the project.
    Leading,
}

/// What a call does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Nothing that anybody else would notice, so a CLI may do it without asking the user
    /// first.
    Reads,
    Acts,
}

impl Tool {
    pub const ALL: &[Self] = Self::VARIANTS;

    /// The roles that have it. A chat of the user's own has what a saved agent has that
    /// works alone, see [`Tool::is_for`].
    fn declaration(self) -> (Access, &'static [Role]) {
        use Access::{Acts, Reads};
        use Role::{BranchManager, ProjectManager, Reader, Reviewer, Runner, Solo, Tester, Writer};
        const ALL_BUT_RUNNER: &[Role] = &[
            ProjectManager,
            BranchManager,
            Writer,
            Reviewer,
            Tester,
            Reader,
            Solo,
        ];
        match self {
            Self::MyWork => (Reads, Role::ALL),
            // Only for chats of the user's own, see `is_for`.
            Self::LeadProject | Self::NameAgent => (Acts, &[]),
            Self::History => (Reads, ALL_BUT_RUNNER),
            Self::ListAgents => (Reads, &[ProjectManager, BranchManager, Solo]),
            Self::OpenPoints => (Acts, &[ProjectManager, BranchManager, Solo]),
            Self::ProposePlan | Self::ChangePlan => (Acts, &[ProjectManager, Solo]),
            Self::CheckPlan => (Reads, &[ProjectManager, Solo]),
            Self::TryOut => (Acts, &[ProjectManager]),
            Self::PlanBranch => (Acts, &[BranchManager]),
            Self::CheckBranch => (Reads, &[BranchManager]),
            Self::SendBack | Self::Tell | Self::TellUser => {
                (Acts, &[ProjectManager, BranchManager])
            }
            Self::AskManager => (Acts, &[BranchManager, Writer, Reviewer, Tester, Reader]),
            Self::Finish => (
                Acts,
                &[BranchManager, Writer, Reviewer, Tester, Runner, Reader],
            ),
            Self::Remember => (Acts, ALL_BUT_RUNNER),
            Self::AskAgent | Self::Reply | Self::StartAgent | Self::StopAgent => (Acts, &[Solo]),
            Self::CheckRequest => (Reads, &[Solo]),
            Self::Look => (Acts, &[Writer, Tester, Runner]),
        }
    }

    pub fn name(self) -> &'static str {
        self.into()
    }

    pub fn from_name(name: &str) -> Option<Self> {
        name.parse().ok()
    }

    pub fn access(self) -> Access {
        self.declaration().0
    }

    pub fn is_for(self, audience: Audience) -> bool {
        let (_, roles) = self.declaration();
        let has = |role| roles.contains(&role);
        match audience {
            Audience::Role(role) => has(role),
            Audience::Own => self == Self::LeadProject || has(Role::Solo),
            // It can still answer requests that it took before it began to lead.
            Audience::Leading => {
                self == Self::NameAgent || has(Role::ProjectManager) || has(Role::Solo)
            }
        }
    }

    /// Whether a call is taken, even if the tool is not offered: a chat that leads may not
    /// know that it does after it was connected again, and asks once more.
    pub fn is_taken_from(self, audience: Audience) -> bool {
        self.is_for(audience) || (self == Self::LeadProject && audience == Audience::Leading)
    }
}

impl Audience {
    pub fn tools(self) -> impl Iterator<Item = Tool> {
        let all = Tool::ALL.iter().copied();
        all.filter(move |tool| tool.is_for(self))
    }

    /// What it works as in a plan.
    pub fn role(self) -> Option<Role> {
        match self {
            Self::Role(role) => Some(role),
            Self::Own => None,
            Self::Leading => Some(Role::ProjectManager),
        }
    }
}

/// What somebody was started for, or nothing for a chat of the user's own.
impl From<Option<Role>> for Audience {
    fn from(role: Option<Role>) -> Self {
        role.map_or(Self::Own, Self::Role)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_is_told_about_exactly_the_tools_it_has() {
        for role in Role::ALL {
            let told = role.instructions();
            for tool in Tool::ALL {
                assert_eq!(
                    told.contains(&format!("`{}`", tool.name())),
                    tool.is_for(Audience::Role(*role)),
                    "{} and {}",
                    role.id(),
                    tool.name()
                );
            }
        }
    }

    #[test]
    fn only_an_unassigned_chat_can_offer_to_lead() {
        for role in Role::ALL {
            assert!(!Tool::LeadProject.is_taken_from(Audience::Role(*role)));
        }
        assert!(!Tool::LeadProject.is_for(Audience::Leading));
        assert!(Tool::LeadProject.is_taken_from(Audience::Leading));
        assert!(Tool::LeadProject.is_for(Audience::Own));
        let kept = Audience::Own.tools().filter(|it| *it != Tool::LeadProject);
        for tool in kept.chain(Audience::Role(Role::ProjectManager).tools()) {
            assert!(tool.is_for(Audience::Leading), "{}", tool.name());
        }
    }

    #[test]
    fn whoever_only_plans_can_not_change_files_or_hand_in_for_the_user() {
        for role in Role::ALL {
            assert!(!(role.is_manager() && role.may_change_files()));
            let is_led = !matches!(role, Role::ProjectManager | Role::Solo);
            assert_eq!(Tool::Finish.is_for(Audience::Role(*role)), is_led);
        }
    }

    #[test]
    fn open_points_are_for_managers_and_the_users_own_chats() {
        let points = Tool::OpenPoints;
        assert_eq!(points.access(), Access::Acts);
        assert!(points.is_for(Audience::Own) && points.is_for(Audience::Leading));
        for role in Role::ALL {
            assert_eq!(
                points.is_taken_from(Audience::Role(*role)),
                role.is_manager() || *role == Role::Solo
            );
        }
    }

    #[test]
    fn a_tool_is_known_by_its_name() {
        for tool in Tool::ALL {
            assert_eq!(Tool::from_name(tool.name()), Some(*tool));
        }
        assert_eq!(Tool::MyWork.name(), "my_work");
        assert_eq!(Tool::from_name("MyWork"), None);
        assert_eq!(Tool::from_name("delete_everything"), None);
    }
}
