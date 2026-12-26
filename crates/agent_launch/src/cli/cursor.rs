//! Cursor.

use anyhow::Result;

use super::{AgentCli, Recipe};
use crate::start::{PlainMessage, plain_start};
use crate::{Assignment, Start};

pub(super) const CLI: AgentCli = AgentCli {
    id: "cursor-agent",
    name: "Cursor",
    program: "cursor-agent",
    chat_id: "cursor",
    reports_status: true,
    recipe: &Cursor,
};

#[derive(Debug)]
struct Cursor;

impl Recipe for Cursor {
    fn start(&self, assignment: &Assignment) -> Result<Start> {
        Ok(plain_start(assignment, None, None, PlainMessage::Nowhere))
    }
}
