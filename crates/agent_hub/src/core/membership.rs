//! Which project a chat of the user's own belongs to. That is the project of the folder that
//! it runs in, unless the user took it into another one: people start their chats in their
//! home folder too. Its rules, history, memory and requests are those of the project that it
//! belongs to. What it changes stays where it runs, and it may write nowhere else than before.

use std::collections::BTreeMap;
use std::path::Path;

use agent_hub_client::{PROJECT_LABEL, PlanState, Project, Seat};
use anyhow::{Context as _, Result, bail};
use hc_client::TerminalRecord;
use util::paths::PathExt as _;

use super::terminals::{Terminal, directory_of};
use super::{Core, Effect};

/// A chat of another project that whoever leads this one wants to have in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Invitation {
    pub(super) address: String,
    pub(super) created_ms: u64,
    pub(super) name: String,
    pub(super) part: String,
    pub(super) project: Project,
}

/// A folder on another machine or on its way out has no local project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Places {
    pub(super) belongs_to: Option<String>,
    pub(super) runs_in: Option<String>,
}

fn joined(record: &TerminalRecord) -> Option<&Path> {
    let root = record.labels.get(PROJECT_LABEL)?;
    Some(Path::new(root))
}

impl Terminal {
    /// Whether the project that it belongs to is another one than that of its folder.
    pub(super) fn is_elsewhere(&self) -> bool {
        self.project != self.runs_in
    }

    /// Where its project is looked up.
    pub(super) fn home(&self) -> &Path {
        joined(&self.record)
            .filter(|_| self.is_elsewhere())
            .unwrap_or_else(|| self.directory())
    }
}

impl Core {
    pub(super) fn places_of(&mut self, record: &TerminalRecord) -> Places {
        if record.address.contains('/') {
            return Places::default();
        }
        let runs_in = self
            .projects
            .live(directory_of(record))
            .map(|project| project.id().to_owned());
        // A project that was deleted has no chats, so they go back to their folders.
        let joined = joined(record).filter(|root| root.is_dir());
        let belongs_to = joined
            .and_then(|root| self.projects.live(root))
            .map(|project| project.id().to_owned());
        Places {
            belongs_to: belongs_to.or_else(|| runs_in.clone()),
            runs_in,
        }
    }

    /// An empty label is taken away.
    pub(super) fn label(&mut self, address: &str, labels: BTreeMap<String, String>) -> Result<()> {
        let terminal = self.terminals.get(address);
        let mut record = terminal.context("the terminal is gone")?.record.clone();
        for (label, value) in &labels {
            match value.is_empty() {
                true => record.labels.remove(label),
                false => record.labels.insert(label.clone(), value.clone()),
            };
        }
        self.put_terminal(record);
        self.effects.push(Effect::Label {
            address: address.to_owned(),
            labels,
        });
        self.has_changed = true;
        Ok(())
    }

    pub(super) fn join(&mut self, address: &str, project: &Project) -> Result<()> {
        let root = project.root().to_string_lossy().into_owned();
        self.label(address, [(PROJECT_LABEL.to_owned(), root)].into())
    }

    /// Back to the project of its folder.
    pub(super) fn leave_project(&mut self, address: &str) -> Result<()> {
        if self.seat_of(address) == Some(Seat::ProjectManager) {
            bail!("this chat leads the project, so somebody else has to take the lead first");
        }
        self.check_may_move(address)?;
        self.label(address, [(PROJECT_LABEL.to_owned(), String::new())].into())
    }

    /// Whoever waits for it, or is waited for, would never hear from the other again.
    pub(super) fn check_may_move(&self, address: &str) -> Result<()> {
        let terminal = self.terminals.get(address);
        let terminal = terminal.context("the terminal is gone")?;
        let name = terminal.party().name;
        let mut open = self.requests.values();
        if let Some(open) = open.find(|saved| {
            saved.request.outcome.is_open()
                && (saved.asked_by(terminal) || saved.asked_of(terminal))
        }) {
            bail!(
                "{name} still has request {} open in its project. Wait until it is answered",
                open.request.id
            );
        }
        let is_it = |party: &agent_hub_client::Party| party.address.as_deref() == Some(address);
        let mut plans = self.plans.values().map(|saved| &saved.plan);
        if let Some(plan) = plans.find(|plan| {
            is_it(&plan.by) && !matches!(plan.state, PlanState::Done | PlanState::Cancelled)
        }) {
            bail!(
                "{name} still leads plan {} in its project. It has to be done or cancelled first",
                plan.id
            );
        }
        Ok(())
    }

    /// Checked when it is asked for and when the user has answered, as everybody may have
    /// changed by then.
    pub(super) fn check_invitation(&self, leader: &str, invited: &Invitation) -> Result<()> {
        self.require_herdr()?;
        let address = &invited.address;
        let is_there = self.terminals.get(&invited.address).is_some_and(|it| {
            it.is_live() && !it.is_ending && it.record.created_ms == invited.created_ms
        });
        let project = self
            .terminals
            .get(leader)
            .and_then(|it| it.project.as_deref());
        if !is_there
            || project != Some(invited.project.id())
            || self.seat_of(leader) != Some(Seat::ProjectManager)
        {
            bail!("The chats changed since. Ask again in the chat that leads.");
        }
        if self.seat_of(address) == Some(Seat::ProjectManager) {
            bail!("{address} leads another project, which would have nobody then");
        }
        // It would be asked here, and still work with what is known in the other project.
        if !self.has_tools(address) {
            bail!(
                "{address} has no tools of Intendo that are its own, so it would know nothing of \
                 this project. The user can connect its CLI in Intendo and open that chat again. \
                 One that has them from a service, as in OpenCode and Codex, has to answer a \
                 request in its own project first, so that it can be told from the others"
            );
        }
        self.check_name(invited.project.id(), address, &invited.name)?;
        self.check_may_move(address)
    }

    /// What a chat has to know that belongs to another project than its folder does.
    pub(super) fn standing_elsewhere(&self, address: &str) -> Option<String> {
        let terminal = self.terminals.get(address)?;
        if !terminal.is_elsewhere() {
            return None;
        }
        let root = terminal.home().display();
        Some(format!(
            "You belong to the project in {root}, though you run in {}. Its history, memory and \
             requests are the ones you get here. Read its own rules, such as CLAUDE.md or \
             AGENTS.md at its top, as your CLI did not, and give full paths for its files. \
             Intendo can't see who else changes a file that you change there.",
            terminal.directory().display()
        ))
    }
}

/// For the user, who has to know what changes and what doesn't.
pub(super) fn what_joining_means(terminal: &Terminal, project: &Project) -> String {
    let now = match terminal.is_elsewhere() {
        true => format!(" and belongs to {}", terminal.home().compact().display()),
        false => String::new(),
    };
    format!(
        "It runs in {}{now}. It would belong to {} then, with the history, memory and requests of \
         that project. The folder it runs in stays the same.",
        terminal.directory().compact().display(),
        project.root().compact().display()
    )
}
