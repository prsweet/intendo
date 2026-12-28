use std::path::PathBuf;

use agent_hub_client::{
    AgentStatus, BranchId, BranchWait, Need, PlanId, PointAuthor, PointId, ProjectState, Waiting,
    WaitingItem,
};
use chrono::{DateTime, Utc};

pub(super) struct Row {
    pub who: String,
    pub what: String,
    pub since: Option<DateTime<Utc>>,
    pub action: Action,
}

#[derive(Debug, PartialEq)]
pub(super) enum Action {
    Plan(PlanId),
    Branch(PlanId, BranchId),
    Terminal(String),
    Question(String),
    Permission {
        id: u64,
        detail: String,
        allow_label: &'static str,
    },
    File(PathBuf),
    Point(PointId),
}

impl Action {
    // A permission must keep its own focus and click target when older rows disappear.
    pub(super) fn key(&self) -> String {
        match self {
            Self::Plan(plan) => format!("plan-{plan}"),
            Self::Branch(plan, branch) => format!("branch-{plan}-{branch}"),
            Self::Terminal(address) => format!("agent-{address}"),
            Self::Question(address) => format!("question-{address}"),
            Self::Permission { id, .. } => format!("permission-{id}"),
            Self::File(path) => format!("file-{}", path.display()),
            Self::Point(point) => format!("point-{}", point.0),
        }
    }
}

impl Row {
    pub(super) fn describe(project: &ProjectState, waiting: Waiting<'_>) -> Self {
        let plan = |id| project.plans.iter().find(|plan| plan.id == id);
        let (who, what, action) = match waiting.what {
            WaitingItem::Approval(id) | WaitingItem::Change(id) => {
                let plan = plan(id);
                let title = plan.map_or_else(|| format!("plan {id}"), |plan| plan.title.clone());
                let change = plan.and_then(|plan| plan.change.as_ref());
                let (author, subject) = match waiting.what {
                    WaitingItem::Change(_) => (
                        change.map(|change| &change.by),
                        format!("Review changes to “{title}”"),
                    ),
                    _ => (
                        plan.map(|plan| &plan.by),
                        format!("Review the plan for “{title}”"),
                    ),
                };
                let who =
                    author.map_or_else(|| "Project manager".into(), |party| party.name.clone());
                (who, subject, Action::Plan(id))
            }
            WaitingItem::Branch(id, branch, reason) => {
                let record = plan(id).and_then(|plan| plan.branch(branch));
                let title = record.map_or(branch.0.as_str(), |branch| branch.title.as_str());
                let who = record
                    .and_then(|branch| branch.manager.as_ref()?.agent.as_ref())
                    .map(|manager| manager.name.clone())
                    .or_else(|| {
                        project
                            .branch_manager(id, branch)
                            .map(|manager| manager.name.clone())
                    })
                    .unwrap_or_else(|| format!("Branch {branch}"));
                let what = match reason {
                    BranchWait::Read => format!("Read the result for “{title}”"),
                    BranchWait::Merge => format!("Review “{title}” before merging"),
                    BranchWait::Refused => format!("“{title}” could not be merged"),
                    BranchWait::Failed => format!("“{title}” failed"),
                };
                (who, what, Action::Branch(id, branch.clone()))
            }
            WaitingItem::Agent(agent) => {
                let terminal = || Action::Terminal(agent.address.clone());
                let (what, action) = match &agent.status {
                    AgentStatus::NeedsUser(Need::Permission(permission)) => {
                        let (what, allow_label) = agent_hub_store::permission_in_words(permission);
                        (
                            what,
                            Action::Permission {
                                id: permission.id,
                                detail: permission.detail.clone(),
                                allow_label,
                            },
                        )
                    }
                    AgentStatus::NeedsUser(Need::Screen | Need::Start) => {
                        ("Asks something in its terminal".into(), terminal())
                    }
                    AgentStatus::NeedsUser(Need::Answer { question }) => {
                        (question.clone(), Action::Question(agent.address.clone()))
                    }
                    AgentStatus::NeedsUser(Need::ModelLimit) => {
                        ("Reached the model’s usage limit".into(), terminal())
                    }
                    AgentStatus::NeedsUser(Need::Unfinished) => {
                        ("Stopped before handing in the work".into(), terminal())
                    }
                    AgentStatus::Error => ("Stopped with an error".into(), terminal()),
                    AgentStatus::Working
                    | AgentStatus::Idle
                    | AgentStatus::AtLimit
                    | AgentStatus::Unknown => ("Needs you".into(), terminal()),
                };
                (agent.name.clone(), what, action)
            }
            WaitingItem::File(file) => {
                let name = file.path.file_name().unwrap_or(file.path.as_os_str());
                (
                    name.to_string_lossy().into_owned(),
                    file.problem.clone(),
                    Action::File(file.path.clone()),
                )
            }
            WaitingItem::Point(point) => {
                let who = match &point.added_by {
                    PointAuthor::User => "You".into(),
                    PointAuthor::Chat(name) => name.clone(),
                };
                (
                    who,
                    format!("Point {} · {}", point.id.0, point.text),
                    Action::Point(point.id),
                )
            }
        };
        let since = waiting
            .since_ms
            .and_then(|millis| DateTime::from_timestamp_millis(i64::try_from(millis).ok()?));
        Self {
            who,
            what,
            since,
            action,
        }
    }
}

pub(super) fn terminal_label(name: &str) -> String {
    let name = util::truncate_and_trailoff(name, 18);
    format!("Open {name}’s terminal")
}
