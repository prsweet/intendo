//! Asking and answering the user's other agents, and starting and stopping them.

use std::time::{Duration, Instant};

use agent_hub_client::{
    AgentChoice, AgentProgram, AnswerLater, Ask, NameAgent, Outcome, ProjectState, Reply, Request,
    RequestId, StartAgent, StopAgent, WaitForRequest,
};
use agent_launch::agent_name;
use anyhow::{Context as _, Result, bail};
use futures::executor::block_on;
use futures::future::{Either, select};

use super::definitions::{Context, Input};
use super::words::who_can_be_asked;
use super::{ToolOutput, Tools, input};
use crate::mcp::Call;

/// The caller hears at least this often that a request is still open.
const PROGRESS_INTERVAL: Duration = Duration::from_secs(20);
const FIRST_PROGRESS: Duration = Duration::from_secs(2);

impl Input for input::AskAgent {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let Context { tools, call, .. } = context;
        let Self { agent, task, wait } = self;
        let request = tools.hub.call(Ask { agent, task })?;
        if wait == Some(false) {
            return tools.answer_later(request.id, "was asked");
        }
        tools.wait_for_answer(request.id, call)
    }

    fn also(project: &ProjectState) -> String {
        who_can_be_asked(project)
    }
}

impl Input for input::CheckRequest {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let Context { tools, call, .. } = context;
        tools.wait_for_answer(RequestId(self.id), call)
    }
}

impl Input for input::Reply {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let id = RequestId(self.id);
        let text = self.text;
        let Request { from, .. } = context.tools.hub.call(Reply { id, text })?;
        Ok(format!("{} has your answer to request {id}.", from.name).into())
    }
}

impl Input for input::StartAgent {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let Self {
            agent,
            cli,
            model,
            effort,
            task,
        } = self;
        let (program, name) = match cli {
            Some(id) => {
                let name = agent_name(&agent).context("agent: needs letters or digits")?;
                (AgentProgram::Cli { id, model, effort }, Some(name))
            }
            None => {
                let choice = AgentChoice::Saved {
                    name: agent,
                    model,
                    effort,
                    why: None,
                };
                (AgentProgram::Agent(choice), None)
            }
        };
        let started = context.tools.hub.call(StartAgent {
            program,
            name,
            message: task,
            ..Default::default()
        })?;
        Ok(format!(
            "{} ({}) is starting. It works on its own and does not report back. Use ask_agent for \
             an answer.",
            started.name, started.address
        )
        .into())
    }
}

impl Input for input::StopAgent {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let agent = self.agent;
        let stopped = context.tools.hub.call(StopAgent { agent })?;
        Ok(format!("{} was stopped.", stopped.name).into())
    }
}

impl Input for input::NameAgent {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let Self {
            agent,
            name,
            part,
            leaves,
        } = self;
        let before = agent.clone();
        let named = context.tools.hub.call(NameAgent {
            agent,
            name,
            part,
            leaves,
        })?;
        let text = match named.waits_for_user {
            true => format!(
                "{before} is in another project, so the user is asked in Intendo whether it may \
                 join this one. Tell them. Nothing changes until they have said yes, within five \
                 minutes. `list_agents` shows it then."
            ),
            false => format!("{before} is called {} now.", named.party.name),
        };
        Ok(text.into())
    }
}

impl Tools {
    fn wait_for_answer(&self, id: RequestId, mut call: Call) -> Result<ToolOutput> {
        let started = Instant::now();
        let mut interval = FIRST_PROGRESS;
        loop {
            let left = self
                .hold
                .map(|hold| hold.saturating_sub(started.elapsed()))
                .unwrap_or(Duration::MAX);
            if left.is_zero() {
                return self.answer_later(id, "is still busy with it");
            }
            let client = self.hub.client()?;
            let wait = client.call(WaitForRequest {
                id,
                seconds: interval.min(left).as_secs().max(1),
            });
            let progress = match block_on(select(Box::pin(wait), &mut call.cancelled)) {
                Either::Left((progress, _)) => progress,
                Either::Right(_) => {
                    // The other agent goes on with it, and the caller may not even have
                    // heard the number to ask for the answer.
                    self.hub.call(AnswerLater { id })?;
                    bail!("cancelled")
                }
            };
            match progress {
                Ok(progress) if progress.request.outcome.is_open() => {
                    call.report_progress(&progress.note);
                }
                Ok(progress) => return Ok(answer(&progress.request)),
                // A new hub goes on with the same requests.
                Err(_) if !client.is_connected() => {}
                Err(error) => return Err(error),
            }
            interval = PROGRESS_INTERVAL;
        }
    }

    /// Lets the caller go on, and has it told once the answer is there.
    fn answer_later(&self, id: RequestId, state: &str) -> Result<ToolOutput> {
        let request = self.hub.call(AnswerLater { id })?;
        if !request.outcome.is_open() {
            return Ok(answer(&request));
        }
        let how = match self.hub.has_terminal() {
            true => "The answer comes to you as a message, so go on with something else or stop."
                .to_owned(),
            false => format!("Call check_request with id {id} to get the answer."),
        };
        Ok(format!("{} {state} (request {id}). {how}", request.to.name).into())
    }
}

fn answer(request: &Request) -> ToolOutput {
    ToolOutput {
        text: request.report(),
        is_error: matches!(request.outcome, Outcome::Failed { .. }),
    }
}
