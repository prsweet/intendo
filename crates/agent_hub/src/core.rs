//! The rules: who can be asked, who may do what in a plan, when a message goes in,
//! and what happens next. No clocks, sockets or processes in here. Everything that
//! happens comes in through a method with the time it happened, and what has to be
//! done about it comes out of [`Core::take_effects`].

mod advice;
mod answer_delivery;
mod appoint;
#[cfg(test)]
mod asking;
mod begin;
mod budget;
mod change;
mod changed;
mod chats;
mod comments;
mod decisions;
mod delivery;
mod directory;
mod drafts;
mod effects;
mod endings;
mod first_words;
#[cfg(test)]
mod flow;
mod handover;
pub(crate) mod history;
mod judging;
mod membership;
mod merging;
mod names;
mod news;
mod open_points;
mod past;
mod permissions;
mod recall;
mod records;
mod requests;
mod results;
mod returns;
mod run;
mod same_files;
mod seats;
mod starts;
mod stops;
mod terminals;
mod tree;
mod try_out;
mod turns;
mod usage;
mod user_chat;
mod work;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use agent_files::AgentFile;
use agent_hub_client::{
    AgentChoice, Chat, FileProblem, InstalledCli, MessageId, NewAgent, Party, Plan, PlanId,
    PointId, Project, ProjectState, RequestId, Role, Rules, RunCommand, STALE, SavedTeam,
};
use anyhow::{Context as _, Result, bail};

pub use agent_hub_client::TerminalId;
pub use answer_delivery::Delivery;
pub use changed::{SHOWN_AT_MOST, SHOWN_IN_THE_CHAT};
pub use directory::Worker;
pub use effects::{Answer, Done, Effect, Job, Merge, Sent, Trial};
pub use merging::StepCheck;
pub use open_points::SavedPoint;
pub use recall::Memories;
pub use records::SavedPlan;
pub(crate) use requests::project_place;
pub use requests::{SavedRequest, Shown};
pub use same_files::Edits;
pub use seats::SavedHub;
pub use starts::{AfterACrash, Launch, Launched, NotLaunched, Program};
pub use terminals::End;
pub use usage::SeatStart;
pub use user_chat::SavedMessage;

use permissions::Asked;
use run::Running;
use starts::Starting;
use terminals::Terminal;

/// Who a call comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Caller {
    /// The agent in this terminal of Herdr.
    Agent(String),
    /// A chat without a terminal of which it is known that it is its own.
    Assistant {
        /// Of the CLI.
        name: String,
        directory: PathBuf,
        chat: Option<Chat>,
    },
    /// The user, through the editor.
    Editor,
}

/// Names something that is on its way: an agent that is being started, a job
/// outside, a question to the user. Counts up from the time the hub began, so
/// that no hub gives out the number of an earlier one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ticket(pub u64);

/// What the user has saved for a project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Files {
    pub agents: Vec<AgentFile>,
    pub teams: Vec<SavedTeam>,
    pub problems: Vec<FileProblem>,
    pub run: RunCommand,
    pub rules: Option<Rules>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ManagersAnswer {
    #[default]
    InTerminal,
    InIntendo,
}

#[cfg_attr(test, derive(Default))]
pub struct Saved {
    pub requests: Vec<SavedRequest>,
    pub plans: Vec<SavedPlan>,
    pub chat: Vec<SavedMessage>,
    pub points: Vec<SavedPoint>,
    pub hub: SavedHub,
    pub last_request: u64,
    pub last_plan: u64,
    pub last_message: u64,
    pub last_point: u64,
    pub ticket_base: u64,
}

pub struct Core {
    pub(crate) managers_answer: ManagersAnswer,
    /// Whether Herdr is there. Until it is, nothing is known about any agent.
    is_connected: bool,
    terminals: BTreeMap<String, Terminal>,
    /// How many connections the tools of each agent have to the hub.
    tools: HashMap<String, usize>,
    /// Terminals that Herdr is still starting.
    starting: BTreeMap<Ticket, Starting>,
    plans: BTreeMap<PlanId, SavedPlan>,
    /// The plans that have to be saved.
    changed_plans: BTreeSet<PlanId>,
    jobs: BTreeMap<Ticket, Running>,
    requests: BTreeMap<RequestId, SavedRequest>,
    /// What the user and the managers said to each other.
    chat: BTreeMap<MessageId, SavedMessage>,
    points: BTreeMap<PointId, SavedPoint>,
    permissions: BTreeMap<u64, Asked>,
    files: HashMap<String, Files>,
    clis: Vec<InstalledCli>,
    edits: HashMap<String, Edits>,
    /// What agents used in all plans.
    typical: usage::TypicalByProject,
    projects: Projects,
    hub: SavedHub,
    last_request: u64,
    last_plan: u64,
    last_message: u64,
    last_point: u64,
    last_ticket: u64,
    effects: Vec<Effect>,
    /// When to look again although nothing happened.
    wake_ms: Option<u64>,
    waits_for_limits: bool,
    /// Before this, too little is known to say that an agent stopped.
    judge_from_ms: u64,
    /// Before this, no seat is started again after Herdr could not be reached.
    start_from_ms: u64,
    has_changed: bool,
}

/// The project of each folder, which costs a few file reads to find out.
#[derive(Default)]
struct Projects(HashMap<PathBuf, Project>);

impl Projects {
    fn live(&mut self, directory: &Path) -> Option<Project> {
        (!agent_worktrees::is_being_removed(directory)).then(|| self.of(directory))
    }

    fn of(&mut self, directory: &Path) -> Project {
        if let Some(project) = self.0.get(directory) {
            return project.clone();
        }
        let project = Project::of(directory);
        self.0.insert(directory.to_owned(), project.clone());
        project
    }
}

impl Core {
    pub fn new(saved: Saved) -> Self {
        let Saved {
            requests,
            plans,
            chat,
            points,
            mut hub,
            last_request,
            last_plan,
            last_message,
            last_point,
            ticket_base,
        } = saved;
        hub.date_links();
        let requests = requests
            .into_iter()
            .map(|saved| (saved.request.id, saved))
            .collect::<BTreeMap<_, _>>();
        let plans = plans
            .into_iter()
            .map(|mut saved| {
                saved.date_branch_waits(None);
                (saved.plan.id, saved)
            })
            .collect::<BTreeMap<_, _>>();
        let mut core = Self {
            managers_answer: ManagersAnswer::default(),
            is_connected: false,
            terminals: BTreeMap::new(),
            tools: HashMap::new(),
            starting: BTreeMap::new(),
            last_request,
            last_plan,
            last_message,
            last_point,
            changed_plans: BTreeSet::new(),
            jobs: BTreeMap::new(),
            plans,
            requests,
            chat: chat
                .into_iter()
                .map(|it| (it.message.id, it.taken_over()))
                .collect(),
            points: points.into_iter().map(|it| (it.point.id, it)).collect(),
            permissions: BTreeMap::new(),
            files: HashMap::new(),
            clis: Vec::new(),
            edits: HashMap::new(),
            typical: usage::TypicalByProject::default(),
            projects: Projects::default(),
            hub,
            last_ticket: ticket_base,
            effects: Vec::new(),
            wake_ms: None,
            waits_for_limits: false,
            judge_from_ms: 0,
            start_from_ms: 0,
            has_changed: false,
        };
        core.remove_abandoned();
        core.learn_what_is_typical();
        core
    }

    pub fn take_effects(&mut self, now_ms: u64) -> Vec<Effect> {
        let mut effects = std::mem::take(&mut self.changed_plans)
            .into_iter()
            .filter_map(|id| {
                // Dating a wait must not invalidate a click on the same revision.
                let saved = self.plans.get_mut(&id)?;
                saved.date_branch_waits(Some(now_ms));
                Some(Effect::SavePlan(saved.clone()))
            })
            .collect::<Vec<_>>();
        effects.append(&mut self.effects);
        effects
    }

    pub fn wake_ms(&self) -> Option<u64> {
        self.wake_ms
    }

    pub(super) fn next_ticket(&mut self) -> Ticket {
        self.last_ticket += 1;
        Ticket(self.last_ticket)
    }

    /// Whether the hub still has work even without clients.
    pub fn is_needed(&self) -> bool {
        if self.has_work_in_progress() || self.plans.values().any(SavedPlan::is_active) {
            return true;
        }
        // Without Herdr, queued messages cannot be delivered. Keep them through
        // a restart, but don't let them keep an abandoned hub alive forever.
        self.is_connected
            && (!self.terminals.values().all(Terminal::is_all_saved)
                || self.requests.values().any(|saved| {
                    saved.request.outcome.is_open()
                        || matches!(saved.delivery, Delivery::Later | Delivery::Waiting { .. })
                }))
    }

    fn has_work_in_progress(&self) -> bool {
        !self.jobs.is_empty() || !self.starting.is_empty()
    }

    /// Whether another hub could go on from what is saved. It would not know of a
    /// message on its way, nor of what a new agent is to be told.
    pub fn is_all_saved(&self) -> bool {
        !self.has_work_in_progress() && self.terminals.values().all(Terminal::is_all_saved)
    }

    pub fn plan(&self, id: PlanId) -> Result<&Plan> {
        let saved = self.plans.get(&id);
        Ok(&saved
            .with_context(|| format!("there is no plan {id}"))?
            .plan)
    }

    /// The projects that have plans.
    pub fn roots(&self) -> BTreeSet<PathBuf> {
        self.plans
            .values()
            .map(|saved| saved.root.clone())
            .collect()
    }

    pub fn root_of(&self, id: PlanId) -> Result<PathBuf> {
        let saved = self.plans.get(&id);
        Ok(saved
            .with_context(|| format!("there is no plan {id}"))?
            .root
            .clone())
    }

    pub fn set_files(&mut self, project: String, files: Files) {
        self.files.insert(project, files);
    }

    pub fn set_clis(&mut self, clis: Vec<InstalledCli>) {
        self.clis = clis;
    }

    pub fn set_edits(&mut self, project: String, edits: Edits) {
        if edits.is_empty() {
            self.edits.remove(&project);
        } else {
            self.edits.insert(project, edits);
        }
    }

    pub(crate) fn state_for(&mut self, caller: &Caller, directory: &Path) -> ProjectState {
        let mut state = self.project_state(directory);
        if *caller == Caller::Editor {
            for plan in &mut state.plans {
                if let Some(saved) = self.plans.get(&plan.id) {
                    saved.show_comments(plan);
                    self.show_advice(saved, plan);
                }
            }
        } else {
            state.chat.clear();
            state.points.clear();
            state.writing.clear();
        }
        state
    }

    pub fn project_state(&mut self, directory: &Path) -> ProjectState {
        let project = self.projects.of(directory);
        let files = self.files.get(project.id());
        ProjectState {
            project: project.id().to_owned(),
            root: project.root().to_owned(),
            connected: self.is_connected,
            clis: self.clis.clone(),
            agents: self.agents_in(&project),
            saved: self.saved_in(project.id()),
            teams: files.map(|files| files.teams.clone()).unwrap_or_default(),
            problems: files
                .map(|files| files.problems.clone())
                .unwrap_or_default(),
            requests: self
                .requests
                .values()
                .filter(|saved| saved.request.project == project.id())
                .map(|saved| saved.request.clone())
                .collect(),
            plans: self
                .plans
                .values()
                .filter(|saved| saved.plan.project == project.id() && !saved.is_try_out)
                .map(|saved| self.for_comments(&saved.plan).into_owned())
                .collect(),
            try_outs: self
                .plans
                .values()
                .filter(|saved| saved.plan.project == project.id())
                .filter_map(SavedPlan::open_try_out)
                .collect(),
            overlaps: self
                .edits
                .get(project.id())
                .map(|edits| edits.overlaps.clone())
                .unwrap_or_default(),
            typical: self.typical.of(project.id()),
            run: files.map(|files| files.run.clone()).unwrap_or_default(),
            rules: files.and_then(|files| files.rules.clone()),
            chat: self
                .chat
                .values()
                .filter(|saved| saved.project == project.id())
                .map(|saved| saved.message.clone())
                .collect(),
            writing: self.being_written(project.id()),
            points: self
                .points
                .values()
                .filter(|saved| saved.project == project.id())
                .map(|saved| saved.point.clone())
                .collect(),
        }
    }

    /// The folder of a caller, or `directory` if it named one, and its project.
    pub fn place_of(
        &mut self,
        caller: &Caller,
        directory: Option<&Path>,
    ) -> Result<(PathBuf, Project)> {
        let directory = match (directory, caller) {
            (Some(directory), _) => directory.to_owned(),
            (None, Caller::Agent(address)) => self
                .terminals
                .get(address)
                .with_context(|| format!("Herdr has no terminal {address}"))?
                .home()
                .to_owned(),
            (None, Caller::Assistant { directory, .. }) => directory.clone(),
            (None, Caller::Editor) => bail!("the editor has to say which folder it means"),
        };
        let project = self
            .projects
            .live(&directory)
            .context("This folder is being removed. Choose another folder.")?;
        Ok((directory, project))
    }

    pub(super) fn require_herdr(&self) -> Result<()> {
        if !self.is_connected {
            bail!("Herdr is not running, so no agent can be reached");
        }
        Ok(())
    }

    pub(super) fn party_of(&self, caller: &Caller) -> Result<Party> {
        match caller {
            Caller::Agent(address) => Ok(self
                .terminals
                .get(address)
                .with_context(|| format!("Herdr has no terminal {address}"))?
                .party()),
            Caller::Assistant { name, .. } => Ok(Party {
                address: None,
                name: name.clone(),
            }),
            Caller::Editor => Ok(Party {
                address: None,
                name: "You".into(),
            }),
        }
    }

    /// A saved agent that exists under this name is the one meant, whatever the
    /// proposal said about it.
    pub(super) fn settled(&self, project: &str, choice: AgentChoice) -> AgentChoice {
        match choice {
            AgentChoice::New(agent) if self.find_saved(project, &agent.name).is_some() => {
                self.once_saved(project, agent)
            }
            choice => choice,
        }
    }

    /// It names a model and an effort only where the saved agent has others.
    pub(super) fn once_saved(&self, project: &str, agent: NewAgent) -> AgentChoice {
        let own = match self.find_saved(project, &agent.name).map(|it| &it.program) {
            Some(agent_files::Program::Cli { model, effort, .. }) => (model, effort),
            _ => (&None, &None),
        };
        AgentChoice::Saved {
            model: agent.model.filter(|model| own.0.as_ref() != Some(model)),
            effort: agent.effort.filter(|effort| own.1.as_ref() != Some(effort)),
            why: None,
            name: agent.name,
        }
    }

    /// Whether this agent can do the work of `role`: it is saved or new, and its
    /// program is one that can be kept to the role.
    pub(super) fn check_choice(
        &self,
        project: &str,
        choice: &AgentChoice,
        role: Role,
    ) -> Result<()> {
        let name = choice.name();
        let cli = match choice {
            AgentChoice::New(agent) => match self.find_saved(project, name) {
                Some(saved) if !is_same_agent(saved, agent) => bail!(
                    "an agent called {name} is saved already, with another program or other \
                     instructions. Use it, or give the new one another name"
                ),
                _ => agent.cli.clone(),
            },
            AgentChoice::Saved { .. } => match self.find_saved(project, name) {
                None => bail!("{}", self.nobody_saved_called(project, name)),
                Some(agent) => match &agent.program {
                    agent_files::Program::Cli { id, .. } => id.clone(),
                    agent_files::Program::Command(_) => bail!(
                        "{name} runs a command of its own, so it can't be part of a plan: \
                         nothing is known about how to keep it to what it is allowed"
                    ),
                },
            },
        };
        let Some(installed) = self.clis.iter().find(|installed| installed.id == cli) else {
            let installed = self.clis.iter().map(|cli| cli.id.as_str());
            bail!(
                "{name} needs {cli}, which is not installed. Installed: {}",
                installed.collect::<Vec<_>>().join(", ")
            );
        };
        if !installed.roles.contains(&role) {
            bail!(
                "{} can't be kept to what a {} may do, so {name} can't be one. Pick an agent \
                 that runs another program",
                installed.name,
                role.id()
            );
        }
        Ok(())
    }
}

fn is_same_agent(saved: &AgentFile, new: &NewAgent) -> bool {
    matches!(&saved.program, agent_files::Program::Cli { id, .. } if *id == new.cli)
        && saved.instructions.trim() == new.instructions.trim()
}
