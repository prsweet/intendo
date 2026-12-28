use serde::{Deserialize, Serialize};

use crate::{BranchId, PlanId, StepId};

/// Relative to the caller's project. A line is one-based in committed HEAD.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum History {
    Line { file: String, line: usize },
    File { file: String },
    Search { query: String },
    Detail { id: String },
    Recent {},
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryAnswer {
    pub text: String,
    pub entries: Vec<HistoryEntry>,
    /// The commit blamed for the line, even if there is no matching job.
    pub origin: Option<String>,
    pub literal: Option<LiteralHistory>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiteralHistory {
    pub head: String,
    pub present: bool,
    pub changes: Vec<LiteralChange>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiteralChange {
    pub commit: String,
    pub before: bool,
    pub after: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub plan: PlanId,
    pub branch: BranchId,
    pub step: StepId,
    pub title: String,
    pub found_by: FoundBy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FoundBy {
    Commit,
    /// Only a possible match. Older plans kept the last commit of a step at most.
    Subject,
    Words,
    Recent,
    Id,
}

#[cfg(test)]
mod tests {
    use super::History;
    use crate::{Audience, Role, Tool};
    use serde_json::json;

    #[test]
    fn history_only_accepts_one_complete_question() {
        for arguments in [
            json!({}),
            json!({"query":"colour"}),
            json!({"id":"1/ui/icon"}),
            json!({"id":"answer-14"}),
            json!({"file":"main.rs"}),
            json!({"file":"main.rs", "line":1}),
        ] {
            let request: History = serde_json::from_value(arguments.clone()).unwrap();
            assert_eq!(serde_json::to_value(request).unwrap(), arguments);
        }
        for arguments in [
            json!({"line":1}),
            json!({"file":"main.rs", "query":"colour"}),
            json!({"file":"main.rs", "line":1, "query":"colour"}),
            json!({"id":"1/ui/icon", "project":"elsewhere"}),
            json!({"text":"colour"}),
        ] {
            assert!(serde_json::from_value::<History>(arguments).is_err());
        }
    }

    #[test]
    fn history_is_available_to_outside_chats_and_every_role_except_runners() {
        assert!(Tool::History.is_for(Audience::Own));
        for role in Role::ALL {
            let has_it = Tool::History.is_for(Audience::Role(*role));
            assert_eq!(has_it, *role != Role::Runner);
        }
    }
}
