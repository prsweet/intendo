//! Grok.

use agent_hub_client::Model;
use anyhow::{Result, bail};

use super::{AgentCli, Recipe};
use crate::models::{Offer, Question};
use crate::start::{PlainMessage, plain_start};
use crate::{Assignment, Start};

pub(super) const CLI: AgentCli = AgentCli {
    id: "grok",
    name: "Grok",
    program: "grok",
    chat_id: "grok-build",
    reports_status: true,
    recipe: &Grok,
};

#[derive(Debug)]
struct Grok;

impl Recipe for Grok {
    fn start(&self, assignment: &Assignment) -> Result<Start> {
        Ok(plain_start(
            assignment,
            Some("--model"),
            Some("--reasoning-effort"),
            PlainMessage::Last,
        ))
    }

    fn questions(&self) -> &'static [Question] {
        &[Question {
            arguments: &["models"],
            input: None,
            read: read_models,
        }]
    }
}

pub(crate) fn read_models(output: &str, offer: &mut Offer) -> Result<()> {
    offer.models = output
        .lines()
        .skip_while(|line| !line.starts_with("Available models"))
        .skip(1)
        .filter_map(|line| line.split_whitespace().nth(1))
        .map(|id| Model::new(id, id))
        .collect();
    if offer.models.is_empty() {
        bail!("there are no models in the list");
    }
    Ok(())
}
