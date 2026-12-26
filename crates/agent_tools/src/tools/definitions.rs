//! The tools as a CLI lists them to its model.

use agent_hub_client::{ProjectState, Role, Tool};
use serde_json::{Value, json};

use super::input;
use super::schema::{Choices, schema_of};
use super::words::{who_can_be_asked, who_can_work};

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
        Tool::ListAgents => schema_of::<input::Nothing>(choices),
        Tool::ProposePlan => schema_of::<input::ProposePlan>(choices),
        Tool::ChangePlan => schema_of::<input::ChangePlan>(choices),
        Tool::CheckPlan => schema_of::<input::CheckPlan>(choices),
        Tool::PlanBranch => schema_of::<input::PlanBranch>(choices),
        Tool::CheckBranch => schema_of::<input::CheckBranch>(choices),
        Tool::SendBack => schema_of::<input::SendBack>(choices),
        Tool::Tell => schema_of::<input::Tell>(choices),
        Tool::AskManager => schema_of::<input::AskManager>(choices),
        Tool::Finish if role == Some(Role::Reviewer) => schema_of::<input::FinishReview>(choices),
        Tool::Finish => schema_of::<input::Finish>(choices),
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
        Tool::ListAgents => {
            "Who works in this project and what they are doing, which agents and teams are saved, \
             and which models can be chosen."
        }
        Tool::ProposePlan => {
            let who = who_can_work(project);
            return format!(
                "Shows the user a plan of work for other agents. The user approves it, and then \
                 everybody in it is started. Returns at once.{who}"
            );
        }
        Tool::ChangePlan => {
            "Proposes a change to a plan that is running. The user has to approve it too. Agents \
             are chosen as for propose_plan."
        }
        Tool::CheckPlan => "How far a plan is and how the answers begin. Returns at once.",
        Tool::PlanBranch => {
            let who = who_can_work(project);
            return format!(
                "Plans the steps of your branch, or changes them. They start by themselves, \
                 without anybody's approval. Returns at once.{who}"
            );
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
        Tool::AskManager => {
            "Asks whoever leads the work for a decision. The answer comes as a message, so end \
             your turn after this."
        }
        Tool::Finish if leads_branch => {
            "Hands your branch to the user. Call it only when every step is done. To end your \
             turn before that, just stop."
        }
        Tool::Finish => "Hands in your work once it is complete. End your turn after this.",
        Tool::Remember => {
            "Keeps one fact for the next time that you work in this project, in another \
             conversation. Not what only holds for this folder or this run."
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
        Tool::ListAgents | Tool::CheckPlan | Tool::CheckBranch | Tool::CheckRequest
    )
}
