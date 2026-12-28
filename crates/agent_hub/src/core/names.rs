//! What the user calls their own chats, and what each is there for. Both are labels of its
//! terminal: Herdr keeps them when the window is closed or the computer starts again, and
//! they mean the same whichever CLI runs there.

use std::collections::BTreeMap;

use agent_hub_client::{NameAgent, Named, Seat};
use anyhow::{Context as _, Result, bail};

use super::membership::Invitation;
use super::terminals::Terminal;
use super::{Caller, Core};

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
    pub fn name_agent(&mut self, caller: &Caller, call: &NameAgent, now_ms: u64) -> Result<Named> {
        self.require_herdr()?;
        let (address, project) = match caller {
            Caller::Editor => (call.agent.clone(), None),
            Caller::Agent(_) | Caller::Assistant { .. } => {
                let (_, project) = self.place_of(caller, None)?;
                let found = self
                    .find_running(project.id(), &call.agent)
                    .or_else(|| self.address_anywhere(&call.agent));
                let found = found.with_context(|| self.nobody_called(&project, &call.agent))?;
                (found, Some(project))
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
        let project = project.filter(|project| terminal.project.as_deref() != Some(project.id()));
        let place = match &project {
            Some(project) => Some(project.id()),
            None => terminal.project.as_deref(),
        };
        let labels = self.labels_for(&address, place, call)?;
        let created_ms = terminal.record.created_ms;
        if let (Some(project), Caller::Agent(leader)) = (project, caller) {
            if call.leaves {
                bail!("{} is not in this project", call.agent);
            }
            self.check_may_move(&address)?;
            let invitation = Invitation {
                address: address.clone(),
                created_ms,
                name: call.name.clone(),
                project,
                labels,
            };
            self.ask_to_join(leader, invitation, now_ms);
        } else {
            if call.leaves {
                self.leave_project(&address)?;
            }
            self.label(&address, labels)?;
            return self.named(&address, false);
        }
        self.named(&address, true)
    }

    fn named(&self, address: &str, waits_for_user: bool) -> Result<Named> {
        let terminal = self.terminals.get(address);
        Ok(Named {
            party: terminal.context("the terminal is gone")?.party(),
            waits_for_user,
        })
    }

    fn labels_for(
        &self,
        address: &str,
        project: Option<&str>,
        call: &NameAgent,
    ) -> Result<BTreeMap<String, String>> {
        let name = in_one_line(&call.name, MAX_NAME_CHARS, "name")?;
        let part = in_one_line(
            call.part.as_deref().unwrap_or_default(),
            MAX_PART_CHARS,
            "part",
        )?;
        if let Some(project) = project.filter(|_| !name.is_empty()) {
            let running = self.find_running(project, &name);
            if running.is_some_and(|found| found != address)
                || self.find_saved(project, &name).is_some()
            {
                bail!("somebody in this project is called {name} already");
            }
        }
        let part = if name.is_empty() { String::new() } else { part };
        Ok([(NAME_LABEL.to_owned(), name), (PART_LABEL.to_owned(), part)].into())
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
