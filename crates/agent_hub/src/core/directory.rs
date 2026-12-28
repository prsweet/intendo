//! Who is there: the running agents of a project, and those saved for it.

use std::collections::{BTreeMap, BTreeSet};

use agent_files::{AgentFile, Program};
use agent_hub_client::{Agent, AgentStatus, Need, Project, RunningIn, SavedAgent};
use agent_launch::is_same_name;
use hc_client::TerminalRecord;

use super::terminals::{Activity, StopReport, Terminal};
use super::{Caller, Core};

/// Names the saved agent that a terminal was started from.
pub const SAVED_AS_LABEL: &str = "intendo.agent";
/// Marks what the hub started, see [`Starter`].
const STARTED_BY_LABEL: &str = "intendo.started-by";
const USER: &str = "editor";
const ASSISTANT: &str = "chat:";

const MAX_PURPOSE_CHARS: usize = 200;

/// Who asked the hub to start a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Starter {
    User,
    /// By its address.
    Agent(String),
    /// A chat outside of our terminals, by the name of its CLI.
    Assistant(String),
}

impl Starter {
    /// `None` if the hub did not start it.
    pub(super) fn of(record: &TerminalRecord) -> Option<Self> {
        let by = record.labels.get(STARTED_BY_LABEL)?;
        Some(match by.strip_prefix(ASSISTANT) {
            Some(name) => Self::Assistant(name.to_owned()),
            None if by == USER => Self::User,
            None if Some(by) == record.parent.as_ref() => Self::Agent(by.clone()),
            // An older hub wrote only the name.
            None => Self::Assistant(by.clone()),
        })
    }

    pub(super) fn label(&self) -> (String, String) {
        let by = match self {
            Self::User => USER.to_owned(),
            Self::Agent(address) => address.clone(),
            Self::Assistant(name) => format!("{ASSISTANT}{name}"),
        };
        (STARTED_BY_LABEL.to_owned(), by)
    }
}

impl From<&Caller> for Starter {
    fn from(caller: &Caller) -> Self {
        match caller {
            Caller::Editor => Self::User,
            Caller::Agent(address) => Self::Agent(address.clone()),
            Caller::Assistant { name, .. } => Self::Assistant(name.clone()),
        }
    }
}

/// An agent and the folder in which it may be changing files that others get.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worker {
    pub party: agent_hub_client::Party,
    pub created_ms: u64,
    pub project: String,
    pub directory: std::path::PathBuf,
    pub is_working: bool,
}

impl Terminal {
    fn saved_as(&self) -> Option<&String> {
        self.record.labels.get(SAVED_AS_LABEL)
    }
}

impl Core {
    pub fn workers(&self) -> Vec<Worker> {
        self.agents()
            .filter(|terminal| {
                let role = self.role_of(&terminal.record.address);
                self.was_adopted(&terminal.record.address)
                    || role.is_none_or(|role| role.may_change_files() && !role.has_a_copy())
            })
            .filter_map(|terminal| {
                Some(Worker {
                    party: terminal.party(),
                    created_ms: terminal.record.created_ms,
                    project: terminal.runs_in.clone()?,
                    directory: terminal.directory().to_owned(),
                    is_working: matches!(
                        terminal.activity(),
                        Activity::Working | Activity::NeedsUser
                    ),
                })
            })
            .collect()
    }

    fn agents(&self) -> impl Iterator<Item = &Terminal> {
        self.terminals
            .values()
            .filter(|terminal| self.is_running_agent(terminal))
    }

    pub(super) fn is_running_agent(&self, terminal: &Terminal) -> bool {
        terminal.is_agent()
            || (terminal.is_live()
                && !terminal.is_ending
                && self.has_tools(&terminal.record.address)
                && (terminal.need.is_some() || self.was_adopted(&terminal.record.address)))
    }

    pub(super) fn agents_in(&self, project: &Project) -> Vec<Agent> {
        let mut terminals = self
            .agents()
            .filter(|terminal| {
                terminal.project.as_deref() == Some(project.id())
                    || self.wants_to_lead(&terminal.record.address, project)
            })
            .collect::<Vec<_>>();
        terminals.sort_by_key(|terminal| terminal.record.created_ms);
        terminals
            .into_iter()
            .map(|terminal| {
                let name = terminal.party().name;
                let saved = terminal
                    .saved_as()
                    .and_then(|saved_as| self.find_saved(project.id(), saved_as))
                    .or_else(|| self.find_saved(project.id(), &name));
                Agent {
                    created_ms: terminal.record.created_ms,
                    address: terminal.record.address.clone(),
                    saved_as: terminal.saved_as().cloned(),
                    cli: terminal.cli().map(|cli| cli.id.to_owned()),
                    purpose: terminal
                        .part()
                        .cloned()
                        .or_else(|| saved.and_then(purpose_of)),
                    // What it needs the user for counts, whatever it reports itself.
                    status: match (&terminal.need, terminal.activity()) {
                        (Some(need), _) => AgentStatus::NeedsUser(need.clone()),
                        (None, Activity::Working) => AgentStatus::Working,
                        (None, Activity::NeedsUser) => AgentStatus::NeedsUser(Need::Screen),
                        (None, Activity::Stopped) if terminal.stop == StopReport::AtLimit => {
                            AgentStatus::AtLimit
                        }
                        (None, Activity::Stopped) if terminal.has_error() => AgentStatus::Error,
                        (None, Activity::Stopped) => AgentStatus::Idle,
                        (None, Activity::Unknown) => AgentStatus::Unknown,
                    },
                    // A permission or question can arrive without changing the terminal's status.
                    needs_user_since_ms: match (&terminal.need, terminal.activity()) {
                        (None | Some(Need::Screen), Activity::NeedsUser) => {
                            terminal.record.status_ms
                        }
                        (None, Activity::Stopped)
                            if terminal.has_error() && terminal.stop != StopReport::AtLimit =>
                        {
                            terminal.record.status_ms
                        }
                        _ => None,
                    },
                    parent: terminal.record.parent.clone(),
                    directory: terminal.directory().to_owned(),
                    has_tools: self.has_tools(&terminal.record.address),
                    waits_for: terminal
                        .waits_for()
                        .filter(|address| self.terminals.contains_key(*address))
                        .cloned(),
                    seat: self.seat_of(&terminal.record.address),
                    is_elsewhere: terminal.runs_in.as_deref() != Some(project.id()),
                    name,
                }
            })
            .collect()
    }

    /// Everybody, project by project.
    pub fn running(&mut self) -> Vec<RunningIn> {
        let directories = self.agents().map(|terminal| terminal.home().to_owned());
        let projects = directories
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter_map(|directory| self.projects.live(&directory))
            .map(|project| (project.root().to_owned(), project))
            .collect::<BTreeMap<_, _>>();
        projects
            .into_iter()
            .map(|(root, project)| RunningIn {
                agents: self.agents_in(&project),
                root,
            })
            .filter(|project| !project.agents.is_empty())
            .collect()
    }

    pub(super) fn saved_in(&self, project: &str) -> Vec<SavedAgent> {
        let files = self.files.get(project);
        let agents = files
            .map(|files| files.agents.as_slice())
            .unwrap_or_default();
        agents
            .iter()
            .map(|agent| {
                let (cli, model, effort) = match &agent.program {
                    Program::Cli { id, model, effort } => {
                        (Some(id.clone()), model.clone(), effort.clone())
                    }
                    Program::Command(command) => (
                        agent_launch::agent_for_command(command).map(|cli| cli.id.to_owned()),
                        None,
                        None,
                    ),
                };
                SavedAgent {
                    name: agent.name.clone(),
                    cli,
                    model,
                    effort,
                    purpose: purpose_of(agent),
                    for_all_projects: agent.for_all_projects,
                }
            })
            .collect()
    }

    pub(super) fn find_saved(&self, project: &str, name: &str) -> Option<&AgentFile> {
        let files = self.files.get(project)?;
        files
            .agents
            .iter()
            .find(|agent| is_same_name(&agent.name, name))
    }

    /// The address of the agent that `name` means: its address, its name, or
    /// the saved agent it was started from. Of several, one that is free.
    pub(super) fn find_running(&self, project: &str, name: &str) -> Option<String> {
        self.agents()
            .filter(|terminal| terminal.project.as_deref() == Some(project))
            .filter_map(|terminal| {
                let is_called_so = is_same_name(&terminal.party().name, name)
                    || terminal.record.address.eq_ignore_ascii_case(name);
                let is_saved_so = terminal
                    .saved_as()
                    .is_some_and(|saved_as| is_same_name(saved_as, name));
                if !is_called_so && !is_saved_so {
                    return None;
                }
                let busy = match terminal.activity() {
                    Activity::Stopped => 0,
                    Activity::Unknown => 1,
                    Activity::Working => 2,
                    Activity::NeedsUser => 3,
                };
                let waiting = terminal.messages.len() + usize::from(terminal.current.is_some());
                Some(((!is_called_so, waiting, busy), &terminal.record.address))
            })
            .min()
            .map(|(_, address)| address.clone())
    }

    /// Names are unique only within a project, so an agent of another one has to be meant by
    /// its address.
    pub(super) fn address_anywhere(&self, address: &str) -> Option<String> {
        let mut agents = self.agents().filter(|terminal| terminal.project.is_some());
        let found = agents.find(|it| it.record.address.eq_ignore_ascii_case(address))?;
        Some(found.record.address.clone())
    }

    pub(super) fn nobody_called(&self, project: &Project, name: &str) -> String {
        let mut names = self
            .agents()
            .filter(|terminal| terminal.project.as_deref() == Some(project.id()))
            .map(|terminal| terminal.party().name)
            .chain(
                self.saved_in(project.id())
                    .into_iter()
                    .map(|agent| agent.name),
            )
            .collect::<Vec<_>>();
        names.sort();
        names.dedup();
        match names.is_empty() {
            true => format!("no agent is called {name}, and this project has no others"),
            false => format!(
                "no agent in this project is called {name}. There are: {}",
                names.join(", ")
            ),
        }
    }

    pub(super) fn nobody_saved_called(&self, project: &str, name: &str) -> String {
        let saved = self.saved_in(project);
        let names = saved.iter().map(|agent| agent.name.as_str());
        match saved.is_empty() {
            true => format!("no agent is saved as {name}, and nothing is saved yet"),
            false => format!(
                "no agent is saved as {name}. Saved: {}",
                names.collect::<Vec<_>>().join(", ")
            ),
        }
    }
}

/// What an agent is for, in the words of the person who saved it, so that
/// others can pick the right one.
fn purpose_of(agent: &AgentFile) -> Option<String> {
    let description = agent.description.trim();
    let instructions = agent
        .instructions
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let parts = [description, instructions.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty() && !is_same_name(&agent.name, part))
        .collect::<Vec<_>>();
    (!parts.is_empty()).then(|| util::truncate_and_trailoff(&parts.join(". "), MAX_PURPOSE_CHARS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whoever_started_a_program_is_known_again_by_its_labels() {
        let started = |by: Option<String>, parent: Option<&str>| {
            let mut record = TerminalRecord {
                parent: parent.map(str::to_owned),
                ..TerminalRecord::default()
            };
            let label = by.map(|by| (STARTED_BY_LABEL.to_owned(), by));
            record.labels.extend(label);
            Starter::of(&record)
        };
        let agent = Starter::Agent("t1".into());
        // Nobody takes a chat that calls itself so for the user.
        let assistant = Starter::Assistant(USER.into());
        for (starter, parent) in [
            (Starter::User, None),
            (agent, Some("t1")),
            (assistant, None),
        ] {
            let (_, by) = starter.label();
            assert_eq!(started(Some(by), parent), Some(starter));
        }
        assert_eq!(started(None, Some("t1")), None);
        // As an older hub wrote it.
        let codex = Starter::Assistant("codex".into());
        assert_eq!(started(Some("codex".into()), None), Some(codex));
    }
}
