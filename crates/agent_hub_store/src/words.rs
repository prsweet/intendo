use agent_hub_client::{Agent, AgentStatus, Need};

/// What this agent waits for from the user, as the rest of a sentence that begins
/// with its name. `None` if it waits for nothing.
pub fn need_in_words(agent: &Agent) -> Option<String> {
    let need = match &agent.status {
        AgentStatus::NeedsUser(need) => need,
        AgentStatus::Error => return Some("stopped with an error".into()),
        AgentStatus::Working | AgentStatus::Idle | AgentStatus::Unknown => return None,
    };
    Some(match need {
        Need::Screen => "asks something".into(),
        Need::Permission(permission) => format!("wants to use {}", permission.tool),
        Need::Answer { question } => format!("asks: {question}"),
        Need::Unfinished => "stopped without handing in its work".into(),
        Need::Start => "may be asking something before it starts".into(),
    })
}
