//! Gemini.

use anyhow::Result;

use super::{AgentCli, Recipe};
use crate::start::{PlainMessage, plain_start};
use crate::{Assignment, Start};

pub(super) const CLI: AgentCli = AgentCli {
    id: "gemini",
    name: "Gemini",
    program: "gemini",
    chat_id: "gemini",
    reports_status: false,
    recipe: &Gemini,
};

#[derive(Debug)]
struct Gemini;

impl Recipe for Gemini {
    fn start(&self, assignment: &Assignment) -> Result<Start> {
        Ok(plain_start(assignment, None, None, PlainMessage::Nowhere))
    }
}
