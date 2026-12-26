//! pi.

use agent_hub_client::Model;
use anyhow::{Result, bail};

use super::{AgentCli, Recipe};
use crate::models::{Offer, Question};
use crate::start::{PlainMessage, plain_start};
use crate::{Assignment, Start};

pub(super) const CLI: AgentCli = AgentCli {
    id: "pi",
    name: "pi",
    program: "pi",
    chat_id: "pi-acp",
    reports_status: false,
    recipe: &Pi,
};

#[derive(Debug)]
struct Pi;

impl Recipe for Pi {
    fn start(&self, assignment: &Assignment) -> Result<Start> {
        Ok(plain_start(
            assignment,
            Some("--model"),
            Some("--thinking"),
            PlainMessage::Bare,
        ))
    }

    fn questions(&self) -> &'static [Question] {
        &[Question {
            arguments: &["--list-models"],
            input: None,
            read: read_models,
        }]
    }
}

/// From its table: provider, model, context, output, thinking, images.
pub(crate) fn read_models(output: &str, offer: &mut Offer) -> Result<()> {
    offer.models = output
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut columns = line.split_whitespace();
            let (provider, model) = (columns.next()?, columns.next()?);
            let thinks = columns.nth(2) == Some("yes");
            let efforts: &[&str] = if thinks {
                &["off", "minimal", "low", "medium", "high", "xhigh"]
            } else {
                &[]
            };
            Some(Model {
                efforts: efforts.iter().map(|effort| (*effort).to_owned()).collect(),
                ..Model::new(format!("{provider}/{model}"), model)
            })
        })
        .collect();
    if offer.models.is_empty() {
        bail!("there are no models in the list");
    }
    Ok(())
}
