//! What an agent is started with: its standing instructions, our tools and a folder
//! for the files that its CLI is pointed to.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use agent_hub_client::{HubLocation, Project, ROLE_VARIABLE, Role};
use agent_launch::{Assignment, ToolServer};
use anyhow::{Context as _, Result, bail};

use crate::core::{Launch, Program, Ticket};
use crate::files;

const SESSIONS_FOLDER: &str = "sessions";

pub struct Prepared {
    /// For the user's shell.
    pub line: String,
    pub has_message: bool,
}

/// The folder with the files of a start.
pub fn session(directory: &Path, ticket: Ticket) -> PathBuf {
    directory.join(SESSIONS_FOLDER).join(ticket.0.to_string())
}

/// Reads and writes files, so it blocks.
pub fn prepare(location: &HubLocation, ticket: Ticket, launch: &Launch) -> Result<Prepared> {
    let (id, model, effort, role, instructions) = match &launch.program {
        Program::Command(command) => {
            return Ok(Prepared {
                line: command.clone(),
                has_message: false,
            });
        }
        Program::Cli { id, model, effort } => (
            id.clone(),
            model.clone(),
            effort.clone(),
            None,
            String::new(),
        ),
        Program::Agent {
            name,
            model,
            effort,
            role,
        } => saved_agent(launch, name, model.clone(), effort.clone(), *role)?,
    };
    let cli = agent_launch::known_agents()
        .iter()
        .find(|cli| cli.id == id)
        .with_context(|| format!("{id} is not a command line agent that is known"))?;
    let directory = launch
        .directory
        .as_deref()
        .context("it was not said which folder to work in")?;
    let session = session(location.directory(), ticket);
    std::fs::create_dir_all(&session).with_context(|| format!("creating {}", session.display()))?;
    let mut environment = BTreeMap::new();
    if let Some((name, folder)) = location.environment() {
        environment.insert(name.to_owned(), folder.to_string_lossy().into_owned());
    }
    if let Some(role) = role {
        environment.insert(ROLE_VARIABLE.to_owned(), role.id().to_owned());
    }
    if let Ok(home) = std::env::var(agent_files::HOME_VARIABLE) {
        environment.insert(agent_files::HOME_VARIABLE.to_owned(), home);
    }
    let tools = ToolServer {
        program: std::env::current_exe().context("finding this program")?,
        environment,
    };
    let project = Project::of(directory);
    // Whoever leads reads what the others write, which is not in its own folder.
    let worktrees = match role {
        Some(Role::ProjectManager | Role::BranchManager) => {
            Some(files::project(project.root())?.worktrees()?)
        }
        _ => None,
    };
    let start = agent_launch::start(&Assignment {
        cli,
        model: model.as_deref(),
        effort: effort.as_deref(),
        role,
        instructions: &instructions,
        message: launch.message.as_deref(),
        folder: directory,
        project: project.root(),
        session: &session,
        tools: &tools,
        worktrees: worktrees.as_deref(),
    })?;
    for (path, contents) in &start.files {
        write(path, contents)?;
    }
    Ok(Prepared {
        line: start.line,
        has_message: start.has_message,
    })
}

type Recipe = (String, Option<String>, Option<String>, Option<Role>, String);

fn saved_agent(
    launch: &Launch,
    name: &str,
    model: Option<String>,
    effort: Option<String>,
    role: Role,
) -> Result<Recipe> {
    let directory = launch
        .directory
        .as_deref()
        .context("it was not said which folder to work in")?;
    let files = files::project(directory)?;
    let agent = files
        .agent(name)?
        .with_context(|| format!("no agent is saved as {name}"))?;
    let agent_files::Program::Cli {
        id,
        model: own_model,
        effort: own_effort,
    } = agent.program
    else {
        bail!("{name} runs a command of its own, so it can't be set up for a role");
    };
    let mut parts = vec![role.instructions().to_owned(), agent.instructions];
    let memory = files.memory(name)?;
    if !memory.trim().is_empty() {
        parts.push(format!(
            "What you learned in this project before:\n{memory}"
        ));
    }
    if role == Role::ProjectManager {
        parts.push(files.manager_notes()?);
    }
    parts.retain(|part| !part.trim().is_empty());
    Ok((
        id,
        model.or(own_model),
        effort.or(own_effort),
        Some(role),
        parts.join("\n\n"),
    ))
}

fn write(path: &PathBuf, contents: &str) -> Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)
            .with_context(|| format!("creating {}", folder.display()))?;
    }
    std::fs::write(path, contents).with_context(|| format!("writing {}", path.display()))
}

/// Removes the folders of starts that nothing uses any more.
pub fn clear_sessions(directory: &Path, in_use: &BTreeSet<Ticket>) {
    let Ok(entries) = std::fs::read_dir(directory.join(SESSIONS_FOLDER)) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let ticket = entry.file_name().to_string_lossy().parse().ok().map(Ticket);
        if ticket.is_some_and(|ticket| !in_use.contains(&ticket))
            && let Err(error) = std::fs::remove_dir_all(entry.path())
        {
            log::warn!("removing {}: {error}", entry.path().display());
        }
    }
}
