//! What Intendo keeps for the user as plain files, in `~/.intendo`: agents,
//! what they remember, teams, and the folders that branches are worked on in.
//!
//! ```text
//! ~/.intendo/
//!   config.toml                     worktrees = "/another/place", if wanted
//!   agents/reviewer/agent.md        for all projects
//!   teams/pull-request.md
//!   projects/shop/
//!     project.toml                  which folder it is, `setup` and `run`
//!     manager.md                    how to plan in this project, by the user
//!     memory.md                     what agents learned about the project
//!     agents/reviewer/agent.md      only for this project
//!     agents/reviewer/memory.md     how it works here, wherever its agent.md is
//!     teams/pull-request.md
//!     worktrees/pr-1/branch
//! ```
//!
//! Nothing of it is in the project itself: every worktree would have its own copy
//! of it, and the copies would drift apart.

mod agent;
mod disk;
mod document;
mod herdr_templates;
mod history;
mod notes;
mod project;
mod rules;
mod run;
mod team;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use agent_hub_client::{AgentChoice, FileProblem, Project, Rules, RunCommand, SavedTeam};
use anyhow::{Context as _, Result, bail};
use serde::Deserialize;

use crate::disk::file_name;

pub use crate::herdr_templates::herdr_templates;
pub use crate::notes::{Fact, Origin, meant_by};

/// Moves the whole folder, for tests and for running a second set of agents.
pub const HOME_VARIABLE: &str = "INTENDO_HOME";
/// The agent that plans a project. Its name is the same everywhere.
pub const PROJECT_MANAGER: &str = "manager";
/// An agent reads this much of a memory. It pays for that at every start, and more would
/// crowd out its work.
pub const MEMORY_LINES: usize = 100;
const MANAGER_NOTES: &str = "manager.md";
const MEMORY: &str = "memory.md";

/// Whose memory it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Memory<'a> {
    /// What everybody who works in the project is told.
    Project,
    /// What only the agent of this name is told in this project.
    Agent(&'a str),
}

/// An agent as its `agent.md` describes it: fixed fields at the top, and below
/// them its instructions in the user's own words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentFile {
    pub name: String,
    /// What it is for, so that the user and a manager can pick the right one.
    pub description: String,
    pub program: Program,
    /// Who it is and how it works, for everything it is ever asked.
    pub instructions: String,
    pub for_all_projects: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Program {
    /// A known command line agent. Intendo sets it up for whatever it is to do.
    Cli {
        /// Such as `claude`.
        id: String,
        model: Option<String>,
        effort: Option<String>,
    },
    /// A command of the user's own. It runs as it is, and not as part of a plan.
    Command(String),
}

/// The files that could be read, and what is wrong with the others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found<T> {
    pub items: Vec<T>,
    pub problems: Vec<FileProblem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home {
    folder: PathBuf,
}

/// What is kept for one project, together with what is for all of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFiles {
    home: Home,
    root: PathBuf,
    folder: PathBuf,
}

/// `config.toml`.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    worktrees: Option<PathBuf>,
}

impl Home {
    /// `.intendo` in the user's home folder, or where [`HOME_VARIABLE`] says.
    pub fn find() -> Result<Self> {
        Self::from(std::env::var_os(HOME_VARIABLE), std::env::home_dir())
    }

    fn from(chosen: Option<OsString>, user_home: Option<PathBuf>) -> Result<Self> {
        let folder = match chosen.filter(|folder| !folder.is_empty()) {
            Some(folder) => std::path::absolute(folder)?,
            None => user_home
                .context("it is not known where your home folder is")?
                .join(".intendo"),
        };
        Ok(Self { folder })
    }

    pub fn at(folder: PathBuf) -> Self {
        Self { folder }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The files of the project with its top folder at `root`. A project keeps
    /// them when it is moved or renamed. Nothing is written until there is
    /// something to keep, so ask again each time: until then, another project of
    /// the same name may get the folder.
    pub fn project(&self, root: &Path) -> Result<ProjectFiles> {
        let root = Project::of(root).root().to_path_buf();
        let folder = project::find(&self.folder.join("projects"), &root)?;
        Ok(ProjectFiles {
            home: self.clone(),
            root,
            folder,
        })
    }

    /// Copies the agents that were saved in [`herdr_templates`] before there was
    /// this folder, once: only if there is no folder for agents yet. Herdr keeps
    /// its own.
    pub fn bring_over(&self, templates: &Path) -> Result<()> {
        let agents = self.folder.join("agents");
        if agents.exists() {
            return Ok(());
        }
        std::fs::create_dir_all(&self.folder)
            .with_context(|| format!("making {}", self.folder.display()))?;
        // The folder appears with everything in it, as it says that this is done.
        let prepared = tempfile::tempdir_in(&self.folder)?;
        for template in herdr_templates::read_all(templates)? {
            let agent = template.agent;
            match template.project {
                Some(root) => {
                    let files = self.project(&root)?;
                    if files.agent(&agent.name)?.is_none() {
                        files.save_agent(&agent, false)?;
                    }
                }
                None => disk::write_new(
                    &agent_path(prepared.path(), &agent.name),
                    &agent::write(&agent.name, &agent, None)?,
                )?,
            }
        }
        std::fs::rename(prepared.path(), &agents)
            .with_context(|| format!("making {}", agents.display()))
    }

    fn worktrees(&self) -> Result<Option<PathBuf>> {
        let path = self.folder.join("config.toml");
        let Some(contents) = disk::read_if_there(&path)? else {
            return Ok(None);
        };
        let config = toml::from_str::<Config>(&contents)
            .with_context(|| format!("{} can't be read as it is", path.display()))?;
        let Some(folder) = config.worktrees else {
            return Ok(None);
        };
        let folder = match (folder.strip_prefix("~"), std::env::home_dir()) {
            (Ok(inside), Some(user_home)) => user_home.join(inside),
            _ => folder,
        };
        if !folder.is_absolute() {
            bail!(
                "`worktrees` in {} has to be a complete path, such as `/Volumes/Work` or `~/work`",
                path.display()
            );
        }
        Ok(Some(folder))
    }
}

impl ProjectFiles {
    pub fn home(&self) -> &Home {
        &self.home
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The agents for this project and for all. Of two with the same name, the
    /// project's own, also if that one can't be read.
    pub fn agents(&self) -> Result<Found<AgentFile>> {
        self.all(
            "agents",
            |folder, name| Some((name.to_owned(), agent_path(folder, name))),
            agent::read,
        )
    }

    pub fn agent(&self, name: &str) -> Result<Option<AgentFile>> {
        let Some(name) = file_name(name) else {
            return Ok(None);
        };
        for (folder, for_all_projects) in self.both("agents") {
            let path = agent_path(&folder, &name);
            if let Some(contents) = disk::read_if_there(&path)? {
                return agent::read(&name, for_all_projects, &contents)
                    .with_context(|| format!("{} can't be read as it is", path.display()))
                    .map(Some);
            }
        }
        Ok(None)
    }

    /// The `agent.md` that is in use: the project's own before the one for all.
    /// `None` if there is none.
    pub fn agent_path(&self, name: &str) -> Result<Option<PathBuf>> {
        self.path_in_use("agents", name, agent_path)
    }

    /// Where it is now, under its name in small letters, digits and dashes.
    /// Refuses to write over another one unless `replace`. One of the project
    /// that is now for all projects is moved.
    pub fn save_agent(&self, agent: &AgentFile, replace: bool) -> Result<PathBuf> {
        self.save(
            &agent.name,
            agent.for_all_projects,
            replace,
            |folder, name| agent_path(&folder.join("agents"), name),
            |name, before| agent::write(name, agent, before),
        )
    }

    /// With what it remembers here. Of two with the same name, the project's own.
    pub fn remove_agent(&self, name: &str) -> Result<()> {
        let name = known_name(name)?;
        let mut is_removed = false;
        for (folder, _) in self.both("agents") {
            if disk::remove(&agent_path(&folder, &name))? {
                remove_if_empty(&folder.join(&name))?;
                is_removed = true;
                break;
            }
        }
        if !is_removed {
            bail!("there is no agent called `{name}`");
        }
        disk::remove(&self.memory_path(Memory::Agent(&name))?)?;
        remove_if_empty(&self.folder.join("agents").join(&name))
    }

    /// The end of it, [`MEMORY_LINES`] at most.
    pub fn memory(&self, of: Memory) -> Result<String> {
        let memory = notes::read(&self.memory_path(of)?)?;
        let lines = memory.lines().collect::<Vec<_>>();
        Ok(lines[lines.len().saturating_sub(MEMORY_LINES)..].join("\n"))
    }

    // Replacing memory.md changes its inode, so a lock on the file itself would be lost.
    fn lock_memory(&self) -> Result<File> {
        std::fs::create_dir_all(&self.folder)?;
        let path = self.folder.join(".memory.lock");
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        lock.lock()
            .with_context(|| format!("locking {}", path.display()))?;
        project::claim(&self.folder, &self.root)?;
        Ok(lock)
    }

    pub fn remember(&self, of: Memory, fact: &Fact) -> Result<()> {
        self.change_memory(of, None, Some(fact))
    }

    pub fn change_memory(
        &self,
        of: Memory,
        instead_of: Option<&str>,
        fact: Option<&Fact>,
    ) -> Result<()> {
        if fact.is_some_and(|fact| fact.text.is_empty()) || (instead_of.is_none() && fact.is_none())
        {
            bail!("there is nothing to remember in it");
        }
        let path = self.memory_path(of)?;
        let _lock = self.lock_memory()?;
        let memory = disk::read_if_there(&path)?.unwrap_or_default();
        let mut lines = notes::lines(&memory);
        if let Some(quoted) = instead_of {
            let former = notes::meant_by(quoted, notes::told(&lines))?.trim_end();
            lines.retain(|(line, visible)| !visible || line.trim_end() != former);
        }
        let new = fact.filter(|fact| fact.is_new_to(notes::told(&lines)));
        if let Some(fact) = new {
            lines.retain(|(line, visible)| !visible || Fact::on(line).text != fact.text);
        }
        let mut updated = lines.into_iter().map(|(line, _)| line).collect::<String>();
        if let Some(fact) = new {
            if !updated.is_empty() && !updated.ends_with('\n') {
                updated.push('\n');
            }
            updated.push_str(&format!("- {fact}\n"));
        }
        if updated != memory {
            disk::write(&path, &updated)?;
        }
        Ok(())
    }

    pub fn memory_path(&self, of: Memory) -> Result<PathBuf> {
        Ok(match of {
            Memory::Project => self.folder.join(MEMORY),
            Memory::Agent(name) => {
                let name = known_name(name)?;
                self.folder.join("agents").join(name).join(MEMORY)
            }
        })
    }

    /// Where the user reads and changes what agents learned about the project. From now
    /// on the project keeps this place.
    pub fn project_memory_to_edit(&self) -> Result<PathBuf> {
        let _lock = self.lock_memory()?;
        notes::to_edit(self.memory_path(Memory::Project)?, notes::ABOUT_MEMORY)
    }

    /// The teams for this project and for all, as with [`ProjectFiles::agents`].
    pub fn teams(&self) -> Result<Found<SavedTeam>> {
        self.all(
            "teams",
            |folder, file| Some((file.strip_suffix(".md")?.to_owned(), folder.join(file))),
            team::read,
        )
    }

    /// The file that is in use, as with [`ProjectFiles::agent_path`].
    pub fn team_path(&self, name: &str) -> Result<Option<PathBuf>> {
        self.path_in_use("teams", name, team_path)
    }

    /// As with [`ProjectFiles::save_agent`]. Everybody in it has to be saved.
    pub fn save_team(&self, team: &SavedTeam, replace: bool) -> Result<PathBuf> {
        let everybody = team
            .manager
            .iter()
            .chain(team.steps.iter().map(|step| &step.who));
        for choice in everybody {
            if let AgentChoice::New(new) = choice
                && self.agent(&new.name)?.is_none()
            {
                bail!("the agent `{}` of this team is not saved yet", new.name);
            }
        }
        self.save(
            &team.name,
            team.for_all_projects,
            replace,
            |folder, name| team_path(&folder.join("teams"), name),
            |name, before| team::write(name, team, before),
        )
    }

    pub fn remove_team(&self, name: &str) -> Result<()> {
        let name = known_name(name)?;
        for (folder, _) in self.both("teams") {
            if disk::remove(&team_path(&folder, &name))? {
                return Ok(());
            }
        }
        bail!("there is no team called `{name}`")
    }

    /// What the user wrote in `manager.md`. Empty if nothing.
    pub fn manager_notes(&self) -> Result<String> {
        notes::read(&self.folder.join(MANAGER_NOTES))
    }

    /// Where the user writes them. From now on the project keeps this place.
    pub fn manager_notes_to_edit(&self) -> Result<PathBuf> {
        project::claim(&self.folder, &self.root)?;
        notes::to_edit(self.folder.join(MANAGER_NOTES), notes::ABOUT_PLANNING)
    }

    /// A command that every new folder of the project needs, such as `npm ci`: the
    /// `setup` in `project.toml`.
    pub fn setup(&self) -> Result<Option<String>> {
        let setup = project::read_settings(&self.folder)?.and_then(|settings| settings.setup);
        Ok(setup.filter(|command| !command.trim().is_empty()))
    }

    /// What the project is started with: the `run` in `project.toml`, and what its
    /// files suggest.
    pub fn run(&self) -> Result<RunCommand> {
        let saved = project::read_settings(&self.folder)?.and_then(|settings| settings.run);
        Ok(RunCommand {
            saved: saved.filter(|command| !command.trim().is_empty()),
            guess: run::guess(&self.root),
        })
    }

    pub fn rules(&self) -> Option<Rules> {
        rules::heaviest(&self.root)
    }

    /// The files in the project that [`Self::rules`] looks at.
    pub fn rule_files(&self) -> Vec<PathBuf> {
        rules::files(&self.root)
    }

    pub fn save_run(&self, command: &str) -> Result<()> {
        let command = command.trim();
        if command.is_empty() {
            bail!("there is no command to save");
        }
        project::claim(&self.folder, &self.root)?;
        project::set(&self.folder, "run", command)
    }

    /// Where the folders of its branches go. From now on the project keeps this
    /// place.
    pub fn worktrees(&self) -> Result<PathBuf> {
        project::claim(&self.folder, &self.root)?;
        match self.home.worktrees()? {
            Some(elsewhere) => Ok(elsewhere.join(self.folder.file_name().unwrap_or_default())),
            None => Ok(self.folder.join("worktrees")),
        }
    }

    /// Where files of this kind are, the project's own first, each with whether
    /// they are for all projects.
    fn both(&self, kind: &str) -> [(PathBuf, bool); 2] {
        [
            (self.folder.join(kind), false),
            (self.home.folder.join(kind), true),
        ]
    }

    fn path_in_use(
        &self,
        kind: &str,
        name: &str,
        path_in: fn(&Path, &str) -> PathBuf,
    ) -> Result<Option<PathBuf>> {
        let Some(name) = file_name(name) else {
            return Ok(None);
        };
        for (folder, _) in self.both(kind) {
            let path = path_in(&folder, &name);
            let is_there = path
                .try_exists()
                .with_context(|| format!("looking for {}", path.display()))?;
            if is_there {
                return Ok(Some(path));
            }
        }
        Ok(None)
    }

    /// `named` turns what is in the folder into the name and the file of one.
    fn all<T>(
        &self,
        kind: &str,
        named: impl Fn(&Path, &str) -> Option<(String, PathBuf)>,
        read: impl Fn(&str, bool, &str) -> Result<T>,
    ) -> Result<Found<T>> {
        let mut found = BTreeMap::new();
        for (folder, for_all_projects) in self.both(kind) {
            for entry in disk::names_in(&folder)? {
                let Some((name, path)) = named(&folder, &entry) else {
                    continue;
                };
                if found.contains_key(&name) {
                    continue;
                }
                let item = match disk::read_if_there(&path) {
                    Ok(None) => continue,
                    Ok(Some(contents)) => {
                        check_name(&name).and_then(|()| read(&name, for_all_projects, &contents))
                    }
                    Err(error) => Err(error),
                };
                let item = item.map_err(|error| FileProblem {
                    path,
                    problem: format!("{error:#}"),
                });
                found.insert(name, item);
            }
        }
        let mut items = Vec::new();
        let mut problems = Vec::new();
        for item in found.into_values() {
            match item {
                Ok(item) => items.push(item),
                Err(problem) => problems.push(problem),
            }
        }
        Ok(Found { items, problems })
    }

    fn save(
        &self,
        name: &str,
        for_all_projects: bool,
        replace: bool,
        path_in: impl Fn(&Path, &str) -> PathBuf,
        write: impl Fn(&str, Option<&str>) -> Result<String>,
    ) -> Result<PathBuf> {
        let name = known_name(name)?;
        let own = path_in(&self.folder, &name);
        let path = if for_all_projects {
            path_in(&self.home.folder, &name)
        } else {
            own.clone()
        };
        let old_own = disk::read_if_there(&own)?;
        let old = disk::read_if_there(&path)?;
        // One of the project would hide one for all projects.
        if !replace && (old_own.is_some() || old.is_some()) {
            bail!("there is one called `{name}` already");
        }
        let new = write(&name, old_own.as_deref().or(old.as_deref()))
            .with_context(|| format!("`{name}` can't be saved"))?;
        if !for_all_projects {
            project::claim(&self.folder, &self.root)?;
        }
        if !replace {
            disk::write_new(&path, &new)?;
        } else if old.as_ref() != Some(&new) {
            disk::write(&path, &new)?;
        }
        if for_all_projects {
            disk::remove(&own)?;
        }
        Ok(path)
    }
}

fn agent_path(agents: &Path, name: &str) -> PathBuf {
    agents.join(name).join("agent.md")
}

fn team_path(teams: &Path, name: &str) -> PathBuf {
    teams.join(format!("{name}.md"))
}

fn known_name(name: &str) -> Result<String> {
    file_name(name)
        .with_context(|| format!("`{name}` can't be a name: it needs letters or digits, a to z"))
}

/// Two names that only differ in capital letters are one file on some disks.
fn check_name(name: &str) -> Result<()> {
    match file_name(name) {
        Some(right) if right == name => Ok(()),
        Some(right) => bail!(
            "a name has only small letters, digits and dashes: call it `{right}` instead of `{name}`"
        ),
        None => bail!("a name has only small letters, digits and dashes, which `{name}` has not"),
    }
}

fn remove_if_empty(folder: &Path) -> Result<()> {
    match std::fs::remove_dir(folder) {
        Err(error)
            if !matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::DirectoryNotEmpty
            ) =>
        {
            Err(error).with_context(|| format!("removing {}", folder.display()))
        }
        _ => Ok(()),
    }
}
