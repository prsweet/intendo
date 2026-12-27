//! The messages: JSON-RPC 2.0, one message per line, over a local socket.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::*;

/// Raised when an older client or hub would misread a newer one.
pub const PROTOCOL: u32 = 5;

/// A call and the reply that belongs to it.
pub trait Call: Serialize + DeserializeOwned {
    const METHOD: &'static str;
    type Reply: Serialize + DeserializeOwned;
}

macro_rules! calls {
    ($($method:literal => $call:ty, $reply:ty;)*) => {
        $(impl Call for $call {
            const METHOD: &'static str = $method;
            type Reply = $reply;
        })*
    };
}

calls! {
    "hello" => Hello, Welcome;
    "agents.list" => ListAgents, ProjectState;
    "agent.start" => StartAgent, StartedAgent;
    "agent.stop" => StopAgent, Party;
    "request.ask" => Ask, Request;
    "request.wait" => WaitForRequest, RequestProgress;
    "request.reply" => Reply, Request;
    "request.answer_later" => AnswerLater, Request;
    "manager.start" => StartManager, StartedAgent;
    "plan.propose" => ProposePlan, Plan;
    "plan.change" => ChangePlan, Plan;
    "plan.change_branch" => ChangeBranch, Plan;
    "plan.decide" => DecidePlan, Plan;
    "plan.set_budget" => SetBudget, Plan;
    "plan.choose_agent" => ChooseAgent, Plan;
    "project.save_run" => SaveRunCommand, ();
    "plan.decide_branch" => DecideBranch, Plan;
    "plan.decide_step" => DecideStep, Plan;
    "plan.send_comments" => SendComments, Plan;
    "project.try_out" => TryOut, ();
    "work.finish" => Finish, ();
    "work.ask" => AskManager, Asked;
    "work.tell" => Tell, Party;
    "work.remember" => Remember, ();
    "work.mine" => MyWork, Work;
    "project.lead" => LeadProject, Work;
    "project.terminals" => ChatTerminals, Vec<ChatTerminal>;
    "user.news" => HearUser, Vec<String>;
    "chat.write" => WriteToManager, ChatMessage;
    "chat.tell_user" => TellUser, ();
    "permission.ask" => AskPermission, Permitted;
    "permission.answer" => AnswerPermission, ();
    "project.watch" => WatchProject, ProjectState;
    "project.history" => History, HistoryAnswer;
    "hub.exit" => ExitHub, ();
}

/// What the user did since the project manager last heard: merged, discarded,
/// stopped or changed in the chart, a sentence each. Told once.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HearUser {}

/// Everything that the caller has to know: its rules, its task, and what came after it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyWork {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeadProject {
    pub terminal: Option<String>,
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
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    /// For the agent to read.
    pub text: String,
}

/// The method of the notifications a watcher gets, with a [`ProjectChange`].
pub const PROJECT_CHANGED: &str = "project.changed";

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

/// The agents of the caller's project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListAgents {}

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

/// Makes room for a newer hub. Nothing is lost: requests are saved.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitHub {}
