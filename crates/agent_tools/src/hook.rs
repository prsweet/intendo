//! Answers a command line agent that asks whether it may do something. Whatever
//! its role settles is answered at once, and the user decides about the rest.
//! Also passes on what the chat in it says, if it hands that over.

use std::io::Read as _;

use agent_hub_client::AskPermission;
use agent_launch::{AgentCli, Hook, answer_hook, known_agents, read_hook};
use anyhow::{Context as _, Result};
use futures::executor::block_on;

use crate::hub_link::{Hub, caller};
use crate::tools;

/// How long the user has. The CLI is told to wait for longer than this.
const PATIENCE_SECONDS: u64 = 570;

/// Takes the question from standard input, or from `said` if the CLI gives it as an argument,
/// and prints the answer.
pub fn run(cli: &str, said: Option<&str>) -> Result<()> {
    let mut agents = known_agents().iter();
    let cli = agents
        .find(|agent| agent.id == cli)
        .with_context(|| format!("there is no command line agent {cli}"))?;
    let answer = match answer(cli, said) {
        Ok(answer) => answer,
        Err(error) => {
            // Without a decision the CLI asks by itself, which is always safe.
            log::error!("answering {}: {error:#}", cli.name);
            answer_hook(cli, None)?
        }
    };
    // Even an empty line would be told to the model.
    if !answer.is_empty() {
        println!("{answer}");
    }
    Ok(())
}

fn answer(cli: &AgentCli, said: Option<&str>) -> Result<String> {
    let question = match said {
        Some(said) => said.to_owned(),
        None => {
            let mut question = String::new();
            std::io::stdin()
                .read_to_string(&mut question)
                .context("reading the question")?;
            question
        }
    };
    match read_hook(cli, tools::role()?, &question)? {
        Hook::Decided(answer) => Ok(answer),
        Hook::AsksUser { tool, detail } => {
            let (hub, _events) = Hub::find()?.connect(&caller("hook")?)?;
            let permitted = block_on(hub.call(AskPermission {
                tool,
                detail,
                seconds: PATIENCE_SECONDS,
            }))?;
            answer_hook(cli, permitted.allowed)
        }
        Hook::Turn(report) => {
            let (hub, _events) = Hub::find()?.connect(&caller("hook")?)?;
            block_on(hub.call(report))?;
            answer_hook(cli, None)
        }
    }
}
