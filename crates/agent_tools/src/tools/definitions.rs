//! What an AI is told about each tool, and what a call of it does.
//!
//! [`definition`] is the one place that ties a tool to its words and its [`Input`]. The
//! schema that an AI gets, what is read from its call and what is done with that all come
//! from the input, so they can't differ.

use agent_hub_client::{Access, Audience, ProjectState, Role, Tool};
use anyhow::Result;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use super::schema::{Choices, Problems, read, schema_of};
use super::{ToolOutput, Tools, input};
use crate::mcp::Call;

/// What an AI fills in to call a tool, and what is done with it once it has the right form.
pub(super) trait Input: JsonSchema + DeserializeOwned {
    /// Whether it is about the agents, plans or choices of the project.
    const NEEDS_THE_PROJECT: bool = true;

    fn run(self, context: Context) -> Result<ToolOutput>;

    fn read(
        arguments: Map<String, Value>,
        choices: &Choices,
        problems: &mut Problems,
    ) -> Result<Self> {
        read(arguments, choices, problems)
    }

    /// What there is to say about it in this project or on this computer.
    fn also(_: &ProjectState) -> String {
        String::new()
    }
}

/// An input that can have more wrong with it than its form. The AI hears of everything at
/// once, and only what has no problem is [`Ready`](Self::Ready).
pub(super) trait Draft: JsonSchema + DeserializeOwned {
    type Ready;

    fn check(self, context: &Context, problems: &mut Problems) -> Result<Self::Ready>;

    fn run(ready: Self::Ready, context: Context) -> Result<ToolOutput>;
}

pub(super) struct Context<'a> {
    pub tools: &'a Tools,
    /// Empty if the input does not need it.
    pub project: &'a ProjectState,
    pub call: Call,
}

pub(super) struct Definition {
    words: &'static str,
    also: fn(&ProjectState) -> String,
    schema: fn(&Choices) -> Value,
    pub run: fn(&Tools, Map<String, Value>, Call) -> Result<ToolOutput>,
}

fn takes<T: Input>(words: &'static str) -> Definition {
    Definition {
        words,
        also: T::also,
        schema: schema_of::<T>,
        run: run::<T>,
    }
}

fn takes_draft<T: Draft>(words: &'static str) -> Definition {
    Definition {
        words,
        also: |_| String::new(),
        schema: schema_of::<T>,
        run: run_draft::<T>,
    }
}

fn run<T: Input>(tools: &Tools, arguments: Map<String, Value>, call: Call) -> Result<ToolOutput> {
    let project = &match T::NEEDS_THE_PROJECT {
        true => tools.hub.project()?,
        false => ProjectState::default(),
    };
    let mut problems = Problems::default();
    let input = T::read(arguments, &Choices::of(project), &mut problems)?;
    problems.check()?;
    input.run(Context {
        tools,
        project,
        call,
    })
}

fn run_draft<T: Draft>(
    tools: &Tools,
    arguments: Map<String, Value>,
    call: Call,
) -> Result<ToolOutput> {
    let project = &tools.hub.project()?;
    let mut problems = Problems::default();
    let input: T = read(arguments, &Choices::of(project), &mut problems)?;
    let context = Context {
        tools,
        project,
        call,
    };
    let ready = input.check(&context, &mut problems)?;
    problems.check()?;
    T::run(ready, context)
}

/// As a CLI lists it to its model.
pub(super) fn listed(
    tool: Tool,
    audience: Audience,
    project: &ProjectState,
    choices: &Choices,
) -> Value {
    let definition = definition(tool, audience);
    json!({
        "name": tool.name(),
        "description": format!("{}{}", definition.words, (definition.also)(project)),
        "inputSchema": (definition.schema)(choices),
        "annotations": { "readOnlyHint": tool.access() == Access::Reads },
    })
}

pub(super) fn definition(tool: Tool, audience: Audience) -> Definition {
    let leads_branch = audience == Audience::Role(Role::BranchManager);
    match tool {
        Tool::MyWork => takes::<input::MyWork>(match audience {
            Audience::Own => {
                "What the user decided in this project, what was learned about it, and what is \
                 going on. Call it once before you explain, plan or change something here."
            }
            _ => {
                "Your rules, your task, what the user decided, what was learned and what is next, \
                 as they are now. Call it before anything else if your rules or your task are not \
                 in this conversation, or only in a summary of it. It counts more than the summary."
            }
        }),
        Tool::LeadProject => takes::<input::LeadProject>(
            "Take the lead of this project only when the user's own words in this chat explicitly \
             ask you to.",
        ),
        Tool::History => takes::<input::History>(
            "Project history. Give file with or without line, query, id, or nothing for recent work.",
        ),
        Tool::OpenPoints => takes::<super::points::Points>(
            "Project questions across chats. Skip tasks, plans and facts. {} lists. \
             Give add with optional for or close with result.",
        ),
        Tool::ListAgents => takes::<input::ListAgents>(
            "Who works in this project and what they are doing, which agents and teams are saved, \
             and which models can be chosen.",
        ),
        Tool::ProposePlan => takes_draft::<input::ProposePlan>(
            "Shows the user a plan of work for other agents. The user approves it, and then \
             everybody in it is started. Returns at once. `list_agents` shows who there is, so \
             call that first.",
        ),
        Tool::ChangePlan => takes_draft::<input::ChangePlan>(
            "Proposes a change to a plan that is running. The user has to approve it too. Branches \
             are described as for `propose_plan`.",
        ),
        Tool::CheckPlan => takes::<input::CheckPlan>(
            "How far a plan is and how the answers begin. Returns at once.",
        ),
        Tool::TryOut => takes_draft::<input::TryOut>(
            "Has somebody find out by trying whether something is so in the project as it is now, \
             for when the user says that it behaves otherwise than you read it, or when reading \
             leaves it open. Nobody has to approve it, and it changes nothing: it happens in a \
             copy that is thrown away. Returns at once, and the answer comes as a message. There \
             is one at a time, and another one takes its place.",
        ),
        Tool::PlanBranch => takes_draft::<input::PlanBranch>(
            "Plans the steps of your branch, or changes them. They start by themselves, without \
             anybody's approval. Returns at once. `list_agents` shows who there is, so call that \
             first.",
        ),
        Tool::CheckBranch => takes::<input::CheckBranch>(
            "How far your branch is and how the answers begin, or one step with all of its answer. \
             Returns at once.",
        ),
        Tool::SendBack if leads_branch => takes::<input::SendStepBack>(
            "Has a step of your branch done again, because the result is not right yet.",
        ),
        Tool::SendBack => takes::<input::SendBranchBack>(
            "Has a branch worked on again, because the result is not what the user asked for.",
        ),
        Tool::Tell => takes::<input::Tell>(match leads_branch {
            true => {
                "Sends a message to whoever does a step of your branch, such as the answer to a \
                 question."
            }
            false => "Sends a message to whoever leads a branch, such as the answer to a question.",
        }),
        Tool::TellUser => takes::<input::TellUser>(
            "Sends a complete message to the user in Intendo. They don't see your terminal, so \
             don't say it there again.",
        ),
        Tool::AskManager => takes::<input::AskManager>(
            "Asks whoever leads the work for a decision. The answer comes as a message, so end \
             your turn after this.",
        ),
        Tool::Finish => {
            let words = "Hands in your work once it is complete. End your turn after this.";
            match audience {
                Audience::Role(Role::BranchManager) => takes::<input::FinishBranch>(
                    "Hands your branch to the user. Call it only when every step is done. To end \
                     your turn before that, just stop.",
                ),
                Audience::Role(Role::Runner) => takes::<input::FinishTryOut>(words),
                Audience::Role(role) if role.judges() => takes::<input::FinishVerdict>(words),
                _ => takes::<input::Finish>(words),
            }
        }
        Tool::Remember => {
            let words = "Keeps one fact that others would otherwise get wrong or find out again. \
                         Whoever has to know it is told when they start, and `my_work` gives it \
                         back to you. If one that you were told is not true any more, name it in \
                         `instead_of`.";
            match audience {
                Audience::Role(role) if role.is_on_a_branch() => {
                    takes::<input::RememberOnBranch>(words)
                }
                Audience::Role(_) => takes::<input::Remember>(words),
                Audience::Own | Audience::Leading => takes::<input::RememberForAll>(words),
            }
        }
        Tool::AskAgent => takes::<input::AskAgent>(
            "Has another agent in this project do something and returns its answer. A busy agent \
             does it next. It knows nothing of this conversation, so the task must say everything \
             it needs.",
        ),
        Tool::CheckRequest => takes::<input::CheckRequest>(
            "Waits for the answer to a request that you made with ask_agent.",
        ),
        Tool::Reply => takes::<input::Reply>("Answers a request that another agent gave you."),
        Tool::StartAgent => takes::<input::StartAgent>(
            "Starts an agent in a terminal of its own, where the user sees it: a saved one, or a \
             new one with the given cli. It works on its task by itself and does not report back. \
             To get an answer, start it without a task and then use ask_agent.",
        ),
        Tool::StopAgent => takes::<input::StopAgent>("Ends an agent that you started."),
        Tool::NameAgent => takes::<input::NameAgent>(
            "Gives a chat of the user's own a name and a part in the project, once the user has \
             said who does what. Everybody can then ask it by that name.",
        ),
        Tool::Look => takes::<crate::look::Input>(
            "Run a program and see its terminal screen and colours. Try all you want to try in one \
             call, with `then`.",
        ),
    }
}
