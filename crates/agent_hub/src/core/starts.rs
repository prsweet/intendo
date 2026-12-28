//! Starting agents, and what becomes of it.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

use agent_files::AgentFile;
use agent_hub_client::{
    AgentChoice, AgentProgram, Outcome, Party, Role, Seat, StartAgent, StartManager, StartedAgent,
};
use anyhow::{Context as _, Result, bail};
use hc_client::TerminalRecord;

use super::delivery::Message;
use super::directory::{self, Starter};
use super::news::{News, Told};
use super::terminals::Startup;
use super::turns::TURNS_LABEL;
use super::{Answer, Caller, Core, Effect, ManagersAnswer, Ticket, seats};

/// The CLI an agent was launched on. What shows in the foreground can change while it leaves.
pub(super) const CLI_LABEL: &str = "intendo.cli";

const RETRY_MS: u64 = 1_000;

/// A program to start in Herdr.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub program: Program,
    /// What it begins with, if it can have that right away.
    pub message: Option<String>,
    /// Only if that is still there.
    pub goes_on_with: Option<Continued>,
    pub name: Option<String>,
    pub directory: Option<PathBuf>,
    pub parent: Option<String>,
    pub labels: BTreeMap<String, String>,
    pub environment: BTreeMap<String, String>,
    pub machine: Option<String>,
    pub after_a_crash: AfterACrash,
}

/// A conversation of the same CLI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Continued {
    pub conversation: String,
    /// Instead of the message of the launch, most of which was said in it before.
    pub message: String,
}

/// What happens to a program that ended together with Herdr or the computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterACrash {
    /// Herdr brings it back, as well as its CLI can do that.
    HerdrStartsIt,
    /// The hub starts another one. What Herdr brings back would come without its role
    /// and what that forbids.
    HubStartsIt,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Program {
    /// A saved agent, set up for what it is to do.
    Agent {
        name: String,
        /// Other than its own, if set.
        model: Option<String>,
        effort: Option<String>,
        role: Role,
    },
    /// A known command line agent as it comes, with our tools.
    Cli {
        id: String,
        model: Option<String>,
        effort: Option<String>,
    },
    /// Any other command line, as it is.
    Command(String),
}

/// A program that runs now.
#[derive(Debug)]
pub struct Launched {
    pub record: TerminalRecord,
    /// Whether its command line says what it begins with.
    pub has_message: bool,
    pub resumed: bool,
}

#[derive(Debug)]
pub enum NotLaunched {
    /// It can't be started, with why.
    Refused(String),
    /// Herdr did not answer. It may run or not.
    Unreachable(String),
}

pub(super) struct Starting {
    /// Its place in a plan or as the project manager.
    pub(super) seat: Option<Seat>,
    /// The saved agent it is, for others who ask for the same one.
    pub(super) saved_as: Option<String>,
    pub(super) project: Option<String>,
    pub(super) messages: VecDeque<Message>,
    /// What [`Launch::message`] tells it.
    pub(super) told: Vec<Told>,
    startup: Startup,
    /// Not any more if its seat went to somebody else or is gone.
    pub(super) is_wanted: bool,
}

/// Who is to sit where, and what it is told first.
pub(super) struct Appointment {
    pub(super) project: String,
    pub(super) seat: Seat,
    pub(super) choice: AgentChoice,
    pub(super) role: Role,
    /// In Herdr, where it is cut if it is too long.
    pub(super) name: String,
    pub(super) directory: PathBuf,
    /// The address of whoever leads it.
    pub(super) leader: Option<String>,
    pub(super) first: News,
    /// See [`Launch::goes_on_with`].
    pub(super) goes_on_with: Option<Continued>,
}

impl Starting {
    fn new(now_ms: u64) -> Self {
        Self {
            seat: None,
            saved_as: None,
            project: None,
            messages: VecDeque::new(),
            told: Vec::new(),
            startup: Startup {
                introduction: None,
                ready_when_quiet: false,
                since_ms: now_ms,
                on_the_line: None,
            },
            is_wanted: true,
        }
    }
}

impl Program {
    fn of(choice: &AgentChoice, role: Role) -> Self {
        let (model, effort) = match choice {
            AgentChoice::Saved { model, effort, .. } => (model.clone(), effort.clone()),
            // It is saved by now, with its own.
            AgentChoice::New(_) => (None, None),
        };
        Self::Agent {
            name: choice.name().to_owned(),
            model,
            effort,
            role,
        }
    }
}

impl Launch {
    pub(crate) fn hands_over(&self) -> bool {
        self.labels.contains_key(TURNS_LABEL)
    }

    fn of(program: Program, name: Option<String>, directory: Option<PathBuf>) -> Self {
        Self {
            program,
            message: None,
            goes_on_with: None,
            name,
            directory,
            parent: None,
            labels: BTreeMap::new(),
            environment: BTreeMap::new(),
            machine: None,
            after_a_crash: AfterACrash::HerdrStartsIt,
        }
    }
}

impl Core {
    /// Starts an agent of the user's own. [`Effect::Answer`] follows with the same
    /// ticket.
    pub fn start(&mut self, caller: &Caller, start: StartAgent, now_ms: u64) -> Result<Ticket> {
        self.require_herdr()?;
        // Another machine's folders say nothing about projects here.
        let place = match &start.machine {
            Some(_) => None,
            None => Some(self.place_of(caller, start.directory.as_deref())?),
        };
        let mut starting = Starting::new(now_ms);
        let (program, name) = match start.program {
            AgentProgram::Agent(choice) => {
                let Some((_, project)) = &place else {
                    bail!(
                        "{} needs files of this computer, so it can't run on another one. Start \
                         a command there instead",
                        choice.name()
                    );
                };
                let choice = self.settled(project.id(), choice);
                let agent = self
                    .find_saved(project.id(), choice.name())
                    .with_context(|| self.nobody_called(project, choice.name()))?;
                starting.saved_as = Some(agent.name.clone());
                (
                    own_program(agent, &choice, &mut starting.startup),
                    Some(agent.name.clone()),
                )
            }
            AgentProgram::Cli { id, model, effort } => {
                if start.machine.is_some() {
                    bail!(
                        "{id} needs files of this computer for its tools, so it can't run on \
                         another one. Start its command there instead"
                    );
                }
                (Program::Cli { id, model, effort }, None)
            }
            AgentProgram::Command(command) => {
                if command.trim().is_empty() {
                    bail!("there is no command to start");
                }
                starting.startup.ready_when_quiet = is_unknown(&command);
                (Program::Command(command), None)
            }
        };
        starting.project = place.as_ref().map(|(_, project)| project.id().to_owned());
        let directory = place.map(|(directory, _)| directory).or(start.directory);
        let mut launch = Launch::of(program, start.name.or(name), directory);
        launch.labels = start.labels;
        launch.environment = start.environment;
        launch.machine = start.machine;
        let message = start.message.unwrap_or_default().trim().to_owned();
        if !message.is_empty() {
            let can_begin = !matches!(launch.program, Program::Command(_)) && start.after.is_none();
            launch.message = can_begin.then(|| message.clone());
            starting.messages.push_back(Message::First {
                text: message,
                after: start.after,
            });
        }
        Ok(self.launch(caller, launch, starting))
    }

    /// Ends an agent, for the user or for the agent that started it.
    pub fn stop(&mut self, caller: &Caller, name: &str) -> Result<Party> {
        self.require_herdr()?;
        let address = match caller {
            Caller::Editor => Some(name.to_owned()),
            Caller::Agent(_) | Caller::Assistant { .. } => {
                let (_, project) = self.place_of(caller, None)?;
                self.find_running(project.id(), name)
            }
        };
        let found = address.and_then(|address| {
            let terminal = self.terminals.get(&address)?;
            Some((address, terminal))
        });
        let Some((address, terminal)) = found else {
            bail!("no agent called {name} is running in this project");
        };
        let party = terminal.party();
        let project = terminal.project.clone();
        let is_allowed = match caller {
            Caller::Editor => true,
            // It can start one with Herdr alone too.
            Caller::Agent(address) => terminal.record.parent.as_ref() == Some(address),
            Caller::Assistant { .. } => Starter::of(&terminal.record) == Some(caller.into()),
        };
        if !is_allowed {
            bail!("only whoever started {} may stop it", party.name);
        }
        if *caller == Caller::Editor {
            // The user's own click also ends a chat that nobody else may end.
            self.effects.push(Effect::End(address));
        } else if !self.end_terminal(&address) {
            bail!(
                "{} is a chat of the user's own. Only the user can end it.",
                party.name
            );
        }
        if *caller == Caller::Editor
            && let Some(project) = project
        {
            self.user_did(&project, format!("The user stopped {}.", party.name));
        }
        Ok(party)
    }

    /// Starts the project manager. The one before it stays until this one is there.
    /// [`Effect::Answer`] follows with the same ticket.
    pub fn start_manager(&mut self, start: StartManager, now_ms: u64) -> Result<Ticket> {
        self.require_herdr()?;
        let project = self.projects.of(&start.directory);
        let choice = self.settled(project.id(), start.who);
        self.check_choice(project.id(), &choice, Role::ProjectManager)?;
        let appointment = Appointment {
            project: project.id().to_owned(),
            seat: Seat::ProjectManager,
            choice,
            role: Role::ProjectManager,
            name: agent_files::PROJECT_MANAGER.into(),
            directory: project.root().to_owned(),
            leader: None,
            first: News::default(),
            goes_on_with: None,
        };
        Ok(self.appoint(appointment, now_ms))
    }

    pub(super) fn appoint(&mut self, appointment: Appointment, now_ms: u64) -> Ticket {
        let Appointment {
            project,
            seat,
            choice,
            role,
            name,
            directory,
            leader,
            first,
            goes_on_with,
        } = appointment;
        let mut launch = Launch::of(
            Program::of(&choice, role),
            agent_launch::agent_name(&name),
            Some(directory),
        );
        launch.message = (!first.is_empty()).then(|| first.parts.join("\n\n"));
        launch.goes_on_with = goes_on_with;
        launch.labels = self.seat_labels(&seat);
        let runs_on = self.runs_on(&project, &choice);
        if let Some(model) = runs_on.model {
            launch.labels.insert(seats::MODEL_LABEL.into(), model);
        }
        if let Some(cli) = runs_on.cli {
            let mut known = agent_launch::known_agents().iter();
            if self.managers_answer == ManagersAnswer::InIntendo
                && role.is_manager()
                && known.any(|it| it.id == cli && it.reports_turns())
            {
                launch.labels.insert(TURNS_LABEL.into(), "yes".into());
            }
            launch.labels.insert(CLI_LABEL.into(), cli);
        }
        launch.after_a_crash = AfterACrash::HubStartsIt;
        let mut starting = Starting::new(now_ms);
        starting.seat = Some(seat);
        starting.saved_as = Some(choice.name().to_owned());
        starting.project = Some(project);
        starting.told = first.told;
        let leader = leader.filter(|address| self.terminals.contains_key(address));
        let caller = leader.map_or(Caller::Editor, Caller::Agent);
        self.launch(&caller, launch, starting)
    }

    pub(super) fn launch_saved(
        &mut self,
        caller: &Caller,
        agent: &AgentFile,
        directory: PathBuf,
        messages: VecDeque<Message>,
        now_ms: u64,
    ) {
        let mut starting = Starting::new(now_ms);
        starting.saved_as = Some(agent.name.clone());
        starting.project = Some(self.projects.of(&directory).id().to_owned());
        starting.messages = messages;
        let choice = AgentChoice::saved(agent.name.clone());
        let program = own_program(agent, &choice, &mut starting.startup);
        let launch = Launch::of(program, Some(agent.name.clone()), Some(directory));
        self.launch(caller, launch, starting);
    }

    fn launch(&mut self, caller: &Caller, mut launch: Launch, starting: Starting) -> Ticket {
        if let Caller::Agent(address) = caller {
            launch.parent = Some(address.clone());
        }
        let ticket = self.next_ticket();
        let labels = &mut launch.labels;
        labels.extend([Starter::from(caller).label()]);
        if let Some(name) = &starting.saved_as {
            labels.insert(directory::SAVED_AS_LABEL.into(), name.clone());
        }
        if !matches!(launch.program, Program::Command(_)) {
            labels.insert(seats::SESSION_LABEL.into(), ticket.0.to_string());
        }
        self.starting.insert(ticket, starting);
        self.effects.push(Effect::Launch(ticket, launch));
        ticket
    }

    /// Herdr started a program, or could not.
    pub fn launched(&mut self, ticket: Ticket, result: Result<Launched, NotLaunched>, now_ms: u64) {
        let Some(starting) = self.starting.remove(&ticket) else {
            return;
        };
        match result {
            Ok(launched) if self.address_reused(&launched.record) => self.has_not_started(
                ticket,
                starting,
                NotLaunched::Refused(
                    "The terminal changed during startup. Check list_agents before starting again."
                        .into(),
                ),
                now_ms,
            ),
            Ok(launched) => self.has_started(ticket, starting, launched),
            Err(error) => self.has_not_started(ticket, starting, error, now_ms),
        }
        self.advance(now_ms);
    }

    fn has_not_started(
        &mut self,
        ticket: Ticket,
        starting: Starting,
        error: NotLaunched,
        now_ms: u64,
    ) {
        self.clear_sessions();
        let reason = match error {
            // It is tried again as soon as Herdr is back.
            NotLaunched::Unreachable(_)
                if starting
                    .seat
                    .as_ref()
                    .is_some_and(|seat| *seat != Seat::ProjectManager) =>
            {
                self.start_from_ms = now_ms + RETRY_MS;
                return;
            }
            NotLaunched::Refused(reason) | NotLaunched::Unreachable(reason) => reason,
        };
        for message in starting.messages {
            if let Message::Task(id) = message {
                let reason = format!("it could not be started: {reason}");
                self.finish_request(id, Outcome::Failed { reason }, now_ms);
            }
        }
        if let Some(seat) = starting.seat.filter(|_| starting.is_wanted) {
            self.could_not_seat(&seat, &reason);
        }
        self.effects.push(Effect::Answer(ticket, Err(reason)));
    }

    fn has_started(&mut self, ticket: Ticket, starting: Starting, launched: Launched) {
        let Launched {
            record,
            has_message,
            resumed,
        } = launched;
        let address = record.address.clone();
        // The subscription can report readiness before the launch reply arrives.
        // Replacing that newer record could leave the first task waiting forever.
        if !self.terminals.contains_key(&address) {
            self.put_terminal(record);
        }
        if !starting.is_wanted {
            // It has no seat, so it is ended.
            return;
        }
        let Some(terminal) = self.terminals.get_mut(&address) else {
            return;
        };
        let mut startup = starting.startup;
        startup.on_the_line = has_message.then_some(starting.told);
        terminal.startup = Some(startup);
        terminal.messages.extend(starting.messages);
        let party = terminal.party();
        let tasks = terminal
            .messages
            .iter()
            .filter_map(|message| match message {
                Message::Task(id) => Some(*id),
                _ => None,
            })
            .collect::<Vec<_>>();
        for id in tasks {
            self.update_request(id, |saved| saved.request.to = party.clone());
        }
        if let Some(seat) = starting.seat {
            let project = starting.project.unwrap_or_default();
            self.take_seat(&project, seat, party.clone(), resumed);
        }
        let started = StartedAgent {
            address,
            name: party.name,
        };
        self.effects
            .push(Effect::Answer(ticket, Ok(Answer::Started(started))));
    }
}

/// A saved agent for the user's own use. One with a command of its own can't be set
/// up, so it is told who it is.
fn own_program(agent: &AgentFile, choice: &AgentChoice, startup: &mut Startup) -> Program {
    match &agent.program {
        agent_files::Program::Cli { .. } => Program::of(choice, Role::Solo),
        agent_files::Program::Command(command) => {
            let instructions = agent.instructions.trim();
            startup.introduction = (!instructions.is_empty()).then(|| instructions.to_owned());
            startup.ready_when_quiet = is_unknown(command);
            Program::Command(command.clone())
        }
    }
}

/// Nothing is known about any other program but that it has fallen quiet, and whoever
/// wrote the command knows what they started.
fn is_unknown(command: &str) -> bool {
    agent_launch::agent_for_command(command).is_none()
}
