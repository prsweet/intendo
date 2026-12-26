//! OpenCode.

use anyhow::Result;

use super::{AgentCli, Recipe};
use crate::start::{PlainMessage, plain_start};
use crate::{Assignment, Start};

pub(super) const CLI: AgentCli = AgentCli {
    id: "opencode",
    name: "OpenCode",
    program: "opencode",
    chat_id: "opencode",
    reports_status: true,
    recipe: &OpenCode,
};

#[derive(Debug)]
struct OpenCode;

impl Recipe for OpenCode {
    fn start(&self, assignment: &Assignment) -> Result<Start> {
        Ok(plain_start(
            assignment,
            None,
            None,
            PlainMessage::After("--prompt"),
        ))
    }
}
