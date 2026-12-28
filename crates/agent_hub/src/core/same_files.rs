use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use agent_hub_client::Overlap;

use super::{Core, SavedRequest, Terminal, TerminalId, Worker};

impl Worker {
    pub fn author(&self) -> Option<TerminalId> {
        Some(TerminalId {
            address: self.party.address.clone()?,
            created_ms: self.created_ms,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edits {
    /// For list_agents, including changes between branches.
    pub overlaps: Vec<Overlap>,
    /// Only uncommitted files, including those changed by just one chat.
    pub by_chat: BTreeMap<TerminalId, BTreeSet<PathBuf>>,
}

impl Edits {
    pub fn is_empty(&self) -> bool {
        self.overlaps.is_empty() && self.by_chat.is_empty()
    }
}

impl Core {
    fn chat_here(&self, address: &str) -> Option<&Terminal> {
        let terminal = self.terminals.get(address)?;
        (self.is_running_agent(terminal) && self.plan_of_seat(address).is_none())
            .then_some(terminal)
    }

    fn others_here<'a>(
        &'a self,
        terminal: &'a Terminal,
        edits: &'a Edits,
    ) -> impl Iterator<Item = (String, &'a BTreeSet<PathBuf>)> {
        edits.by_chat.iter().filter_map(move |(author, files)| {
            let other = self.chat_here(&author.address)?;
            (author.address != terminal.record.address
                && author.created_ms == other.record.created_ms
                && other.directory() == terminal.directory()
                && other.runs_in == terminal.runs_in)
                .then(|| (other.party().name, files))
        })
    }

    pub(super) fn files_to_leave_alone(&self, address: &str) -> Option<String> {
        let terminal = self.chat_here(address)?;
        let edits = self.edits.get(terminal.runs_in.as_ref()?)?;
        let lines = self
            .others_here(terminal, edits)
            .map(|(name, files)| {
                let files = listed(files.iter().map(|file| file.display().to_string()));
                format!("{name} has uncommitted changes in {files}. Ask {name} before editing.")
            })
            .collect::<Vec<_>>();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    pub(super) fn shared_files(&self, saved: &SavedRequest) -> Option<String> {
        let request = &saved.request;
        let address = request.to.address.as_ref()?;
        let terminal = self.chat_here(address)?;
        if !saved.asked_of(terminal)
            || terminal.runs_in.as_ref() != Some(&request.project)
            || request
                .from
                .address
                .as_deref()
                .is_some_and(|asker| self.plan_of_seat(asker).is_some())
        {
            return None;
        }
        let edits = self.edits.get(&request.project)?;
        let files = edits.by_chat.get(&terminal.id())?;
        let mut shared = BTreeMap::<_, Vec<_>>::new();
        for (name, others) in self.others_here(terminal, edits) {
            for path in files.intersection(others) {
                shared.entry(path).or_default().push(name.clone());
            }
        }
        if shared.is_empty() {
            return None;
        }
        let files = listed(
            shared
                .iter()
                .map(|(path, names)| format!("{} (also {})", path.display(), names.join(", "))),
        );
        Some(format!("{} changed {files}.", request.to.name))
    }
}

fn listed(files: impl ExactSizeIterator<Item = String>) -> String {
    const LIMIT: usize = 5;
    let more = files.len().saturating_sub(LIMIT);
    let mut names = files
        .take(LIMIT)
        .map(|name| name.replace(char::is_control, " "))
        .collect::<Vec<_>>()
        .join(", ");
    if more > 0 {
        names.push_str(&format!(" and {more} more"));
    }
    names
}
