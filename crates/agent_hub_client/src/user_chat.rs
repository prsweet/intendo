//! What the user and a manager say to each other in Intendo.
//!
//! What the user writes is typed into whatever CLI the manager is. The answer comes from the
//! CLI itself if it hands it over (see [`crate::ReportTurn`]), and else from the manager with
//! `tell_user`. So nothing is read from a screen for it, every CLI with our tools can do it, and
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
        /// See [`is_command`].
        #[serde(default)]
        is_command: bool,
    },
    /// Who had the seat then.
    Manager { who: Party },
}

/// What became of a message of the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageState {
    /// The manager is not there, or in the middle of something.
    Waiting,
    /// The manager has it and has not answered yet. A command stays so: whatever it does
    /// is in the terminal.
    Given,
    /// The connection broke while it was typed. It is not typed again, as it could have arrived.
    Uncertain,
    /// With a message or with a plan.
    Answered,
    /// The manager has ended its turn without an answer here, or its branch was closed.
    /// There may be one in its terminal, which nobody reads for this.
    NoAnswer,
    /// The user stopped the manager.
    Stopped,
}

/// What a manager has the user choose from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choices<'a> {
    /// The message without them.
    pub text: &'a str,
    pub choices: Vec<&'a str>,
}

impl ChatMessage {
    /// A question at the end of what a manager says, with a line `- [ ] ...` for each choice.
    /// That is no call of a tool, as one more request for each question is what costs, and it
    /// can be read in a terminal too. A list below anything but a question is only a list.
    pub fn choices(&self) -> Option<Choices<'_>> {
        if !matches!(self.from, Speaker::Manager { .. }) {
            return None;
        }
        let mut text = self.text.trim_end();
        let mut choices = Vec::new();
        loop {
            let (before, line) = text.rsplit_once('\n').unwrap_or(("", text));
            let line = line.trim();
            let choice = line.strip_prefix("- [ ]").or(line.strip_prefix("* [ ]"));
            let Some(choice) = choice else {
                break;
            };
            choices.push(choice.trim());
            text = before.trim_end();
        }
        choices.reverse();
        let asks = text.trim_end_matches(['*', '_']).ends_with('?');
        let is_a_choice = asks && choices.len() > 1 && !choices.contains(&"");
        is_a_choice.then_some(Choices { text, choices })
    }
}

/// Whether this is for the CLI and not for the manager, such as `/compact`. It is typed as it
/// is. The path of a file is none.
pub fn is_command(text: &str) -> bool {
    let text = text.trim();
    let word = text.split_whitespace().next().unwrap_or_default();
    let name = word.strip_prefix('/').unwrap_or_default();
    !name.is_empty() && !name.contains('/') && !text.contains('\n')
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

    /// What this manager is writing now.
    pub fn written_by(&self, manager: &Seat) -> Option<&str> {
        let writing = self.writing.iter().find(|it| it.with == *manager)?;
        Some(&writing.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &str) -> ChatMessage {
        ChatMessage {
            id: MessageId(1),
            with: Seat::ProjectManager,
            at_ms: 1,
            text: text.into(),
            from: Speaker::Manager {
                who: Party {
                    address: None,
                    name: "lead".into(),
                },
            },
        }
    }

    #[test]
    fn a_question_can_have_choices() {
        let asked = said("I looked.\n\n**Which one?**\n\n- [ ] Keep `a.rs`\n- [ ] Leave it out\n");
        let expected = Choices {
            text: "I looked.\n\n**Which one?**",
            choices: vec!["Keep `a.rs`", "Leave it out"],
        };
        assert_eq!(asked.choices(), Some(expected));
        let only_asked = said("Which one?\n- [ ] A\n- [ ] B");
        assert_eq!(only_asked.choices().map(|it| it.text), Some("Which one?"));
        for other in [
            "Still to do:\n- [ ] Tests\n- [ ] Docs",
            "Shall I?\n- [ ] Yes",
            "Which one?\n- [ ] A\n- [ ] B\n\nI would take A.",
            "Which one?\n- [ ]\n- [ ] B",
            "- [ ] A\n- [ ] B",
            "Which one?",
        ] {
            assert_eq!(said(other).choices(), None, "{other}");
        }
    }

    #[test]
    fn a_command_is_one_line_that_begins_with_its_name() {
        for command in ["/compact", " /model opus ", "/superset:page make one"] {
            assert!(is_command(command), "{command}");
        }
        for words in [
            "/Users/me/a.rs is wrong",
            "/",
            "a /b",
            "/compact\nand more",
            "",
        ] {
            assert!(!is_command(words), "{words}");
        }
    }
}
