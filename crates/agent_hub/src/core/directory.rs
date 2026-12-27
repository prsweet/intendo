//! Who is there: the running agents of a project, and those saved for it.

use agent_files::{AgentFile, Program};
use agent_hub_client::{Agent, AgentStatus, Need, Project, SavedAgent};
use agent_launch::is_same_name;

use super::Core;
use super::terminals::{Activity, StopReport, Terminal};

/// Names the saved agent that a terminal was started from.
pub const SAVED_AS_LABEL: &str = "intendo.agent";
/// Marks what the hub started, with who asked for it.
pub const STARTED_BY_LABEL: &str = "intendo.started-by";
pub const STARTED_BY_USER: &str = "editor";

const MAX_PURPOSE_CHARS: usize = 200;

/// An agent and the folder in which it may be changing files that others get.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worker {
    pub party: agent_hub_client::Party,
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
                    project: terminal.project.clone()?,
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
        self.terminals.values().filter(|terminal| {
            terminal.is_agent()
                || (terminal.is_live()
                    && !terminal.is_ending
                    && self.has_tools(&terminal.record.address)
                    && (terminal.need.is_some() || self.was_adopted(&terminal.record.address)))
        })
    }

    pub(super) fn agents_in(&self, project: &Project) -> Vec<Agent> {
        let mut terminals = self
            .agents()
            .filter(|terminal| terminal.project.as_deref() == Some(project.id()))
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
                    address: terminal.record.address.clone(),
                    saved_as: terminal.saved_as().cloned(),
                    cli: terminal.cli().map(|cli| cli.id.to_owned()),
                    purpose: saved.and_then(purpose_of),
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
                    parent: terminal.record.parent.clone(),
                    directory: terminal.directory().to_owned(),
                    has_tools: self.has_tools(&terminal.record.address),
                    waits_for: terminal
                        .waits_for()
                        .filter(|address| self.terminals.contains_key(*address))
                        .cloned(),
                    seat: self.seat_of(&terminal.record.address),
                    name,
                }
            })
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
