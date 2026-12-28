use agent_hub_client::{Agent, AgentStatus, Branch, Merging, NAME_LABEL, Need, Tool};
use hc_terminal::TerminalRecord;

/// What the user calls the chat in this terminal, in every window and among the agents.
pub fn given_name(record: &TerminalRecord) -> Option<&str> {
    let name = record.labels.get(NAME_LABEL)?.trim();
    Some(name).filter(|name| !name.is_empty())
}

/// How far the merge of a branch is, if the user asked for one.
pub fn merging_in_words(branch: &Branch) -> Option<String> {
    Some(match branch.merging()? {
        Merging::Checking => "Its checks run before it is merged".into(),
        Merging::Joining { .. } => "It is being merged".into(),
        // The marks of code are noise in a line that sets nothing as code.
        Merging::Refused(refusal) => format!("Not merged: {}", refusal.reason.replace('`', "")),
    })
}

/// What this agent waits for from the user, as the rest of a sentence that begins
/// with its name. `None` if it waits for nothing.
pub fn need_in_words(agent: &Agent) -> Option<String> {
    let need = match &agent.status {
        AgentStatus::NeedsUser(need) => need,
        AgentStatus::Error => return Some("stopped with an error".into()),
        AgentStatus::Working | AgentStatus::Idle | AgentStatus::AtLimit | AgentStatus::Unknown => {
            return None;
        }
    };
    Some(match need {
        Need::Screen => "asks something".into(),
        Need::ModelLimit => {
            "has reached its model's usage limit. Switch models or try again later".into()
        }
        Need::Permission(permission) if permission.tool == Tool::LeadProject.name() => {
            "wants to lead the project".into()
        }
        Need::Permission(permission) if permission.tool == Tool::NameAgent.name() => {
            "wants a chat to join the project".into()
        }
        Need::Permission(permission) => format!("wants to use {}", permission.tool),
        Need::Answer { question } => format!("asks: {question}"),
        Need::Unfinished => "stopped without handing in its work".into(),
        Need::Start => "may be asking something before it starts".into(),
    })
}
