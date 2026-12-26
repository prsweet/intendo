//! Answers a command line agent that asks whether it may do something. Whatever
//! its role settles is answered at once, and the user decides about the rest.

use std::io::Read as _;

use agent_hub_client::AskPermission;
use agent_launch::{AgentCli, Hook, answer_hook, known_agents, read_hook};
use anyhow::{Context as _, Result};
use futures::executor::block_on;

use crate::hub_link::{Hub, caller};
use crate::tools;

/// How long the user has. The CLI is told to wait for longer than this.
const PATIENCE_SECONDS: u64 = 570;

/// Reads the question on standard input and prints the answer.
pub fn run(cli: &str) -> Result<()> {
    let mut agents = known_agents().iter();
    let cli = agents
        .find(|agent| agent.id == cli)
        .with_context(|| format!("there is no command line agent {cli}"))?;
    let answer = match answer(cli) {
        Ok(answer) => answer,
        Err(error) => {
            // Without a decision the CLI asks by itself, which is always safe.
            log::error!("answering {}: {error:#}", cli.name);
            answer_hook(cli, None)?
        }
    };
    println!("{answer}");
    Ok(())
}

fn answer(cli: &AgentCli) -> Result<String> {
    let mut question = String::new();
    std::io::stdin()
        .read_to_string(&mut question)
        .context("reading the question")?;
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
    }
}
