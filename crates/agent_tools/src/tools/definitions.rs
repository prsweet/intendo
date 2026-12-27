//! The tools as a CLI lists them to its model.

use agent_hub_client::{ProjectState, Role, Tool};
use serde_json::{Value, json};

use super::input;
use super::schema::{Choices, schema_of, without_descriptions};
use super::words::who_can_be_asked;

pub fn definitions(role: Option<Role>, tools: &[Tool], project: &ProjectState) -> Value {
    let choices = Choices::of(project);
    let definition = |tool: &Tool| {
        json!({
            "name": tool.name(),
            "description": description(*tool, role, project),
            "inputSchema": schema(*tool, role, &choices),
            "annotations": { "readOnlyHint": only_reads(*tool) },
        })
    };
    tools.iter().map(definition).collect()
}

fn schema(tool: Tool, role: Option<Role>, choices: &Choices) -> Value {
    match tool {
        Tool::History => json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "file": {"type": "string", "description": "Project-relative path."},
                "line": {"type": "integer", "minimum": 1, "description": "Line in HEAD, from 1."},
                "query": {"type": "string", "description": "Topic or literal text."},
                "id": {"type": "string", "description": "Job id for full details."}
            }
        }),
        Tool::MyWork | Tool::ListAgents => schema_of::<input::Nothing>(choices),
        Tool::LeadProject => schema_of::<input::LeadProject>(choices),
        Tool::ProposePlan => schema_of::<input::ProposePlan>(choices),
        Tool::ChangePlan => {
            // Each request of an agent carries all of this, and whoever has this tool has
            // `propose_plan` too, which explains what a branch is.
            let mut schema = schema_of::<input::ChangePlan>(choices);
            if let Some(branch) = schema.pointer_mut("/properties/branches/items") {
                without_descriptions(branch);
            }
            schema
        }
        Tool::CheckPlan => schema_of::<input::CheckPlan>(choices),
        Tool::TryOut => {
            let mut schema = schema_of::<input::TryOut>(choices);
            if let Some(agent) = schema.pointer_mut("/properties/agent/properties") {
                without_descriptions(agent);
            }
            schema
        }
        Tool::PlanBranch => schema_of::<input::PlanBranch>(choices),
        Tool::CheckBranch => schema_of::<input::CheckBranch>(choices),
        Tool::SendBack => schema_of::<input::SendBack>(choices),
        Tool::Tell => schema_of::<input::Tell>(choices),
        Tool::TellUser => schema_of::<input::TellUser>(choices),
        Tool::AskManager => schema_of::<input::AskManager>(choices),
        Tool::Look => schema_of::<crate::look::Input>(choices),
        Tool::Finish if role.is_some_and(Role::judges) => {
            schema_of::<input::FinishVerdict>(choices)
        }
        Tool::Finish if role == Some(Role::BranchManager) => {
            schema_of::<input::FinishBranch>(choices)
        }
        Tool::Finish if role == Some(Role::Runner) => schema_of::<input::FinishTryOut>(choices),
        Tool::Finish => schema_of::<input::Finish>(choices),
        Tool::Remember if role.is_some_and(Role::is_on_a_branch) => {
            schema_of::<input::RememberOnBranch>(choices)
        }
        Tool::Remember if role.is_none() => schema_of::<input::RememberForAll>(choices),
        Tool::Remember => schema_of::<input::Remember>(choices),
        Tool::AskAgent => schema_of::<input::AskAgent>(choices),
        Tool::CheckRequest => schema_of::<input::CheckRequest>(choices),
        Tool::Reply => schema_of::<input::Reply>(choices),
        Tool::StartAgent => schema_of::<input::StartAgent>(choices),
        Tool::StopAgent => schema_of::<input::StopAgent>(choices),
    }
}

fn description(tool: Tool, role: Option<Role>, project: &ProjectState) -> String {
    let leads_branch = role == Some(Role::BranchManager);
    let text = match tool {
        Tool::LeadProject => {
            "Take the lead of this project only when the user's own words in this chat explicitly ask you to."
        }
        Tool::History => {
            "Project history. Give file and line, query, id, or nothing for recent work."
        }
        Tool::MyWork if role.is_none() => {
            "What the user decided in this project, what was learned about it, and what is going \
             on. Call it once before you explain, plan or change something here."
        }
        Tool::MyWork => {
            "Your rules, your task, what the user decided, what was learned and what is next, as \
             they are now. Call it before anything else if your rules or your task are not in this \
             conversation, or only in a summary of it. It counts more than the summary."
        }
        Tool::ListAgents => {
            "Who works in this project and what they are doing, which agents and teams are saved, \
             and which models can be chosen."
        }
        Tool::ProposePlan => {
            "Shows the user a plan of work for other agents. The user approves it, and then \
             everybody in it is started. Returns at once. `list_agents` shows who there is, so \
             call that first."
        }
        Tool::ChangePlan => {
            "Proposes a change to a plan that is running. The user has to approve it too. Branches \
             are described as for `propose_plan`."
        }
        Tool::CheckPlan => "How far a plan is and how the answers begin. Returns at once.",
        Tool::TryOut => {
            "Has somebody find out by trying whether something is so in the project as it is now, \
             for when the user says that it behaves otherwise than you read it, or when reading \
             leaves it open. Nobody has to approve it, and it changes nothing: it happens in a \
             copy that is thrown away. Returns at once, and the answer comes as a message. There \
             is one at a time, and another one takes its place."
        }
        Tool::PlanBranch => {
            "Plans the steps of your branch, or changes them. They start by themselves, without \
             anybody's approval. Returns at once. `list_agents` shows who there is, so call that \
             first."
        }
        Tool::CheckBranch => {
            "How far your branch is and how the answers begin, or one step with all of its answer. \
             Returns at once."
        }
        Tool::SendBack if leads_branch => {
            "Has a step of your branch done again, because the result is not right yet."
        }
        Tool::SendBack => {
            "Has a branch worked on again, because the result is not what the user asked for."
        }
        Tool::Tell if leads_branch => {
            "Sends a message to whoever does a step of your branch, such as the answer to a \
             question."
        }
        Tool::Tell => {
            "Sends a message to whoever leads a branch, such as the answer to a question."
        }
        Tool::TellUser => {
            "Sends a message to the user in Intendo, where they may read nothing else of you. So put \
             all of the answer into it, as Markdown, and don't say it again outside of it."
        }
        Tool::AskManager => {
            "Asks whoever leads the work for a decision. The answer comes as a message, so end \
             your turn after this."
        }
        Tool::Look => {
            let mut text =
                "Run a program and see its terminal screen and colours. Try all you want to try in \
                 one call, with `then`."
                    .to_owned();
            if agent_launch::program_uses_own_lock() {
                text.push_str(" The program reaches only this computer.");
            }
            return text;
        }
        Tool::Finish if leads_branch => {
            "Hands your branch to the user. Call it only when every step is done. To end your \
             turn before that, just stop."
        }
        Tool::Finish => "Hands in your work once it is complete. End your turn after this.",
        Tool::Remember => {
            "Keeps one fact that others would otherwise get wrong or find out again. Whoever has to \
             know it is told when they start, and `my_work` gives it back to you. If one that you \
             were told is not true any more, name it in `instead_of`."
        }
        Tool::AskAgent => {
            let who = who_can_be_asked(project);
            return format!(
                "Has another agent in this project do something and returns its answer. A busy \
                 agent does it next. It knows nothing of this conversation, so the task must say \
                 everything it needs.{who}"
            );
        }
        Tool::CheckRequest => "Waits for the answer to a request that you made with ask_agent.",
        Tool::Reply => "Answers a request that another agent gave you.",
        Tool::StartAgent => {
            "Starts an agent in a terminal of its own, where the user sees it: a saved one, or a \
             new one with the given cli. It works on its task by itself and does not report back. \
             To get an answer, start it without a task and then use ask_agent."
        }
        Tool::StopAgent => "Ends an agent that you started.",
    };
    text.to_owned()
}

/// Whether a CLI may call it without asking the user first.
fn only_reads(tool: Tool) -> bool {
    matches!(
        tool,
        Tool::History
            | Tool::MyWork
            | Tool::ListAgents
            | Tool::CheckPlan
            | Tool::CheckBranch
            | Tool::CheckRequest
    )
}
