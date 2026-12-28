//! What a CLI says by itself about a turn of the chat in it. The user reads an answer in
//! Intendo as it is written, and the model does not have to say it a second time.
//!
//! Every CLI has other words for this. Its recipe translates them, so nobody else has to
//! know which CLI it is. One that says nothing answers with `tell_user`.

use serde::{Deserialize, Serialize};

use crate::Seat;

/// In the words of its CLI.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TurnId(pub String);

/// Of the chat in the terminal that it comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportTurn {
    pub turn: TurnId,
    #[serde(flatten)]
    pub event: TurnEvent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum TurnEvent {
    /// The user or Intendo typed this.
    Began { prompt: String },
    /// A turn has several messages if tools are used in between.
    Writing {
        message: String,
        /// Which piece of the message this is, from 0.
        piece: u64,
        text: String,
    },
    Ended {
        /// From a CLI that says nothing when a turn begins.
        #[serde(default)]
        prompt: Option<String>,
        /// The last message, complete.
        #[serde(default)]
        said: Option<String>,
    },
    /// By the user.
    Stopped,
}

/// What a manager is writing to the user now. It is not kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeingWritten {
    pub with: Seat,
    pub text: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_is_one_flat_object() {
        let report = ReportTurn {
            turn: TurnId("a".into()),
            event: TurnEvent::Ended {
                prompt: None,
                said: Some("Done.".into()),
            },
        };
        let written = serde_json::to_value(&report).unwrap();
        assert_eq!(
            written,
            serde_json::json!({"turn": "a", "event": "ended", "prompt": null, "said": "Done."})
        );
        assert_eq!(
            serde_json::from_value::<ReportTurn>(written).unwrap(),
            report
        );
    }
}
