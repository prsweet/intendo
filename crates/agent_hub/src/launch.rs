//! What an agent is started with: its standing instructions, our tools and a folder
//! for the files that its CLI is pointed to.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use agent_files::{Memory, ProjectFiles};
use agent_hub_client::{HubLocation, Project, ROLE_VARIABLE, Role, Tool};
use agent_launch::{Assignment, ToolServer};
use anyhow::{Context as _, Result, bail};

use crate::core::{Launch, Program, Ticket};
use crate::files;

const SESSIONS_FOLDER: &str = "sessions";
/// The facts that an agent was started with, to tell which came later.
const KNOWN_FACTS: &str = "memory.md";
const CORRECT_IT: &str = "If one of these is not true, or your work ends that, take it back with \
                          `remember` and `instead_of`.";

pub struct Prepared {
    /// For the user's shell.
    pub line: String,
    pub has_message: bool,
    pub resumed: bool,
}

/// The folder with the files of a start.
pub fn session(directory: &Path, ticket: Ticket) -> PathBuf {
    directory.join(SESSIONS_FOLDER).join(ticket.0.to_string())
}

/// The rules that an agent was started with, for as long as its session is there.
pub fn rules_of(session: &Path) -> Option<String> {
    let rules = std::fs::read_to_string(agent_launch::rules_path(session)).ok()?;
    (!rules.trim().is_empty()).then_some(rules)
}

/// Reads and writes files, so it blocks.
pub fn prepare(location: &HubLocation, ticket: Ticket, launch: &Launch) -> Result<Prepared> {
    let recipe = match &launch.program {
        Program::Command(command) => {
            return Ok(Prepared {
                line: command.clone(),
                has_message: false,
                resumed: false,
            });
        }
        Program::Cli { id, model, effort } => Recipe {
            cli: id.clone(),
            model: model.clone(),
            effort: effort.clone(),
            role: None,
            instructions: String::new(),
            facts: String::new(),
        },
        Program::Agent {
            name,
            model,
            effort,
            role,
        } => saved_agent(launch, name, model.clone(), effort.clone(), *role)?,
    };
    let Recipe {
        cli: id,
        model,
        effort,
        role,
        instructions,
        facts,
    } = recipe;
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
    let files = files::project(project.root())?;
    let all_worktrees = files.worktrees()?;
    let kept = [
        files.home().folder().to_owned(),
        // The user can have them elsewhere.
        all_worktrees.clone(),
        location.directory().to_owned(),
    ];
    // Whoever leads reads what the others write, which is not in its own folder.
    let worktrees = match role {
        Some(Role::ProjectManager | Role::BranchManager) => Some(all_worktrees),
        _ => None,
    };
    let goes_on_with = launch.goes_on_with.clone();
    let goes_on_with = goes_on_with.filter(|it| agent_launch::can_go_on(cli, it, directory));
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
        conversation: &uuid::Uuid::new_v4().simple().to_string(),
        goes_on_with: goes_on_with.as_deref(),
        home: &std::env::home_dir().context("it is not known where your home folder is")?,
        kept: &kept,
        tools: &tools,
        worktrees: worktrees.as_deref(),
    })?;
    for (path, contents) in &start.files {
        write(path, contents)?;
    }
    write(&session.join(KNOWN_FACTS), &facts)?;
    Ok(Prepared {
        line: start.line,
        has_message: start.has_message,
        resumed: goes_on_with.is_some(),
    })
}

struct Recipe {
    /// Its id.
    cli: String,
    model: Option<String>,
    effort: Option<String>,
    role: Option<Role>,
    instructions: String,
    /// What it remembers, which is in its instructions too.
    facts: String,
}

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
    let facts = facts_of(&files, name)?;
    let corrects = role.tools().contains(&Tool::Remember) && !facts.is_empty();
    let mut parts = vec![role.instructions().to_owned(), agent.instructions];
    parts.push(facts.clone());
    parts.extend(corrects.then(|| CORRECT_IT.to_owned()));
    if role == Role::ProjectManager {
        parts.push(files.manager_notes()?);
    }
    parts.retain(|part| !part.trim().is_empty());
    Ok(Recipe {
        cli: id,
        model: model.or(own_model),
        effort: effort.or(own_effort),
        role: Some(role),
        instructions: parts.join("\n\n"),
        facts,
    })
}

/// What the agent of this name remembers: of the project, and of its own.
fn facts_of(files: &ProjectFiles, name: &str) -> Result<String> {
    let memories = [
        (
            "What agents have learned in this project. If two of these differ, the later one counts:",
            Memory::Project,
        ),
        (
            "What you keep in mind in this project:",
            Memory::Agent(name),
        ),
    ];
    let mut parts = Vec::new();
    for (title, memory) in memories {
        let facts = files.memory(memory)?;
        if !facts.trim().is_empty() {
            parts.push(format!("{title}\n{facts}"));
        }
    }
    Ok(parts.join("\n\n"))
}

/// The facts that the agent of this name was not started with. `session`: the folder with
/// the files of its start, if that is known.
pub fn learned_since(
    files: &ProjectFiles,
    name: &str,
    session: Option<&Path>,
) -> Result<Option<String>> {
    // Whoever started before there was this file is told all of them.
    let known = session.and_then(|it| std::fs::read_to_string(it.join(KNOWN_FACTS)).ok());
    let known = known.unwrap_or_default();
    let known = known.lines().collect::<BTreeSet<_>>();
    let mut new = Vec::new();
    for memory in [Memory::Project, Memory::Agent(name)] {
        let facts = files.memory(memory)?;
        let facts = facts.lines().filter(|line| !line.trim().is_empty());
        new.extend(
            facts
                .filter(|line| !known.contains(line))
                .map(str::to_owned),
        );
    }
    Ok((!new.is_empty()).then(|| {
        format!(
            "What was learned in this project since you started:\n{}",
            new.join("\n")
        )
    }))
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

#[cfg(test)]
mod tests {
    use agent_files::Home;

    use super::*;

    #[test]
    fn an_agent_is_told_again_only_what_it_was_not_started_with() {
        let folder = tempfile::tempdir().expect("a folder");
        let root = folder.path().join("shop");
        std::fs::create_dir(&root).expect("the project");
        let home = Home::at(folder.path().join("home"));
        let files = home.project(&root).expect("its files");
        let session = folder.path().join("session");
        let remember = |memory, fact| files.remember(memory, fact).expect("a fact");

        remember(Memory::Project, "Tests are slow");
        remember(Memory::Agent("worker"), "Look at the theme too");
        let known = facts_of(&files, "worker").expect("the facts");
        write(&session.join(KNOWN_FACTS), &known).expect("the file");
        let learned = |session| learned_since(&files, "worker", session).expect("the facts");
        assert_eq!(learned(Some(session.as_path())), None);

        remember(Memory::Project, "Use `just`");
        remember(Memory::Agent("somebody-else"), "Mine");
        let new = learned(Some(session.as_path())).expect("a new fact");
        assert!(new.ends_with(":\n- Use `just`"), "{new}");
        let all = learned(None).expect("all of them");
        assert_eq!(all.lines().count(), 4);
    }
}
