//! What an agent finds out about the project and itself, and taking the lead.

use agent_hub_client::{History, LeadProject, MyWork, ProjectState, WatchProject, now_ms};
use anyhow::{Context as _, Result, bail};
use serde_json::{Map, Value};

use super::definitions::{Context, Input};
use super::schema::{Choices, Problems};
use super::{ToolOutput, input, words};

impl Input for input::MyWork {
    fn run(self, context: Context) -> Result<ToolOutput> {
        Ok(context.tools.hub.call(MyWork {})?.text.into())
    }
}

impl Input for input::LeadProject {
    const NEEDS_THE_PROJECT: bool = false;

    fn run(self, context: Context) -> Result<ToolOutput> {
        let led = context.tools.hub.call(LeadProject {
            terminal: self.terminal,
            folder: self.folder.map(Into::into),
        })?;
        Ok(led.text.into())
    }
}

impl Input for input::History {
    const NEEDS_THE_PROJECT: bool = false;

    fn run(self, context: Context) -> Result<ToolOutput> {
        let question = match (self.file, self.line, self.query, self.id) {
            (Some(file), Some(line), None, None) => History::Line {
                file,
                line: line.get(),
            },
            (Some(file), None, None, None) => History::File { file },
            (None, None, Some(query), None) => History::Search { query },
            (None, None, None, Some(id)) => History::Detail { id },
            (None, None, None, None) => History::Recent {},
            _ => {
                bail!("give file with or without line, query, id, or no arguments for recent work")
            }
        };
        Ok(context.tools.hub.call(question)?.text.into())
    }
}

impl Input for input::ListAgents {
    const NEEDS_THE_PROJECT: bool = false;

    fn run(self, context: Context) -> Result<ToolOutput> {
        let tools = context.tools;
        let project = &tools.hub.call(WatchProject { directory: None })?;
        if !project.connected {
            bail!("Herdr is not running, so no agent can be reached");
        }
        let caller = tools.hub.caller_in(project);
        let role = tools.audience().role();
        Ok(words::everybody(project, caller, role, now_ms()).into())
    }
}

impl Input for crate::look::Input {
    /// A program belongs to this server and survives the hub being replaced.
    const NEEDS_THE_PROJECT: bool = false;

    fn run(self, context: Context) -> Result<ToolOutput> {
        let Context { tools, .. } = context;
        Ok(tools.look.show(self, tools.role)?.into())
    }

    /// A space is a keystroke. The other tools treat blank text as absent.
    fn read(arguments: Map<String, Value>, _: &Choices, _: &mut Problems) -> Result<Self> {
        serde_json::from_value(Value::Object(arguments)).context(
            "give a command or text as a string, keys as a list and sizes as whole numbers",
        )
    }

    fn also(_: &ProjectState) -> String {
        match agent_launch::program_uses_own_lock() {
            true => " The program reaches only this computer.".to_owned(),
            false => String::new(),
        }
    }
}
