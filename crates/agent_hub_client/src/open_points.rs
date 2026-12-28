use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PointId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenPoint {
    pub id: PointId,
    pub text: String,
    pub added_by: Author,
    pub at_ms: u64,
    pub state: PointState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PointState {
    Open {
        waits_for: WaitsFor,
    },
    Done {
        by: Author,
        at_ms: u64,
        result: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        users_words: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitsFor {
    #[default]
    Anybody,
    User,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Author {
    User,
    /// The name at the time. It can belong to a different chat today.
    Chat(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum OpenPoints {
    List,
    Add {
        text: String,
        waits_for: WaitsFor,
    },
    Close {
        id: PointId,
        result: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        users_words: Option<String>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UserPoints {
    pub directory: PathBuf,
    pub action: OpenPoints,
}

impl OpenPoint {
    pub fn in_words(&self) -> String {
        let number = self.id.0;
        match &self.state {
            PointState::Open { waits_for } => {
                let who = match waits_for {
                    WaitsFor::Anybody => "Anybody",
                    WaitsFor::User => "Only the user",
                };
                format!("{number} · {who} · {}", self.text)
            }
            PointState::Done {
                result,
                users_words,
                ..
            } => {
                let mut line = format!("{number} · Closed · {result}");
                if let Some(words) = users_words {
                    line.push_str(&format!("\nThe user said “{words}”"));
                }
                line
            }
        }
    }
}
