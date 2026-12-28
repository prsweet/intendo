//! What the user calls their own chats, and what each is there for. Both are labels of its
//! terminal: Herdr keeps them when the window is closed or the computer starts again, and
//! they mean the same whichever CLI runs there.

use agent_hub_client::{NAME_LABEL, NameAgent, Named, Seat};
use anyhow::{Context as _, Result, bail};

use super::membership::Invitation;
use super::terminals::Terminal;
use super::{Caller, Core};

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
                // Somebody may be called by the address of another one.
                let found = self
                    .address_anywhere(&call.agent)
                    .or_else(|| self.find_running(project.id(), &call.agent));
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
        let name = in_one_line(&call.name, MAX_NAME_CHARS, "name")?;
        let here = terminal.part().filter(|_| project.is_none());
        let part = call.part.as_ref().or(here).cloned().unwrap_or_default();
        let part = in_one_line(&part, MAX_PART_CHARS, "part")?;
        if let (Some(project), Caller::Agent(leader)) = (project, caller) {
            if call.leaves {
                bail!("{} is not in this project", call.agent);
            }
            let invitation = Invitation {
                created_ms: terminal.record.created_ms,
                address: address.clone(),
                name,
                part,
                project,
            };
            self.check_invitation(leader, &invitation)?;
            self.ask_to_join(leader, invitation, now_ms);
            return self.named(&address, true);
        }
        if call.leaves {
            self.leave_project(&address)?;
            // They were for this project.
            self.call_it(&address, String::new(), String::new())?;
        } else {
            if let Some(project) = &terminal.project {
                self.check_name(project, &address, &name)?;
            }
            self.call_it(&address, name, part)?;
        }
        self.named(&address, false)
    }

    pub(super) fn call_it(&mut self, address: &str, name: String, part: String) -> Result<()> {
        let part = if name.is_empty() { String::new() } else { part };
        let labels = [(NAME_LABEL.to_owned(), name), (PART_LABEL.to_owned(), part)];
        self.label(address, labels.into())
    }

    /// A name means one chat, and is never the address of another.
    pub(super) fn check_name(&self, project: &str, address: &str, name: &str) -> Result<()> {
        if name.is_empty() {
            return Ok(());
        }
        let running = self.find_running(project, name);
        let running = running.or_else(|| self.address_anywhere(name));
        if running.is_some_and(|found| found != address) || self.find_saved(project, name).is_some()
        {
            bail!("somebody in this project is called {name} already");
        }
        Ok(())
    }

    fn named(&self, address: &str, waits_for_user: bool) -> Result<Named> {
        let terminal = self.terminals.get(address);
        Ok(Named {
            party: terminal.context("the terminal is gone")?.party(),
            waits_for_user,
        })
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

    /// Who whoever leads can give work to, as the user said it.
    pub(super) fn team_of(&self, address: &str) -> Option<String> {
        if self.seat_of(address) != Some(Seat::ProjectManager) {
            return None;
        }
        let project = self.terminals.get(address)?.project.as_ref();
        let others = self.terminals.iter().filter(|(other, terminal)| {
            *other != address && terminal.is_live() && terminal.project.as_ref() == project
        });
        let named = others.filter_map(|(_, terminal)| {
            let part = terminal.part();
            let part = part.map_or_else(String::new, |part| format!(": {part}"));
            Some(format!("- {}{part}", terminal.given_name()?))
        });
        let named = named.collect::<Vec<_>>();
        (!named.is_empty()).then(|| {
            format!(
                "Chats of the user's own that know this project and that you can ask by name:\n{}",
                named.join("\n")
            )
        })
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
