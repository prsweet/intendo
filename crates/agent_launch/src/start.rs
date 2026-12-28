//! How a command line agent is started in Intendo: with our tools, its standing
//! instructions, and only what its role may do. One recipe for each CLI.
//! Everything is for this one session, so none of the user's settings change.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use agent_hub_client::{
    Audience, FOLDER_VARIABLE, LOCK_VARIABLE, OWN_TOOLS_VARIABLE, ROLE_VARIABLE, Role, Tool,
};
use anyhow::{Context as _, Result, bail};

use crate::cli::Guard;
use crate::shell::command_line;
use crate::{AgentCli, lock};

#[derive(Clone, Debug)]
pub struct Assignment<'a> {
    pub cli: &'static AgentCli,
    /// The CLI's own choice if unset.
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    /// `None` for an agent of the user's own that is not a saved one. It gets
    /// our tools and is otherwise as the user has set it up.
    pub role: Option<Role>,
    /// Whether what it answers comes to Intendo from the CLI.
    pub hands_over: bool,
    /// Its standing instructions, without facts that can change.
    pub instructions: &'a str,
    pub facts: &'a str,
    /// What it begins with.
    pub message: Option<&'a str>,
    /// Where it works.
    pub folder: &'a Path,
    /// The project that `folder` belongs to, as the user opened it.
    pub project: &'a Path,
    /// Where the folders of the project's branches are.
    pub worktrees: Option<&'a Path>,
    /// A folder of its own for the files that the CLI is pointed to. It exists
    /// for as long as the agent runs.
    pub session: &'a Path,
    /// 32 letters and digits that no other start has, for a CLI that lets others name its
    /// conversation.
    pub conversation: &'a str,
    /// One that the same CLI had before, to go on with.
    pub goes_on_with: Option<&'a str>,
    /// The home folder of the user.
    pub home: &'a Path,
    /// The folders that belong to Intendo. Agents change nothing there but what is in
    /// their own folder.
    pub kept: &'a [PathBuf],
    pub tools: &'a ToolServer,
}

/// How our tools are started. The same program answers the CLI's hooks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolServer {
    pub program: PathBuf,
    pub environment: BTreeMap<String, String>,
}

/// A command line, and the files it needs before it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    /// For the user's shell.
    pub line: String,
    pub files: Vec<(PathBuf, String)>,
    /// Whether the line already says what it begins with. If not, it has to be
    /// typed once the agent is ready.
    pub has_message: bool,
}

/// Whether this CLI can be kept from doing more than `role` allows. One that can't
/// is not offered for it.
pub fn is_suited(cli: &AgentCli, role: Role) -> bool {
    match cli.recipe.guard() {
        Guard::ItsCli => true,
        Guard::Lock => lock::is_available() || !role.is_in_a_plan(),
        Guard::Nothing => false,
    }
}

/// Whoever is in no plan works for the user directly, and wherever they are asked to.
fn is_locked(assignment: &Assignment) -> bool {
    assignment.cli.recipe.guard() == Guard::Lock && assignment.role.is_some_and(Role::is_in_a_plan)
}

/// Whether an agent that is started in `folder` can go on with a conversation that this CLI
/// had before.
pub fn can_go_on(cli: &AgentCli, conversation: &str, folder: &Path) -> bool {
    cli.recipe.has_kept(conversation, folder)
}

pub fn start(assignment: &Assignment) -> Result<Start> {
    let cli = assignment.cli;
    if let Some(role) = assignment.role
        && !is_suited(cli, role)
    {
        bail!(
            "{} can't be held to what a {} may do",
            cli.name,
            role.id().replace('-', " ")
        );
    }
    let mut start = cli
        .recipe
        .start(assignment)
        .with_context(|| format!("setting up {}", cli.name))?;
    let rules = instructions(assignment);
    if !rules.is_empty() {
        start.files.push((rules_path(assignment.session), rules));
    }
    if is_locked(assignment) {
        lock::put_on(&mut start, assignment)?;
    }
    Ok(start)
}

/// The instructions at launch. Some CLIs read the file itself.
pub fn rules_path(session: &Path) -> PathBuf {
    session.join("instructions.md")
}

/// The folders outside its own that a manager reads and never changes: a
/// project manager those of all branches, a branch manager that of its branch
/// and the branch's steps.
pub(crate) fn branch_folders(assignment: &Assignment) -> Option<PathBuf> {
    let folders = match assignment.role? {
        Role::ProjectManager => assignment.worktrees?,
        // Its own folder is the branch's, and those of the steps are beside it.
        Role::BranchManager => assignment.folder.parent()?,
        _ => return None,
    };
    Some(real(folders))
}

/// The path without links, which is what CLIs and the system compare. The last parts of
/// it may not exist yet.
pub(crate) fn real(path: &Path) -> PathBuf {
    let real = path.ancestors().find_map(|ancestor| {
        let rest = path.strip_prefix(ancestor).ok()?;
        // Not `join`, which ends in a slash if there is no rest.
        Some(
            ancestor
                .canonicalize()
                .ok()?
                .components()
                .chain(rest.components())
                .collect(),
        )
    });
    real.unwrap_or_else(|| path.to_owned())
}

/// The instructions of the role, and where the folders are that it may read. They are
/// the same in every branch, because CLIs pay less for what another agent began with too.
pub fn standing(assignment: &Assignment) -> String {
    let mut instructions = assignment.instructions.to_owned();
    let place = branch_folders(assignment).map(|folders| match assignment.role {
        Some(Role::BranchManager) => {
            "The folder of a step is beside yours, so that of `api` is `../api`".to_owned()
        }
        _ => format!(
            "The folders of the branches and their steps are in `{}`",
            folders.display()
        ),
    });
    if let Some(place) = place {
        instructions.push_str(&format!(
            "\n\n{place}. You may read the files there, and never change them.\n"
        ));
    }
    instructions
}

pub fn with_facts(mut rules: String, facts: &str) -> String {
    if !facts.is_empty() {
        if !rules.is_empty() {
            rules.push_str("\n\n");
        }
        rules.push_str(facts);
    }
    rules
}

pub(crate) fn instructions(assignment: &Assignment) -> String {
    with_facts(standing(assignment), assignment.facts)
}

/// What our tools and the hook are started with.
pub(crate) fn environment(assignment: &Assignment) -> BTreeMap<String, String> {
    let mut environment = assignment.tools.environment.clone();
    if let Some(role) = assignment.role {
        environment.insert(ROLE_VARIABLE.to_owned(), role.id().to_owned());
        if lock::has_tool(Audience::Role(role), Tool::Look)
            && let Some(folder) = assignment.folder.to_str()
        {
            environment.insert(FOLDER_VARIABLE.to_owned(), folder.to_owned());
        }
    } else {
        environment.insert(OWN_TOOLS_VARIABLE.to_owned(), "1".to_owned());
    }
    if is_locked(assignment) {
        environment.insert(LOCK_VARIABLE.to_owned(), "1".to_owned());
    }
    environment
}

pub(crate) fn tool_names(role: Option<Role>) -> impl Iterator<Item = &'static str> {
    // A chat of the user's own can lead the project later. Codex and the permissions of the
    // others are told only once, at the start.
    let later = role.is_none().then_some(Audience::Leading);
    let audiences = [Some(role.into()), later].into_iter().flatten();
    let tools = Tool::ALL.iter().copied();
    let tools = tools.filter(move |tool| audiences.clone().any(|it| lock::has_tool(it, *tool)));
    tools.map(Tool::name)
}

/// The line that runs our program as the hook of `cli`, in words for a shell.
pub(crate) fn hook_command(assignment: &Assignment) -> Result<String> {
    let words = hook_words(assignment)?;
    Ok(command_line(words.iter().map(String::as_str)))
}

pub(crate) fn hook_words(assignment: &Assignment) -> Result<Vec<String>> {
    let program = path_text(&assignment.tools.program)?;
    let mut words = vec!["env".to_owned()];
    words.extend(
        environment(assignment)
            .iter()
            .map(|(name, value)| format!("{name}={value}")),
    );
    words.extend([program, "hook".to_owned(), assignment.cli.id.to_owned()]);
    Ok(words)
}

pub(crate) fn path_text(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .with_context(|| format!("the path {} is not text", path.display()))
}

/// Where git keeps what belongs to `folder`: for a worktree its own directory
/// and the one it shares with the project. Empty outside git.
pub(crate) fn git_directories(folder: &Path) -> Vec<PathBuf> {
    let Some(entry) = folder
        .ancestors()
        .map(|ancestor| ancestor.join(".git"))
        .find(|entry| entry.exists())
    else {
        return Vec::new();
    };
    if entry.is_dir() {
        return vec![entry];
    }
    let resolve = |base: &Path, file: &Path, prefix: &str| {
        let text = std::fs::read_to_string(file).ok()?;
        let path = base.join(text.trim().strip_prefix(prefix)?);
        Some(path.canonicalize().unwrap_or(path))
    };
    let Some(own) = entry
        .parent()
        .and_then(|parent| resolve(parent, &entry, "gitdir: "))
    else {
        return vec![entry];
    };
    let shared = resolve(&own, &own.join("commondir"), "");
    std::iter::once(own).chain(shared).collect()
}

/// For a CLI that can only be told a model and what it begins with.
pub(crate) fn plain_start(
    assignment: &Assignment,
    model_flag: Option<&str>,
    effort_flag: Option<&str>,
    message: PlainMessage,
) -> Start {
    let mut words = vec![assignment.cli.program];
    if let (Some(flag), Some(model)) = (model_flag, assignment.model) {
        words.extend([flag, model]);
    }
    if let (Some(flag), Some(effort)) = (effort_flag, assignment.effort) {
        words.extend([flag, effort]);
    }
    let has_message = match (message, assignment.message) {
        (PlainMessage::Last, Some(text)) => {
            words.extend(["--", text]);
            true
        }
        // Without a way to end its flags, these would be read as something else.
        (PlainMessage::Bare, Some(text)) if !text.starts_with(['-', '@']) => {
            words.push(text);
            true
        }
        _ => false,
    };
    Start {
        line: command_line(words),
        files: Vec::new(),
        has_message,
    }
}

/// Where a plain CLI takes its first message.
pub(crate) enum PlainMessage {
    Last,
    /// Last, by a CLI that knows no `--`.
    Bare,
    Nowhere,
}
