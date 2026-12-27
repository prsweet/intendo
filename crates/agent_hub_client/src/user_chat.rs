//! What the user and a manager say to each other in Intendo.
//!
//! What the user writes is typed into whatever CLI the manager is, and the manager answers
//! with `tell_user`. So nothing of a CLI is read for it, every CLI with our tools can do it, and
//! the chat stays when somebody else takes the seat.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{Party, ProjectState, Seat};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MessageId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: MessageId,
    /// The manager of the project or of a branch.
    pub with: Seat,
    pub at_ms: u64,
    pub text: String,
    #[serde(flatten)]
    pub from: Speaker,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum Speaker {
    User {
        state: MessageState,
    },
    /// Who had the seat then.
    Manager {
        who: Party,
    },
}

/// What became of a message of the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageState {
    /// The manager is not there, or in the middle of something.
    Waiting,
    /// The manager has it and has not answered yet.
    Given,
    /// The connection broke while it was typed. It is not typed again, as it could have arrived.
    Uncertain,
    /// With a message or with a plan.
    Answered,
    /// The manager has ended its turn without an answer here, also after a reminder, or its
    /// branch was closed. There may be one in its terminal, which nobody reads for this.
    NoAnswer,
}

/// Only for the editor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteToManager {
    /// Of the project.
    pub directory: PathBuf,
    pub with: Seat,
    pub text: String,
    /// The same when the same message is sent again because nobody knows whether it arrived.
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TellUser {
    pub text: String,
}

impl ProjectState {
    /// The oldest first.
    pub fn chat_with<'a>(&'a self, manager: &'a Seat) -> impl Iterator<Item = &'a ChatMessage> {
        self.chat.iter().filter(move |it| it.with == *manager)
    }
}
