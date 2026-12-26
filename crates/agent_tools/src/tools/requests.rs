//! Asking and answering the user's other agents, and starting and stopping them.

use std::time::{Duration, Instant};

use agent_hub_client::{
    AgentChoice, AgentProgram, AnswerLater, Ask, Outcome, Reply, Request, RequestId, StartAgent,
    StopAgent, WaitForRequest,
};
use agent_launch::agent_name;
use anyhow::{Context as _, Result, bail};
use futures::executor::block_on;
use futures::future::{Either, select};

use super::{ToolOutput, Tools, input};
use crate::mcp::Call;

/// The caller hears at least this often that a request is still open.
const PROGRESS_INTERVAL: Duration = Duration::from_secs(20);
const FIRST_PROGRESS: Duration = Duration::from_secs(2);

impl Tools {
    pub(super) fn ask_agent(&self, input: input::AskAgent, call: Call) -> Result<ToolOutput> {
        let input::AskAgent { agent, task, wait } = input;
        let request = self.hub.call(Ask { agent, task })?;
        if wait == Some(false) {
            return self.answer_later(request.id, "was asked");
        }
        self.wait_for_answer(request.id, call)
    }

    pub(super) fn wait_for_answer(&self, id: RequestId, mut call: Call) -> Result<ToolOutput> {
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
                Either::Right(_) => bail!("cancelled"),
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
        Ok(ToolOutput::ok(format!(
            "{} {state} (request {id}). {how}",
            request.to.name
        )))
    }

    pub(super) fn reply(&self, input: input::Reply) -> Result<String> {
        let input::Reply { id, text } = input;
        let id = RequestId(id);
        let Request { from, .. } = self.hub.call(Reply { id, text })?;
        Ok(format!("{} has your answer to request {id}.", from.name))
    }

    pub(super) fn start_agent(&self, input: input::StartAgent) -> Result<String> {
        let input::StartAgent {
            agent,
            cli,
            model,
            effort,
            task,
        } = input;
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
        let started = self.hub.call(StartAgent {
            program,
            name,
            message: task,
            ..Default::default()
        })?;
        Ok(format!(
            "{} ({}) is starting. It works on its own and does not report back. Use ask_agent for \
             an answer.",
            started.name, started.address
        ))
    }

    pub(super) fn stop_agent(&self, input: input::StopAgent) -> Result<String> {
        let agent = input.agent;
        let stopped = self.hub.call(StopAgent { agent })?;
        Ok(format!("{} was stopped.", stopped.name))
    }
}

fn answer(request: &Request) -> ToolOutput {
    ToolOutput {
        text: request.report(),
        is_error: matches!(request.outcome, Outcome::Failed { .. }),
    }
}
