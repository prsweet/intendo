//! The messages: JSON-RPC 2.0, one message per line, over a local socket.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::*;

/// Raised when an older client or hub would misread a newer one.
pub const PROTOCOL: u32 = 7;

/// Who may make a call. The hub asks this before anything else, so that no call has to
/// remember it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Callers {
    Anybody,
    /// Only the user, in the editor.
    User,
    /// Every agent with this tool, and the user.
    Has(Tool),
}

/// A call, the reply that belongs to it, and who may make it.
pub trait Call: Serialize + DeserializeOwned {
    const METHOD: &'static str;
    const CALLERS: Callers;
    type Reply: Serialize + DeserializeOwned;
}

macro_rules! calls {
    ($($method:literal => $call:ty, $reply:ty, $callers:expr;)*) => {
        $(impl Call for $call {
            const METHOD: &'static str = $method;
            const CALLERS: Callers = $callers;
            type Reply = $reply;
        })*

        /// `None` if there is no such call.
        pub fn callers_of(method: &str) -> Option<Callers> {
            match method {
                $($method => Some($callers),)*
                _ => None,
            }
        }
    };
}

use Callers::{Anybody, Has, User};

calls! {
    "hello" => Hello, Welcome, Anybody;
    "agent.start" => StartAgent, StartedAgent, Has(Tool::StartAgent);
    "agent.stop" => StopAgent, Party, Has(Tool::StopAgent);
    "agent.list" => ListRunning, Vec<RunningIn>, Anybody;
    "agent.name" => NameAgent, Named, Has(Tool::NameAgent);
    "request.ask" => Ask, Request, Has(Tool::AskAgent);
    "request.wait" => WaitForRequest, RequestProgress, Has(Tool::CheckRequest);
    "request.reply" => Reply, Request, Has(Tool::Reply);
    "request.answer_later" => AnswerLater, Request, Has(Tool::AskAgent);
    "manager.start" => StartManager, StartedAgent, User;
    "plan.propose" => ProposePlan, Plan, Has(Tool::ProposePlan);
    "plan.change" => ChangePlan, Plan, Has(Tool::ChangePlan);
    "plan.change_branch" => ChangeBranch, Plan, Has(Tool::PlanBranch);
    "plan.decide" => DecidePlan, Plan, User;
    "plan.set_budget" => SetBudget, Plan, User;
    "plan.choose_agent" => ChooseAgent, Plan, User;
    "project.save_run" => SaveRunCommand, (), User;
    "plan.decide_branch" => DecideBranch, Plan, Has(Tool::SendBack);
    "plan.decide_step" => DecideStep, Plan, Has(Tool::SendBack);
    "plan.send_comments" => SendComments, Plan, User;
    "project.try_out" => TryOut, (), Has(Tool::TryOut);
    "work.finish" => Finish, (), Has(Tool::Finish);
    "work.ask" => AskManager, Asked, Has(Tool::AskManager);
    "work.tell" => Tell, Party, Has(Tool::Tell);
    "work.remember" => Remember, (), Has(Tool::Remember);
    "work.mine" => MyWork, Work, Has(Tool::MyWork);
    "project.lead" => LeadProject, Work, Has(Tool::LeadProject);
    "project.terminals" => ChatTerminals, Vec<ChatTerminal>, Anybody;
    "user.news" => HearUser, Vec<String>, Has(Tool::ProposePlan);
    "chat.write" => WriteToManager, ChatMessage, User;
    "chat.tell_user" => TellUser, (), Has(Tool::TellUser);
    "chat.report_turn" => ReportTurn, (), Anybody;
    "permission.ask" => AskPermission, Permitted, Anybody;
    "permission.answer" => AnswerPermission, (), User;
    "project.watch" => WatchProject, ProjectState, Anybody;
    "project.history" => History, HistoryAnswer, Has(Tool::History);
    "project.points" => OpenPoints, Vec<OpenPoint>, Has(Tool::OpenPoints);
    "project.user_points" => UserPoints, Vec<OpenPoint>, User;
    "project.recap" => ProjectRecap, Recap, User;
    "hub.exit" => ExitHub, (), Anybody;
}

/// What the user did since the project manager last heard: merged, discarded,
/// stopped or changed in the chart, a sentence each. Told once.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HearUser {}

/// Everything that the caller has to know: its rules, its task, and what came after it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyWork {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeadProject {
    pub terminal: Option<String>,
    /// A folder of the project, if it is another one than that of the chat.
    #[serde(default)]
    pub folder: Option<PathBuf>,
}

/// Passed by the tool server, never part of the arguments the model fills in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chat {
    pub program: String,
    pub conversation: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatTerminals {
    pub program: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatTerminal {
    pub conversation: Option<String>,
    pub terminal: String,
    /// Whether it leads the project that it belongs to.
    #[serde(default)]
    pub leads: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    /// For the agent to read.
    pub text: String,
}

/// The method of the notifications a watcher gets, with a [`ProjectChange`].
pub const PROJECT_CHANGED: &str = "project.changed";

/// After every reply to a call that took effect. No more calls will be handled.
pub const HUB_LEAVING: &str = "hub/leaving";

/// The first message on every connection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub client: ClientKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ClientKind {
    /// The tools of the agent in this terminal of Herdr.
    AgentTools {
        terminal: String,
    },
    /// The tools of an assistant that runs outside Herdr. It can ask others but
    /// has no terminal to be asked in.
    Assistant {
        name: String,
        directory: PathBuf,
    },
    Editor,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    pub protocol: u32,
    /// Whether the hub is about to replace itself with the newer program on
    /// disk. The client connects again.
    #[serde(default)]
    pub restarting: bool,
}

/// Only for the editor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveRunCommand {
    /// Any folder of the project.
    pub directory: PathBuf,
    pub command: String,
}

/// [`ProjectState`] now, and a [`ProjectChange`] whenever something changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchProject {
    /// Any folder in it. The caller's own if unset.
    pub directory: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartAgent {
    /// Where it works. The caller's folder if unset.
    #[serde(default)]
    pub directory: Option<PathBuf>,
    pub program: AgentProgram,
    /// Its name in Herdr. A free one like it is taken if it is in use.
    #[serde(default)]
    pub name: Option<String>,
    /// Given to it once it is ready for input.
    #[serde(default)]
    pub message: Option<String>,
    /// The address of an agent whose current work comes first.
    #[serde(default)]
    pub after: Option<String>,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
    /// Another machine of Herdr to run on. `directory` is then one over there.
    #[serde(default)]
    pub machine: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentProgram {
    /// With its instructions, what it remembers and our tools. A new one is
    /// saved first.
    Agent(AgentChoice),
    /// A known command line agent as it comes, with our tools.
    Cli {
        id: String,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<String>,
    },
    /// Any other command line, as it is.
    Command(String),
}

impl Default for AgentProgram {
    fn default() -> Self {
        Self::Command(String::new())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartedAgent {
    pub address: String,
    pub name: String,
}

/// Only for the editor. Makes this agent the project manager, in place of one
/// that runs already. What the project has planned stays as it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartManager {
    /// Any folder in the project.
    pub directory: PathBuf,
    pub who: AgentChoice,
}

/// Who answers the question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    /// Whoever leads the one that asks, or `None` for the user.
    pub manager: Option<Party>,
}

/// From an agent whose CLI would stop to ask whether it may do something.
/// Returns once the user has decided, or after `seconds` without an answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskPermission {
    pub tool: String,
    pub detail: String,
    pub seconds: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permitted {
    /// `None` if the user did not decide in time. The CLI then asks by itself.
    pub allowed: Option<bool>,
}

/// Only for the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerPermission {
    pub id: u64,
    pub allow: bool,
}

/// Only for an agent that the caller started.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopAgent {
    pub agent: String,
}

/// Who runs in all projects.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListRunning {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningIn {
    pub root: PathBuf,
    pub agents: Vec<Agent>,
}

/// Says what a chat of the user's own is called, and what it does for the project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameAgent {
    /// Its name or address. The editor gives the address.
    pub agent: String,
    /// Empty to take the name and the part away.
    pub name: String,
    /// `None` leaves it as it is.
    #[serde(default)]
    pub part: Option<String>,
    /// Whether it goes back to the project of its folder.
    #[serde(default)]
    pub leaves: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Named {
    pub party: Party,
    /// It is in another project, so nothing is changed before the user has said yes.
    pub waits_for_user: bool,
}

/// Makes room for a newer hub. Nothing is lost: requests are saved.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitHub {}
