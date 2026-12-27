//! A terminal confirmed by the user belongs to one conversation of one tool server.

use agent_hub_client::{Chat, ChatTerminal, Party};
use agent_launch::is_same_name;
use serde::{Deserialize, Serialize};

use super::terminals::Terminal;
use super::{Caller, Core, Effect, SavedPlan, directory, seats};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Link {
    pub chat: Chat,
    pub project: String,
    pub cli: String,
}

impl Terminal {
    pub(super) fn shows(&self, project: &str, name: &str) -> bool {
        let name = name.strip_suffix("-mcp-client").unwrap_or(name);
        let started_by = self.record.labels.get(directory::STARTED_BY_LABEL);
        self.project.as_deref() == Some(project)
            && self.record.state == "live"
            && !self.is_ending
            && started_by.is_none_or(|by| by == directory::STARTED_BY_USER)
            && ![
                directory::SAVED_AS_LABEL,
                seats::SESSION_LABEL,
                seats::HUB_LABEL,
                seats::SEAT_LABEL,
            ]
            .iter()
            .any(|key| self.record.labels.contains_key(*key))
            && self.cli().is_some_and(|cli| {
                [cli.id, cli.name, cli.program]
                    .iter()
                    .any(|word| is_same_name(word, name))
            })
    }

    pub(super) fn chat_title(&self) -> String {
        let title = self.record.title.trim();
        if title.is_empty() {
            self.party().name
        } else {
            title.to_owned()
        }
    }
}

impl Core {
    /// Whether that terminal may be the one that shows this chat. One that has tools of its
    /// own speaks for itself.
    pub(super) fn may_show(&self, address: &str, project: &str, cli: &str) -> bool {
        let speaks_for_itself = self.has_tools(address) && !self.hub.chats.contains_key(address);
        !speaks_for_itself
            && self
                .terminals
                .get(address)
                .is_some_and(|terminal| terminal.shows(project, cli))
    }

    /// A chat with tools of its own runs in that terminal now, so it shows no other any more.
    pub(crate) fn speaks_for_itself(&mut self, address: &str) {
        if self.hub.chats.remove(address).is_some() {
            self.effects.push(Effect::SaveHub(self.hub.clone()));
        }
    }

    pub(crate) fn title_changed(&mut self, address: &str, title: String, now_ms: u64) {
        let Some(terminal) = self.terminals.get_mut(address) else {
            return;
        };
        terminal.record.title = title;
        // Nothing else depends on it, and some CLIs change it all the time.
        if self.is_asked_to_lead(address) {
            self.advance(now_ms);
        }
    }

    pub(super) fn choose_chat(&self, link: &Link, choice: Option<&str>) -> Result<String, String> {
        let mut candidates = self
            .terminals
            .iter()
            .filter(|(address, _)| self.may_show(address, &link.project, &link.cli))
            .collect::<Vec<_>>();
        candidates.sort_by_key(|(_, terminal)| terminal.record.created_ms);
        if candidates.is_empty() {
            return Err(format!(
                "Show this chat in this project's terminal in Intendo. Open a terminal in the project, start {} there and resume this conversation if the CLI supports it. Ask again there.",
                link.cli
            ));
        }
        if let Some(address) = choice {
            if candidates
                .iter()
                .any(|(candidate, _)| *candidate == address)
            {
                return Ok(address.to_owned());
            }
        } else if let [(address, _)] = candidates.as_slice() {
            return Ok(address.to_string());
        }
        let list = candidates
            .into_iter()
            .map(|(address, terminal)| format!("{address}  {}", terminal.chat_title()))
            .collect::<Vec<_>>()
            .join("\n");
        let why = if choice.is_some() {
            "That terminal is not available. "
        } else {
            ""
        };
        Err(format!(
            "{why}Call `lead_project` with the terminal address whose title fits this conversation. If unsure, ask the user.\n{list}"
        ))
    }

    pub(crate) fn chat_terminals(&mut self, caller: &Caller, program: &str) -> Vec<ChatTerminal> {
        let Caller::Assistant {
            name, directory, ..
        } = caller
        else {
            return Vec::new();
        };
        if !self.is_connected || self.hub.chats.is_empty() {
            return Vec::new();
        }
        let project = self.projects.of(directory);
        self.hub
            .chats
            .iter()
            .filter(|(address, link)| {
                link.chat.program == program
                    && link.cli == *name
                    && link.project == project.id()
                    && self.was_adopted(address)
                    && self.terminals.get(*address).is_some_and(|terminal| {
                        terminal.record.state == "live"
                            && !terminal.is_ending
                            && terminal.project.as_deref() == Some(project.id())
                    })
            })
            .map(|(address, link)| ChatTerminal {
                conversation: link.chat.conversation.clone(),
                terminal: address.clone(),
            })
            .collect()
    }

    /// Who calls, if a call from `caller` is made in this chat.
    pub(crate) fn caller_of_chat(&mut self, mut caller: Caller, from: Option<Chat>) -> Caller {
        let Some(from) = from else { return caller };
        let terminals = self.chat_terminals(&caller, &from.program);
        let mut terminals = terminals.into_iter();
        if let Some(found) = terminals.find(|entry| entry.conversation == from.conversation) {
            return Caller::Agent(found.terminal);
        }
        if let Caller::Assistant { chat, .. } = &mut caller {
            *chat = Some(from);
        }
        caller
    }

    /// Whether this caller proposed that plan. All chats of a CLI have the same name.
    pub(super) fn has_proposed(&self, caller: &Caller, by: &Party, saved: &SavedPlan) -> bool {
        let Caller::Assistant { chat, .. } = caller else {
            return saved.plan.by.is(by);
        };
        let is_same = match (chat, &saved.chat) {
            (Some(one), Some(other)) if one.conversation.is_some() => {
                one.conversation == other.conversation
            }
            (one, other) => one == other,
        };
        is_same && saved.plan.by.is(by)
    }
}
