//! In which terminal a chat is whose CLI runs all its chats in one service. The tools of such a
//! CLI can't say it. The user confirms it for the chat that leads, and every other chat shows
//! it by giving back the letters that were typed into its terminal alone.

use agent_hub_client::{Chat, ChatTerminal, Party, RequestId, RequestNumber, Seat};
use agent_launch::{AgentCli, is_same_name};
use serde::{Deserialize, Serialize};

use super::delivery::Message;
use super::directory::{self, Starter};
use super::terminals::Terminal;
use super::{Caller, Core, Delivery, Effect, SavedPlan, seats};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Link {
    pub chat: Chat,
    /// The project of the folder that the terminal is in.
    pub project: String,
    pub cli: String,
    /// When the terminal was made, as an address can be used again.
    #[serde(default)]
    pub created_ms: u64,
}

/// All chats of a CLI have the same name, and a service that starts again is another program.
pub(super) fn is_same_chat(one: &Option<Chat>, other: &Option<Chat>) -> bool {
    match (one, other) {
        (Some(one), Some(other)) if one.conversation.is_some() => {
            one.conversation == other.conversation
        }
        (one, other) => one == other,
    }
}

/// `name` is what the CLI calls itself to its tools.
fn is_called(cli: &AgentCli, name: &str) -> bool {
    let name = name.strip_suffix("-mcp-client").unwrap_or(name);
    let mut words = [cli.id, cli.name, cli.program].into_iter();
    words.any(|word| is_same_name(word, name))
}

impl Terminal {
    pub(super) fn shows(&self, project: &str, name: &str) -> bool {
        self.runs_in.as_deref() == Some(project)
            && self.record.state == "live"
            && !self.is_ending
            && Starter::of(&self.record).is_none_or(|by| by == Starter::User)
            && ![
                directory::SAVED_AS_LABEL,
                seats::HUB_LABEL,
                seats::SEAT_LABEL,
            ]
            .iter()
            .any(|key| self.record.labels.contains_key(*key))
            && self.cli().is_some_and(|cli| is_called(cli, name))
    }

    /// Whether this request is the last that was typed into it. The answer can come before it
    /// is known that the message has arrived.
    fn was_given(&self, id: RequestId) -> bool {
        self.current == Some(id)
            || matches!(&self.sending, Some(Message::Task(sent) | Message::Reminder(sent)) if *sent == id)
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
    /// Whether that terminal may be the one that shows this chat.
    pub(super) fn may_show(&self, address: &str, project: &str, cli: &str) -> bool {
        !self.has_own_tools(address)
            && self
                .terminals
                .get(address)
                .is_some_and(|terminal| terminal.shows(project, cli))
    }

    /// One that has tools of its own speaks for itself.
    fn has_own_tools(&self, address: &str) -> bool {
        self.has_tools(address) && !self.hub.chats.contains_key(address)
    }

    /// What the message calls this request that is typed into the terminal.
    pub(super) fn number_for(&self, address: &str, id: RequestId) -> Option<RequestNumber> {
        let request = self.request(id)?;
        if self.has_own_tools(address) {
            return Some(id.into());
        }
        let terminal = self.terminals.get(address)?;
        let created_ms = terminal.record.created_ms;
        Some(RequestNumber::with_letters(request, created_ms))
    }

    /// The terminal of the chat that gives back this number, if only the message there had it.
    pub(super) fn shown_in(&self, cli: &str, number: &RequestNumber) -> Option<&str> {
        let address = self.request(number.id)?.to.address.as_deref()?;
        let project = self.terminals.get(address)?.runs_in.as_deref()?;
        let is_right = number.letters.is_some()
            && self.number_for(address, number.id).as_ref() == Some(number)
            && self.may_show(address, project, cli);
        is_right.then_some(address)
    }

    /// Nobody has to confirm what this shows, as it gives a chat nothing but its own name and
    /// messages. If the user opens another chat there, its first answer shows that too. A late
    /// answer shows only which chat was there once.
    pub(crate) fn recognise(&mut self, caller: &Caller, chat: &Chat, number: &RequestNumber) {
        let Caller::Assistant { name, .. } = caller else {
            return;
        };
        if chat.conversation.is_none() {
            return;
        }
        let Some(address) = self.shown_in(name, number).map(str::to_owned) else {
            return;
        };
        // Which chat leads is for the user to say.
        let leads = |address: &str| self.seat_of(address) == Some(Seat::ProjectManager);
        let mut shown_in = self.hub.chats.iter().filter(|(_, link)| link.chat == *chat);
        if leads(&address) || shown_in.any(|(address, _)| leads(address)) {
            return;
        }
        let is_open = self
            .request(number.id)
            .is_some_and(|request| request.outcome.is_open());
        let terminal = self.terminals.get(&address);
        let Some(terminal) = terminal.filter(|it| is_open && it.was_given(number.id)) else {
            return;
        };
        let link = Link {
            chat: chat.clone(),
            project: terminal.runs_in.clone().unwrap_or_default(),
            cli: name.clone(),
            created_ms: terminal.record.created_ms,
        };
        if self.hub.chats.get(&address) != Some(&link) {
            self.link(&address, link);
        }
    }

    pub(super) fn link(&mut self, address: &str, link: Link) {
        let Some(terminal) = self.terminals.get(address) else {
            return;
        };
        let party = terminal.party();
        // What it asked and proposed before is its own, and the answers can be brought to it now.
        let chat = Some(link.chat.clone());
        let asked = self
            .requests
            .iter()
            .filter(|(_, saved)| {
                saved.request.from.address.is_none() && is_same_chat(&saved.chat, &chat)
            })
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in asked {
            self.update_request(id, |saved| {
                saved.request.from = party.clone();
                if saved.request.outcome.is_open() && saved.delivery == Delivery::None {
                    saved.delivery = Delivery::Later;
                }
            });
        }
        for (id, saved) in &mut self.plans {
            if saved.plan.by.address.is_none() && is_same_chat(&saved.chat, &chat) {
                saved.plan.by = party.clone();
                self.changed_plans.insert(*id);
            }
        }
        self.hub.chats.retain(|_, old| old.chat != link.chat);
        self.hub.chats.insert(address.to_owned(), link);
        self.effects.push(Effect::SaveHub(self.hub.clone()));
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
        if self.is_asked_about(address) {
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

    pub(crate) fn chat_terminals(&self, caller: &Caller, program: &str) -> Vec<ChatTerminal> {
        let Caller::Assistant { name, .. } = caller else {
            return Vec::new();
        };
        if !self.is_connected {
            return Vec::new();
        }
        self.hub
            .chats
            .iter()
            .filter(|(address, link)| {
                link.chat.program == program
                    && link.cli == *name
                    && self.terminals.get(*address).is_some_and(|terminal| {
                        terminal.record.state == "live"
                            && !terminal.is_ending
                            && terminal.record.created_ms == link.created_ms
                            && terminal
                                .last_cli
                                .is_some_and(|cli| is_called(cli, &link.cli))
                            && terminal.runs_in.as_ref() == Some(&link.project)
                    })
            })
            .map(|(address, link)| ChatTerminal {
                conversation: link.chat.conversation.clone(),
                terminal: address.clone(),
                leads: self.seat_of(address) == Some(Seat::ProjectManager),
            })
            .collect()
    }

    /// Who calls, if a call from `caller` is made in this chat.
    pub(crate) fn caller_of_chat(&self, mut caller: Caller, from: Option<Chat>) -> Caller {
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
        is_same_chat(chat, &saved.chat) && saved.plan.by.is(by)
    }
}
