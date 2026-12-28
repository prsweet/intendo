//! What an agent waits for from the user: to be allowed something, to be answered,
//! or to be looked at.

use std::collections::BTreeMap;
use std::path::Path;

use agent_hub_client::{
    AnswerPermission, AskPermission, LeadProject, Need, Permission, Permitted, Project, Seat, Tool,
};
use anyhow::{Context as _, Result, anyhow, bail};

use super::chats::Link;
use super::delivery::BEGIN_LIMIT_MS;
use super::membership::{Invitation, what_joining_means};
use super::terminals::Activity;
use super::{Answer, Caller, Core, Effect, Ticket};

/// How long an agent may take to say anything before it is taken to ask something first.
const READY_LIMIT_MS: u64 = 25_000;

/// How long the user has to answer what Intendo itself asks.
const TEAM_LIMIT_MS: u64 = 300_000;

/// A permission that the user has not decided about.
pub(super) struct Asked {
    pub(super) address: String,
    tool: String,
    /// What it wants to do, or for a [`TeamChange`] the title of the chat when it asked.
    detail: String,
    /// A team change gets its full time once it reaches the front of the queue.
    until_ms: Option<u64>,
    was_blocked: bool,
    /// `None` for what its CLI asks for.
    change: Option<TeamChange>,
}

/// What the user is asked by Intendo itself.
#[derive(PartialEq, Eq)]
enum TeamChange {
    Lead(Transfer),
    Join(Invitation),
}

impl TeamChange {
    /// Whether it is about the lead, and the chat that it is about.
    fn about<'a>(&'a self, asker: &'a str) -> (bool, &'a str) {
        match self {
            Self::Lead(_) => (true, asker),
            Self::Join(invited) => (false, &invited.address),
        }
    }
}

#[derive(PartialEq, Eq)]
struct Transfer {
    link: Option<Link>,
    project: Project,
    /// It belongs to another project until then.
    joins: bool,
    created: u64,
    previous: Option<(String, u64)>,
}

impl Core {
    /// `project` is the one to lead.
    fn transfer(&self, address: &str, link: Option<Link>, project: Project) -> Result<Transfer> {
        self.require_herdr()?;
        let terminal = self.terminals.get(address).context("this chat is gone")?;
        if self.requests.values().any(|asked| {
            asked.from_plan.is_some()
                && asked.request.outcome.is_open()
                && self.would_wait_for_itself(&terminal.party(), &asked.request.to)
        }) {
            bail!("A plan is waiting for your advice. Answer before taking the lead.");
        }
        let current = terminal.project.as_deref();
        let joins = current.context("open this chat in a local project")? != project.id();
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
                && start.project.as_deref() == Some(project.id())
                && start.seat == Some(Seat::ProjectManager)
        }) {
            bail!("A project manager is starting. Wait for it and ask again.");
        }
        let previous = self
            .hub
            .managers
            .get(project.id())
            .and_then(|old| Some((old.clone(), self.terminals.get(old)?.record.created_ms)));
        if joins {
            self.check_may_move(address)?;
        }
        Ok(Transfer {
            link,
            project,
            joins,
            created: terminal.record.created_ms,
            previous,
        })
    }

    fn adopt(&mut self, address: &str, transfer: Transfer) -> Result<()> {
        if transfer.joins {
            self.join(address, &transfer.project)?;
            self.hub.managers.retain(|_, leader| leader != address);
        }
        let terminal = self.terminals.get(address);
        let party = terminal.context("this chat is gone")?.party();
        if let Some(link) = transfer.link {
            self.link(address, link);
        }
        self.hub
            .adopted
            .insert(address.to_owned(), transfer.created);
        self.take_seat(transfer.project.id(), Seat::ProjectManager, party, false);
        Ok(())
    }

    pub(crate) fn lead_project(
        &mut self,
        caller: &Caller,
        call: &LeadProject,
        now_ms: u64,
    ) -> Result<Option<String>> {
        self.require_herdr()?;
        let choice = call.terminal.as_deref();
        let (directory, own) = self.place_of(caller, None)?;
        let project = match &call.folder {
            Some(folder) => self.project_in(&directory, folder)?,
            None => own.clone(),
        };
        let (address, link) = match caller {
            Caller::Agent(address) => {
                if choice.is_some_and(|chosen| chosen != address) {
                    bail!(
                        "This chat is in {address}. It cannot take the lead from another terminal."
                    );
                }
                if self.adopted_manager(caller) && project == own {
                    return Ok(None);
                }
                // Only the user knows for certain which chat of a service they look at.
                (address.clone(), self.hub.chats.get(address).cloned())
            }
            Caller::Assistant { name, chat, .. } => {
                let chat = chat.clone();
                let mut link = Link {
                    chat: chat.context("Ask again with the current Intendo tools.")?,
                    project: own.id().into(),
                    cli: name.clone(),
                    created_ms: 0,
                };
                match self.choose_chat(&link, choice) {
                    Ok(address) => {
                        let terminal = self.terminals.get(&address);
                        let terminal = terminal.context("this chat is gone")?;
                        link.created_ms = terminal.record.created_ms;
                        (address, Some(link))
                    }
                    Err(directions) => return Ok(Some(directions)),
                }
            }
            Caller::Editor => bail!("Ask in the chat that should lead."),
        };
        let transfer = self.transfer(&address, link, project)?;
        if transfer.previous.is_none() && transfer.link.is_none() && !transfer.joins {
            self.adopt(&address, transfer)?;
            self.advance(now_ms);
            return Ok(None);
        }
        let background = transfer.link.is_some();
        self.ask_user(
            &address,
            Tool::LeadProject,
            TeamChange::Lead(transfer),
            now_ms,
        );
        let again = if background {
            "If the CLI service restarts, ask to lead again."
        } else {
            "If it is missing, the user has to start this CLI again in the same terminal and resume this conversation."
        };
        Ok(Some(format!(
            "You do not lead yet. Ask the user to confirm in Intendo within five minutes. After approval call `my_work`. {again}"
        )))
    }

    pub(super) fn ask_to_join(&mut self, leader: &str, invited: Invitation, now_ms: u64) {
        self.ask_user(leader, Tool::NameAgent, TeamChange::Join(invited), now_ms);
    }

    fn ask_user(&mut self, address: &str, tool: Tool, change: TeamChange, now_ms: u64) {
        let is_asked = |asked: &Asked| {
            asked.address == address
                && asked.change.as_ref() == Some(&change)
                && asked.until_ms.is_none_or(|until| now_ms < until)
        };
        if self.permissions.values().any(is_asked) {
            return;
        }
        // Whoever asks again means something else now. The user must not answer the old one.
        self.permissions.retain(|_, asked| {
            let old = asked.change.as_ref();
            old.is_none_or(|old| old.about(&asked.address) != change.about(address))
        });
        let terminal = self.terminals.get(address);
        let title = terminal.map(|terminal| terminal.chat_title());
        let id = self.next_ticket().0;
        self.permissions.insert(
            id,
            Asked {
                address: address.to_owned(),
                tool: tool.name().into(),
                detail: title.unwrap_or_default(),
                until_ms: None,
                was_blocked: false,
                change: Some(change),
            },
        );
        self.advance(now_ms);
    }

    /// Relative to the folder of the caller, as a person would say it.
    fn project_in(&mut self, directory: &Path, folder: &Path) -> Result<Project> {
        let folder = directory.join(folder);
        if !folder.is_dir() {
            bail!(
                "there is no folder {}. Give the full path of a folder of the project",
                folder.display()
            );
        }
        Ok(self.projects.of(&folder))
    }

    /// The user looks for the question in the window of the project that it is about.
    pub(super) fn wants_to_lead(&self, address: &str, project: &Project) -> bool {
        self.permissions.values().any(|asked| {
            let change = asked.change.as_ref();
            asked.address == address
                && matches!(change, Some(TeamChange::Lead(wanted)) if wanted.project == *project)
        })
    }

    pub(super) fn is_asked_about(&self, address: &str) -> bool {
        self.permissions.values().any(|asked| match &asked.change {
            Some(TeamChange::Lead(_)) => asked.address == address,
            Some(TeamChange::Join(invited)) => invited.address == address,
            None => false,
        })
    }

    /// In words as it is now: a new chat gets its title while the user reads this.
    fn describe(&self, address: &str, title: &str, change: &TeamChange) -> String {
        match change {
            TeamChange::Lead(transfer) => self.describe_transfer(address, title, transfer),
            TeamChange::Join(invited) => self.describe_invitation(invited),
        }
    }

    fn describe_invitation(&self, invited: &Invitation) -> String {
        let Some(terminal) = self.terminals.get(&invited.address) else {
            return "That chat is gone.".to_owned();
        };
        let Invitation { address, name, .. } = invited;
        let called = match name.is_empty() {
            true => String::new(),
            false => format!(" as {name}"),
        };
        format!(
            "Let the chat “{}” in {address} join{called}? {}",
            terminal.chat_title(),
            what_joining_means(terminal, &invited.project)
        )
    }

    fn describe_transfer(&self, address: &str, title: &str, transfer: &Transfer) -> String {
        let mut parts = Vec::new();
        if transfer.link.is_some()
            && let Some(terminal) = self.terminals.get(address)
        {
            let shown = terminal.chat_title();
            // Either it has got a title, or the user went to another chat of that service.
            parts.push(match shown == title {
                true => format!("Allow the chat shown in {address} “{shown}” to lead?"),
                false => format!(
                    "Allow the chat “{title}” to lead? {address}, where it asked, shows “{shown}” \
                     now."
                ),
            });
        }
        if transfer.joins
            && let Some(terminal) = self.terminals.get(address)
        {
            parts.push(what_joining_means(terminal, &transfer.project));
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
            until_ms: Some(now_ms.saturating_add(ask.seconds.saturating_mul(1_000))),
            was_blocked: false,
            change: None,
        };
        self.permissions.insert(ticket.0, asked);
        self.advance(now_ms);
        Ok(ticket)
    }

    pub fn answer_permission(&mut self, answer: AnswerPermission, now_ms: u64) -> Result<()> {
        let asked = self
            .permissions
            .remove(&answer.id)
            .context("nothing waits for that answer any more")?;
        let expired = asked.until_ms.is_some_and(|until| now_ms >= until);
        let done = match asked.change {
            None if expired => {
                self.permitted(answer.id, None);
                Err(anyhow!("The request expired. Ask again in the chat."))
            }
            None => {
                self.permitted(answer.id, Some(answer.allow));
                Ok(())
            }
            Some(_) if answer.allow && expired => {
                Err(anyhow!("The request expired. Ask again in the chat."))
            }
            Some(TeamChange::Lead(transfer)) if answer.allow => {
                self.let_lead(&asked.address, transfer)
            }
            Some(TeamChange::Lead(_)) => Ok(()),
            Some(TeamChange::Join(invited)) => {
                self.answer_invitation(&asked.address, invited, answer.allow)
            }
        };
        self.advance(now_ms);
        done
    }

    fn let_lead(&mut self, address: &str, transfer: Transfer) -> Result<()> {
        let now = self.transfer(address, transfer.link.clone(), transfer.project.clone());
        if now.ok().as_ref() != Some(&transfer) {
            bail!("The chats changed since. Ask again in the chat.");
        }
        self.adopt(address, transfer)
    }

    fn answer_invitation(&mut self, leader: &str, invited: Invitation, allow: bool) -> Result<()> {
        let Invitation { address, name, .. } = &invited;
        let known_as = if name.is_empty() { address } else { name };
        if !allow {
            let refused = format!("The user did not let {address} join the project.");
            self.user_did(invited.project.id(), refused);
            return Ok(());
        }
        self.check_invitation(leader, &invited)?;
        let joined = format!("The user let {address} join the project. It is called {known_as}.");
        self.join(address, &invited.project)?;
        self.call_it(address, name.clone(), invited.part.clone())?;
        self.user_did(invited.project.id(), joined);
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
            .is_some_and(|asked| asked.change.is_none())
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
            let went_on = asked.change.is_none()
                && asked.was_blocked
                && matches!(activity, Some(Activity::Working | Activity::Stopped));
            if asked.until_ms.is_some_and(|until| now_ms >= until) || went_on {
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
        let next = self
            .permissions
            .values()
            .filter_map(|asked| asked.until_ms)
            .min();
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
        self.permissions.retain(|_, asked| match &asked.change {
            Some(TeamChange::Lead(transfer)) => {
                let link = transfer.link.as_ref();
                link.is_none_or(|link| link.chat.program != program)
            }
            Some(TeamChange::Join(_)) | None => true,
        });
        self.advance(now_ms);
    }

    /// What an agent needs the user for, the most pressing first.
    pub(super) fn need_of(&mut self, address: &str, now_ms: u64) -> Option<Need> {
        let permission = self
            .permissions
            .iter_mut()
            .find(|(_, asked)| asked.address == address);
        if let Some((&id, asked)) = permission {
            if asked.until_ms.is_none() {
                let until = now_ms.saturating_add(TEAM_LIMIT_MS);
                asked.until_ms = Some(until);
                self.wake_at(until);
            }
            let asked = self.permissions.get(&id)?;
            return Some(Need::Permission(Permission {
                id,
                tool: asked.tool.clone(),
                detail: match &asked.change {
                    Some(change) => self.describe(address, &asked.detail, change),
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
