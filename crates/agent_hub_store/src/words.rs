use agent_hub_client::{
    Agent, AgentStatus, Branch, Merging, NAME_LABEL, Need, Outcome, Permission, ProjectState, Tool,
};
use hc_terminal::TerminalRecord;

/// What the user calls the chat in this terminal, in every window and among the agents.
pub fn given_name(record: &TerminalRecord) -> Option<&str> {
    let name = record.labels.get(NAME_LABEL)?.trim();
    Some(name).filter(|name| !name.is_empty())
}

/// Prefer work the agent already has to the next request in its queue.
pub fn working_for(project: &ProjectState, address: &str) -> Option<String> {
    let request = project
        .requests
        .iter()
        .filter(|request| {
            request.to.address.as_deref() == Some(address) && request.outcome.is_open()
        })
        .min_by_key(|request| {
            (
                request.outcome == Outcome::Waiting,
                request.asked_ms,
                request.id,
            )
        })?;
    let name = request
        .from
        .address
        .as_deref()
        .and_then(|address| project.agent(address))
        .map_or(&request.from.name, |agent| &agent.name);
    Some(format!("for {name}"))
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
        Need::Permission(permission) => permission_in_words(permission).0,
        Need::Answer { question } => format!("asks: {question}"),
        Need::Unfinished => "stopped without handing in its work".into(),
        Need::Start => "may be asking something before it starts".into(),
    })
}

/// What the chat asks and the label for granting it. A change to the team lasts.
pub fn permission_in_words(permission: &Permission) -> (String, &'static str) {
    if permission.tool == Tool::LeadProject.name() {
        ("wants to lead the project".into(), "Allow")
    } else if permission.tool == Tool::NameAgent.name() {
        ("wants a chat to join the project".into(), "Allow")
    } else {
        (format!("wants to use {}", permission.tool), "Allow once")
    }
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{Agent, Party, Request, RequestId};

    use super::*;

    #[test]
    fn the_requester_follows_the_work_and_not_a_matching_name() {
        let request = |number, name: &str, outcome| Request {
            id: RequestId(number),
            project: "shop".into(),
            from: Party {
                address: Some(format!("t{number}")),
                name: name.into(),
            },
            to: Party {
                address: Some("t9".into()),
                name: "June".into(),
            },
            task: "Review the cart".into(),
            asked_ms: number,
            finished_ms: None,
            outcome,
        };
        let mut project = ProjectState {
            project: "shop".into(),
            requests: vec![
                request(1, "Mira", Outcome::Waiting),
                request(2, "Eli", Outcome::Waiting),
                request(3, "Pat", Outcome::Working),
            ],
            agents: vec![Agent {
                address: "t3".into(),
                name: "Captain".into(),
                ..Agent::default()
            }],
            ..ProjectState::default()
        };
        assert_eq!(working_for(&project, "t9").as_deref(), Some("for Captain"));
        assert_eq!(working_for(&project, "t3"), None);
        project.requests[2].outcome = Outcome::Answered {
            text: "Done".into(),
            places: Vec::new(),
            sure: None,
        };
        assert_eq!(working_for(&project, "t9").as_deref(), Some("for Mira"));
        project.requests[0].to.address = None;
        project.requests[1].to.address = Some("t5".into());
        assert_eq!(working_for(&project, "t9"), None);
        assert_eq!(working_for(&project, "t5").as_deref(), Some("for Eli"));
    }
}
