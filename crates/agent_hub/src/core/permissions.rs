//! What an agent waits for from the user: to be allowed something, to be answered,
//! or to be looked at.

use std::collections::BTreeMap;

use agent_hub_client::{AnswerPermission, AskPermission, Need, Permission, Permitted, Seat, Tool};
use anyhow::{Context as _, Result, bail};

use super::chats::Link;
use super::delivery::BEGIN_LIMIT_MS;
use super::terminals::Activity;
use super::{Answer, Caller, Core, Effect, Ticket};

/// How long an agent may take to say anything before it is taken to ask something first.
const READY_LIMIT_MS: u64 = 25_000;

/// A permission that the user has not decided about.
pub(super) struct Asked {
    pub(super) address: String,
    tool: String,
    detail: String,
    until_ms: u64,
    was_blocked: bool,
    transfer: Option<Transfer>,
}

#[derive(PartialEq, Eq)]
struct Transfer {
    link: Option<Link>,
    project: String,
    created: u64,
    previous: Option<(String, u64)>,
}

impl Core {
    fn transfer(&self, address: &str, link: Option<Link>) -> Result<Transfer> {
        self.require_herdr()?;
        let terminal = self.terminals.get(address).context("this chat is gone")?;
        let project = terminal
            .project
            .clone()
            .context("open this chat in a local project")?;
        if link
            .as_ref()
            .is_some_and(|link| !self.may_show(address, &link.project, &link.cli))
        {
            bail!("This terminal no longer shows that CLI in this project.");
        }
        if !terminal.is_live()
            || terminal.is_ending
            || (link.is_none() && !self.has_tools(address))
            || (self.role_of(address).is_some() && !self.was_adopted(address))
            || self.labelled_seat(terminal).is_some()
        {
            bail!("Only your own running chat can take the lead.");
        }
        if self.starting.values().any(|start| {
            start.is_wanted
                && start.project.as_ref() == Some(&project)
                && start.seat == Some(Seat::ProjectManager)
        }) {
            bail!("A project manager is starting. Wait for it and ask again.");
        }
        let previous = self
            .hub
            .managers
            .get(&project)
            .and_then(|old| Some((old.clone(), self.terminals.get(old)?.record.created_ms)));
        Ok(Transfer {
            link,
            project,
            created: terminal.record.created_ms,
            previous,
        })
    }

    fn adopt(&mut self, address: &str, transfer: Transfer) -> Result<()> {
        let party = self
            .terminals
            .get(address)
            .context("this chat is gone")?
            .party();
        if let Some(link) = transfer.link {
            self.hub.chats.retain(|_, old| old.chat != link.chat);
            self.hub.chats.insert(address.to_owned(), link);
        }
        self.hub
            .adopted
            .insert(address.to_owned(), transfer.created);
        self.take_seat(&transfer.project, Seat::ProjectManager, party, false);
        Ok(())
    }

    pub(crate) fn lead_project(
        &mut self,
        caller: &Caller,
        choice: Option<&str>,
        now_ms: u64,
    ) -> Result<Option<String>> {
        self.require_herdr()?;
        let (address, link) = match caller {
            Caller::Agent(address) => {
                if choice.is_some_and(|chosen| chosen != address) {
                    bail!(
                        "This chat is in {address}. It cannot take the lead from another terminal."
                    );
                }
                if self.adopted_manager(caller) {
                    return Ok(None);
                }
                (address.clone(), None)
            }
            Caller::Assistant { name, chat, .. } => {
                let (_, project) = self.place_of(caller, None)?;
                let chat = chat.clone();
                let link = Link {
                    chat: chat.context("Ask again with the current Intendo tools.")?,
                    project: project.id().into(),
                    cli: name.clone(),
                };
                match self.choose_chat(&link, choice) {
                    Ok(address) => (address, Some(link)),
                    Err(directions) => return Ok(Some(directions)),
                }
            }
            Caller::Editor => bail!("Ask in the chat that should lead."),
        };
        let transfer = self.transfer(&address, link)?;
        if transfer.previous.is_none() && transfer.link.is_none() {
            self.adopt(&address, transfer)?;
            self.advance(now_ms);
            return Ok(None);
        }
        let background = transfer.link.is_some();
        if !self.permissions.values().any(|asked| {
            asked.address == address
                && asked.transfer.as_ref() == Some(&transfer)
                && asked.until_ms > now_ms
        }) {
            let id = self.next_ticket().0;
            self.permissions.insert(
                id,
                Asked {
                    address,
                    tool: Tool::LeadProject.name().into(),
                    detail: String::new(),
                    until_ms: now_ms.saturating_add(300_000),
                    was_blocked: false,
                    transfer: Some(transfer),
                },
            );
            self.advance(now_ms);
        }
        let again = if background {
            "If the CLI service restarts, ask to lead again."
        } else {
            "If it is missing, the user has to start this CLI again in the same terminal and resume this conversation."
        };
        Ok(Some(format!(
            "You do not lead yet. Ask the user to confirm in Intendo within five minutes. After approval call `my_work`. {again}"
        )))
    }

    pub(super) fn is_asked_to_lead(&self, address: &str) -> bool {
        self.permissions
            .values()
            .any(|asked| asked.address == address && asked.transfer.is_some())
    }

    /// In words as it is now: a new chat gets its title while the user reads this.
    fn describe(&self, address: &str, transfer: &Transfer) -> String {
        let mut parts = Vec::new();
        if transfer.link.is_some()
            && let Some(terminal) = self.terminals.get(address)
        {
            parts.push(format!(
                "Allow the chat shown in {address} “{}” to lead?",
                terminal.chat_title()
            ));
        }
        if let Some((previous, _)) = &transfer.previous
            && previous != address
        {
            let name = self.terminals.get(previous).map(|it| it.party().name);
            let name = name.unwrap_or_else(|| previous.clone());
            let becomes = match self.was_adopted(previous) {
                true => "It stays open as a chat of yours.",
                false => "It is closed then.",
            };
            parts.push(format!(
                "{name} leads the project now. {becomes} The plans go on."
            ));
        }
        parts.join(" ")
    }

    pub fn ask_permission(
        &mut self,
        caller: &Caller,
        ask: AskPermission,
        now_ms: u64,
    ) -> Result<Ticket> {
        let Caller::Agent(address) = caller else {
            bail!("only an agent asks for permission");
        };
        let ticket = self.next_ticket();
        let asked = Asked {
            address: address.clone(),
            tool: ask.tool,
            detail: ask.detail,
            until_ms: now_ms.saturating_add(ask.seconds.saturating_mul(1_000)),
            was_blocked: false,
            transfer: None,
        };
        self.permissions.insert(ticket.0, asked);
        self.advance(now_ms);
        Ok(ticket)
    }

    pub fn answer_permission(
        &mut self,
        caller: &Caller,
        answer: AnswerPermission,
        now_ms: u64,
    ) -> Result<()> {
        if *caller != Caller::Editor {
            bail!("only the user can allow that");
        }
        let asked = self
            .permissions
            .remove(&answer.id)
            .context("nothing waits for that answer any more")?;
        if let Some(transfer) = asked.transfer {
            if answer.allow {
                if now_ms >= asked.until_ms
                    || self
                        .transfer(&asked.address, transfer.link.clone())
                        .as_ref()
                        .ok()
                        != Some(&transfer)
                {
                    self.advance(now_ms);
                    bail!("The request expired or the chats changed. Ask again in the chat.");
                }
                self.adopt(&asked.address, transfer)?;
            }
        } else {
            self.permitted(answer.id, Some(answer.allow));
        }
        self.advance(now_ms);
        Ok(())
    }

    fn permitted(&mut self, id: u64, allowed: Option<bool>) {
        let answer = Answer::Permitted(Permitted { allowed });
        self.effects.push(Effect::Answer(Ticket(id), Ok(answer)));
    }

    fn withdraw_permission(&mut self, id: u64) {
        if self
            .permissions
            .remove(&id)
            .is_some_and(|asked| asked.transfer.is_none())
        {
            self.permitted(id, None);
        }
    }

    pub(super) fn end_old_permissions(&mut self, now_ms: u64) {
        let mut over = Vec::new();
        let mut blocked = BTreeMap::new();
        for (id, asked) in &self.permissions {
            let activity = self.terminals.get(&asked.address).map(|it| it.activity());
            // The user answered in the terminal.
            let went_on = asked.transfer.is_none()
                && asked.was_blocked
                && matches!(activity, Some(Activity::Working | Activity::Stopped));
            if now_ms >= asked.until_ms || went_on {
                over.push(*id);
            } else if activity == Some(Activity::NeedsUser) {
                blocked.insert(*id, true);
            }
        }
        for id in over {
            self.withdraw_permission(id);
        }
        for (id, is_blocked) in blocked {
            if let Some(asked) = self.permissions.get_mut(&id) {
                asked.was_blocked = is_blocked;
            }
        }
        let next = self.permissions.values().map(|asked| asked.until_ms).min();
        if let Some(next) = next {
            self.wake_at(next);
        }
    }

    pub(super) fn withdraw_permissions_of(&mut self, address: &str) {
        let gone = self
            .permissions
            .iter()
            .filter(|(_, asked)| asked.address == address)
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in gone {
            self.withdraw_permission(id);
        }
    }

    pub(crate) fn service_left(&mut self, program: &str, now_ms: u64) {
        // A late yes must not displace the manager for a service that ended.
        self.permissions.retain(|_, asked| {
            asked
                .transfer
                .as_ref()
                .and_then(|it| it.link.as_ref())
                .is_none_or(|link| link.chat.program != program)
        });
        self.advance(now_ms);
    }

    /// What an agent needs the user for, the most pressing first.
    pub(super) fn need_of(&mut self, address: &str, now_ms: u64) -> Option<Need> {
        let permission = self
            .permissions
            .iter()
            .find(|(_, asked)| asked.address == address);
        if let Some((id, asked)) = permission {
            return Some(Need::Permission(Permission {
                id: *id,
                tool: asked.tool.clone(),
                detail: match &asked.transfer {
                    Some(transfer) => self.describe(address, transfer),
                    None => asked.detail.clone(),
                },
            }));
        }
        let terminal = self.terminals.get(address)?;
        if terminal.activity() == Activity::NeedsUser
            || terminal.is_asking
            || terminal.unconfirmed_letters
        {
            return Some(Need::Screen);
        }
        let is_quiet = terminal.record.status.is_none()
            && terminal.startup.is_some()
            && terminal.cli().is_none_or(|cli| cli.reports_status);
        if is_quiet {
            let limit_ms = terminal.startup.as_ref()?.since_ms + READY_LIMIT_MS;
            if now_ms >= limit_ms {
                return Some(Need::Start);
            }
            self.wake_at(limit_ms);
            return None;
        }
        let seat = self.seat_of(address)?;
        let (plan, seat) = self
            .plan_of_seat(address)
            .unwrap_or((Default::default(), seat));
        if seat == Seat::ProjectManager {
            return None;
        }
        let saved = self.plans.get(&plan)?;
        let talk = saved.talk(&seat)?;
        if let Some(question) = &talk.question {
            let is_alone = self.manager_of(saved, &seat).is_none();
            return is_alone.then(|| Need::Answer {
                question: question.text.clone(),
            });
        }
        let is_unfinished = talk.is_reminded
            && talk.letters.is_empty()
            && self.owes(saved, &seat)
            && !terminal.has_error();
        if !is_unfinished {
            return None;
        }
        let terminal = self.terminals.get(address)?;
        // Nothing may happen any more, so the hub has to look again by itself.
        let at_ms = match self.stopped_ms(terminal, now_ms) {
            Some(stopped_ms) if now_ms >= stopped_ms => return Some(Need::Unfinished),
            Some(stopped_ms) => stopped_ms,
            None if terminal.is_about_to_begin(now_ms) => {
                terminal.delivered?.at_ms + BEGIN_LIMIT_MS
            }
            None => return None,
        };
        self.wake_at(at_ms);
        None
    }
}
