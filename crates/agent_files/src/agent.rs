//! What an `agent.md` says.

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::document::{self, Fields};
use crate::{AgentFile, Program};

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentFields {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default)]
    description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cli: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<String>,
}

impl Fields for AgentFields {
    fn name(&mut self) -> &mut Option<String> {
        &mut self.name
    }
}

pub fn read(name: &str, for_all_projects: bool, contents: &str) -> Result<AgentFile> {
    let (fields, text) = document::read::<AgentFields>(name, contents)?;
    let program = match (fields.cli, fields.command) {
        (Some(id), None) => Program::Cli {
            id,
            model: fields.model,
            effort: fields.effort,
        },
        (None, Some(command)) if fields.model.is_none() && fields.effort.is_none() => {
            Program::Command(command)
        }
        (None, Some(_)) => {
            bail!("`model` and `effort` only go with `cli`: say them in the `command` itself")
        }
        (Some(_), Some(_)) => bail!("it has a `cli` and a `command`: only one of them can be"),
        (None, None) => bail!(
            "it does not say what to start: add `cli`, such as `cli: claude`, or a `command` of \
             your own"
        ),
    };
    if let Program::Cli { id: started, .. } | Program::Command(started) = &program
        && started.trim().is_empty()
    {
        bail!("`cli` or `command` is there, but empty");
    }
    Ok(AgentFile {
        name: name.to_owned(),
        description: fields.description,
        program,
        instructions: text.trim().to_owned(),
        for_all_projects,
    })
}

/// The file for `agent` under `name`, as a change of the one that is there.
pub fn write(name: &str, agent: &AgentFile, before: Option<&str>) -> Result<String> {
    let (cli, model, effort, command) = match agent.program.clone() {
        Program::Cli { id, model, effort } => (Some(id), model, effort, None),
        Program::Command(command) => (None, None, None, Some(command)),
    };
    let fields = AgentFields {
        name: None,
        description: agent.description.clone(),
        cli,
        model,
        effort,
        command,
    };
    let contents = match before {
        Some(before) => document::change(name, before, fields, Some(&agent.instructions))?,
        None => document::new(name, fields, &agent.instructions)?,
    };
    read(name, agent.for_all_projects, &contents)?;
    Ok(contents)
}
