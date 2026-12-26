//! Amp.

use anyhow::Result;

use super::{AgentCli, Recipe};
use crate::start::{PlainMessage, plain_start};
use crate::{Assignment, Start};

pub(super) const CLI: AgentCli = AgentCli {
    id: "amp",
    name: "Amp",
    program: "amp",
    chat_id: "amp-acp",
    reports_status: false,
    recipe: &Amp,
};

#[derive(Debug)]
struct Amp;

impl Recipe for Amp {
    fn start(&self, assignment: &Assignment) -> Result<Start> {
        Ok(plain_start(assignment, None, None, PlainMessage::Nowhere))
    }
}
