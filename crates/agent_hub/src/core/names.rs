//! What the user calls their own chats, and what each is there for. Both are labels of its
//! terminal: Herdr keeps them when the window is closed or the computer starts again, and
//! they mean the same whichever CLI runs there.

use std::collections::BTreeMap;

use agent_hub_client::{NameAgent, Party, Seat};
use anyhow::{Context as _, Result, bail};

use super::terminals::Terminal;
use super::{Caller, Core, Effect};

const NAME_LABEL: &str = "intendo.name";
const PART_LABEL: &str = "intendo.part";

/// It has to fit into a row of the sidebar.
const MAX_NAME_CHARS: usize = 40;
const MAX_PART_CHARS: usize = 200;

impl Terminal {
    pub(super) fn given_name(&self) -> Option<&String> {
        self.record.labels.get(NAME_LABEL)
    }

    /// What it does for the project, in the words of the user.
    pub(super) fn part(&self) -> Option<&String> {
        self.record.labels.get(PART_LABEL)
    }
}

impl Core {
    /// Without a name it is called by its address again.
    pub fn name_agent(&mut self, caller: &Caller, call: &NameAgent) -> Result<Party> {
        self.require_herdr()?;
        let address = match caller {
            Caller::Editor => call.agent.clone(),
            Caller::Agent(_) | Caller::Assistant { .. } => {
                let (_, project) = self.place_of(caller, None)?;
                let found = self.find_running(project.id(), &call.agent);
                found.with_context(|| self.nobody_called(&project, &call.agent))?
            }
        };
        let terminal = self.terminals.get(&address);
        let terminal = terminal.with_context(|| format!("{address} is not there any more"))?;
        if self.role_of(&address).is_some() && !self.was_adopted(&address) {
            bail!(
                "{} was started by Intendo and keeps its name. Only a chat of the user's own can \
                 be given one",
                terminal.party().name
            );
        }
        let name = in_one_line(&call.name, MAX_NAME_CHARS, "name")?;
        let part = in_one_line(
            call.part.as_deref().unwrap_or_default(),
            MAX_PART_CHARS,
            "part",
        )?;
        if let Some(project) = terminal.project.as_deref().filter(|_| !name.is_empty()) {
            let running = self.find_running(project, &name);
            if running.is_some_and(|found| found != address)
                || self.find_saved(project, &name).is_some()
            {
                bail!("somebody in this project is called {name} already");
            }
        }
        let part = if name.is_empty() { String::new() } else { part };
        let labels = BTreeMap::from([(NAME_LABEL.to_owned(), name), (PART_LABEL.to_owned(), part)]);
        let terminal = self.terminals.get_mut(&address);
        let terminal = terminal.context("the terminal is gone")?;
        for (label, value) in &labels {
            match value.is_empty() {
                true => terminal.record.labels.remove(label),
                false => terminal.record.labels.insert(label.clone(), value.clone()),
            };
        }
        let party = terminal.party();
        self.effects.push(Effect::Label { address, labels });
        self.has_changed = true;
        Ok(party)
    }

    /// Who a chat of the user's own is in the team.
    pub(super) fn standing_in_team(&self, address: &str) -> Option<String> {
        let terminal = self.terminals.get(address)?;
        let name = terminal.given_name()?;
        let part = terminal.part();
        let part = part.map_or_else(String::new, |part| format!(" Your part: {part}."));
        let leader = self.hub.managers.get(terminal.project.as_ref()?);
        let leader = leader.filter(|leader| self.seat_of(leader) == Some(Seat::ProjectManager));
        let leader = match leader.and_then(|leader| self.terminals.get(leader)) {
            Some(leader) if leader.record.address == address => " You lead the project.".to_owned(),
            Some(leader) => format!(" {} leads the project.", leader.party().name),
            None => String::new(),
        };
        Some(format!("You are called {name} here.{part}{leader}"))
    }
}

fn in_one_line(text: &str, max_chars: usize, what: &str) -> Result<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.trim_end_matches('.');
    if text.chars().count() > max_chars {
        bail!("the {what} is longer than {max_chars} characters");
    }
    Ok(text.to_owned())
}
