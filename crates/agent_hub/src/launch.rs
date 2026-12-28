//! What an agent is started with: its standing instructions, our tools and a folder
//! for the files that its CLI is pointed to.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use agent_files::{Memory, ProjectFiles};
use agent_hub_client::{Audience, HubLocation, Project, ROLE_VARIABLE, Role, Tool};
use agent_launch::{Assignment, ToolServer};
use anyhow::{Context as _, Result, bail};

use crate::core::{Launch, Program, Ticket};
use crate::facts::{Facts, TakenOut};
use crate::files;

const SESSIONS_FOLDER: &str = "sessions";
const STANDING: &str = "standing.md";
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

pub fn recalled_rules(
    files: &ProjectFiles,
    name: &str,
    role: Role,
    session: Option<&Path>,
    taken_out: &TakenOut,
) -> Result<String> {
    let rules = match session {
        Some(session) => standing(session)?,
        None => String::new(),
    };
    Ok(agent_launch::with_facts(
        rules,
        &facts_of(files, name, role, taken_out)?,
    ))
}

fn standing(session: &Path) -> Result<String> {
    if let Some(rules) = read(&session.join(STANDING))? {
        return Ok(rules);
    }
    // A hub can take over a running agent whose launch file still mixes rules and
    // memory. Remove the exact block saved at its start, never individual lines. If that
    // is not to be found, an old fact does less harm than an agent without its rules.
    let rules = read(&agent_launch::rules_path(session))?.unwrap_or_default();
    let known = read(&session.join("memory.md"))?.unwrap_or_default();
    if known.is_empty() {
        return Ok(rules);
    }
    let Some((before, after)) = rules.rsplit_once(&format!("\n\n{known}")) else {
        log::warn!("{} has other facts than its rules", session.display());
        return Ok(rules);
    };
    let after = after
        .strip_prefix(&format!("\n\n{CORRECT_IT}"))
        .unwrap_or(after);
    Ok(format!("{before}{after}"))
}

fn read(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}

/// Reads and writes files, so it blocks.
/// `recent` is what goes on in the project, for whoever plans in it.
pub fn prepare(
    location: &HubLocation,
    ticket: Ticket,
    launch: &Launch,
    recent: Option<String>,
    taken_out: &TakenOut,
) -> Result<Prepared> {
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
        } => {
            let mut recipe = saved_agent(
                launch,
                name,
                model.clone(),
                effort.clone(),
                *role,
                taken_out,
            )?;
            if *role == Role::ProjectManager {
                let known = [Some(recipe.facts), recent].into_iter().flatten();
                let known = known.filter(|part| !part.trim().is_empty());
                recipe.facts = known.collect::<Vec<_>>().join("\n\n");
            }
            recipe
        }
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
    let goes_on_with = launch.goes_on_with.as_ref();
    let goes_on_with =
        goes_on_with.filter(|it| agent_launch::can_go_on(cli, &it.conversation, directory));
    let message = goes_on_with.map(|it| &it.message);
    let assignment = Assignment {
        cli,
        model: model.as_deref(),
        effort: effort.as_deref(),
        role,
        hands_over: launch.hands_over(),
        instructions: &instructions,
        facts: &facts,
        message: message.or(launch.message.as_ref()).map(String::as_str),
        folder: directory,
        project: project.root(),
        session: &session,
        conversation: &uuid::Uuid::new_v4().simple().to_string(),
        goes_on_with: goes_on_with.map(|it| it.conversation.as_str()),
        home: &std::env::home_dir().context("it is not known where your home folder is")?,
        kept: &kept,
        tools: &tools,
        worktrees: worktrees.as_deref(),
    };
    let start = agent_launch::start(&assignment)?;
    for (path, contents) in &start.files {
        write(path, contents)?;
    }
    if role.is_some() {
        write(
            &session.join(STANDING),
            &agent_launch::standing(&assignment),
        )?;
    }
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
    facts: String,
}

fn saved_agent(
    launch: &Launch,
    name: &str,
    model: Option<String>,
    effort: Option<String>,
    role: Role,
    taken_out: &TakenOut,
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
    let facts = facts_of(&files, name, role, taken_out)?;
    let mut parts = vec![role.instructions().to_owned(), agent.instructions];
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
fn facts_of(files: &ProjectFiles, name: &str, role: Role, taken_out: &TakenOut) -> Result<String> {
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
            parts.push(format!("{title}\n{}", Facts::new(&facts, taken_out)));
        }
    }
    if !parts.is_empty() && Tool::Remember.is_for(Audience::Role(role)) {
        parts.push(CORRECT_IT.to_owned());
    }
    Ok(parts.join("\n\n"))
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
    use agent_files::{Fact, Home};

    use super::*;

    #[test]
    fn an_earlier_start_keeps_its_rules_but_not_its_old_facts() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("shop");
        std::fs::create_dir(&root).unwrap();
        let home = Home::at(folder.path().join("home"));
        let files = home.project(&root).unwrap();
        let session = folder.path().join("session");
        let known = "What you keep in mind in this project:\n- Old fact\n";
        write(&session.join("memory.md"), known).unwrap();
        write(
            &agent_launch::rules_path(&session),
            &format!("My rules\n\n{known}\n\n{CORRECT_IT}\n\nRead here"),
        )
        .unwrap();

        let recall = |session: Option<&Path>| {
            recalled_rules(&files, "worker", Role::Writer, session, &TakenOut::none()).unwrap()
        };
        assert_eq!(recall(Some(session.as_path())), "My rules\n\nRead here");
        for without_its_facts in ["before-facts-were-kept", "with-others"] {
            let session = folder.path().join(without_its_facts);
            write(&agent_launch::rules_path(&session), "My rules\n\n- A fact").unwrap();
            if without_its_facts == "with-others" {
                write(&session.join("memory.md"), "- Another fact").unwrap();
            }
            assert_eq!(recall(Some(session.as_path())), "My rules\n\n- A fact");
        }
        files
            .remember(Memory::Project, &Fact::found_out("Use just"))
            .unwrap();
        files
            .remember(Memory::Agent("somebody-else"), &Fact::found_out("Private"))
            .unwrap();
        let facts = recall(None);
        assert!(facts.contains("Use just"));
        assert!(!facts.contains("Private"));
        assert_eq!(facts.matches(CORRECT_IT).count(), 1);
        assert_eq!(
            recall(Some(session.as_path())),
            format!("My rules\n\nRead here\n\n{facts}")
        );
    }
}
