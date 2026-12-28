//! Which project a chat of the user's own belongs to. That is the project of the folder that
//! it runs in, unless the user took it into another one: people start their chats in their
//! home folder too. Its rules, history, memory and requests are those of the project that it
//! belongs to. What it changes stays where it runs, and it may write nowhere else than before.

use std::collections::BTreeMap;
use std::path::Path;

use agent_hub_client::{Project, Seat};
use anyhow::{Context as _, Result, bail};
use hc_client::TerminalRecord;
use util::paths::PathExt as _;

use super::terminals::{Terminal, directory_of};
use super::{Core, Effect};

/// The top folder of the project that the user took a chat into.
const PROJECT_LABEL: &str = "intendo.project";

/// A chat of another project that whoever leads this one wants to have in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Invitation {
    pub(super) address: String,
    pub(super) created_ms: u64,
    pub(super) name: String,
    pub(super) project: Project,
    /// Its name and its part.
    pub(super) labels: BTreeMap<String, String>,
}

/// The projects of a terminal, `None` on another machine, whose folders mean nothing here.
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
        let runs_in = self.projects.of(directory_of(record)).id().to_owned();
        // A project that was deleted has no chats, so they go back to their folders.
        let joined = joined(record).filter(|root| root.is_dir());
        let belongs_to = joined.map(|root| self.projects.of(root).id().to_owned());
        Places {
            belongs_to: Some(belongs_to.unwrap_or_else(|| runs_in.clone())),
            runs_in: Some(runs_in),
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
        let name = terminal.context("the terminal is gone")?.party().name;
        let is_it = |party: &agent_hub_client::Party| party.address.as_deref() == Some(address);
        let open = self.requests.values().map(|saved| &saved.request);
        let mut open = open.filter(|request| request.outcome.is_open());
        if let Some(open) = open.find(|request| is_it(&request.from) || is_it(&request.to)) {
            bail!(
                "{name} still has request {} open in its project. Wait until it is answered",
                open.id
            );
        }
        let mut plans = self.plans.values().map(|saved| &saved.plan);
        if let Some(plan) = plans.find(|plan| is_it(&plan.by) && plan.state.is_open()) {
            bail!(
                "{name} still leads plan {} in its project. It has to be done or cancelled first",
                plan.id
            );
        }
        Ok(())
    }

    /// Asked for again when the user answers, as both chats may have changed by then.
    pub(super) fn check_invitation(&self, leader: &str, invited: &Invitation) -> Result<()> {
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
        self.check_may_move(&invited.address)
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
pub(super) fn what_joining_means(runs_in: &Path, root: &Path) -> String {
    let name = |path: &Path| match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.display().to_string(),
    };
    format!(
        "It runs in {} and would belong to {} then, with its history, memory and requests. The \
         folder it runs in stays the same.",
        runs_in.compact().display(),
        name(root)
    )
}
