//! The command line agents that Intendo knows. What is special about one of
//! them is in its own file, and nowhere else.

mod amp;
pub(crate) mod antigravity;
mod claude;
pub(crate) mod codex;
mod cursor;
mod gemini;
pub(crate) mod grok;
pub(crate) mod opencode;
pub(crate) mod pi;

use std::ffi::OsStr;
use std::fmt::Debug;
use std::path::{Path, PathBuf};

use agent_hub_client::{Role, Spent};
use anyhow::{Result, bail};

use crate::models::Question;
use crate::spent::{Conversation, Size};
use crate::{Assignment, Hook, Start};

#[derive(Clone, Copy, Debug)]
pub struct AgentCli {
    pub id: &'static str,
    pub name: &'static str,
    pub program: &'static str,
    /// Whether it says what it is doing through OSC 7501, so it is known when it
    /// is ready for a message and when it is done.
    pub reports_status: bool,
    /// What the editor chats with it through, by its name in the public list of
    /// agents.
    pub chat_id: &'static str,
    pub(crate) recipe: &'static dyn Recipe,
}

impl AgentCli {
    /// Whether what a manager says to the user comes from the CLI itself, so that the manager
    /// needs no tool for it.
    pub fn reports_turns(&self) -> bool {
        self.recipe.reports_turns()
    }

    pub fn reports_limits_on_screen(&self) -> bool {
        self.recipe.limit_notice().is_some()
    }

    pub fn shows_limit(&self, screen: &str) -> bool {
        self.recipe
            .limit_notice()
            .is_some_and(|notice| notice(screen))
    }

    /// Whether the end of the screen is a question of the CLI, which whatever is
    /// typed next would answer.
    pub fn shows_question(&self, screen: &str) -> bool {
        self.recipe.shows_question(screen)
    }
}

/// Whether one of `hints` stands in the last lines of the screen, where a CLI
/// says which keys answer its question. The same words further up are only words.
pub(crate) fn ends_with_hint(screen: &str, hints: &[&str]) -> bool {
    screen
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(HINT_LINES)
        .any(|line| {
            let line = line.to_ascii_lowercase();
            hints.iter().any(|hint| line.contains(hint))
        })
}

/// A composer's footer or a status line may stand below the hint.
const HINT_LINES: usize = 4;

impl PartialEq for AgentCli {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for AgentCli {}

/// What keeps an agent from doing more than its role allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Guard {
    /// Its CLI, with permissions and a sandbox of its own.
    ItsCli,
    /// Intendo, with a [`crate::lock`] around whatever CLI it is.
    Lock,
    /// Nothing yet, as its CLI can't be given our tools for one start.
    Nothing,
}

/// How one CLI is started and spoken with. What it does not say, it can't do.
pub(crate) trait Recipe: Debug + Sync {
    fn guard(&self) -> Guard {
        Guard::Nothing
    }

    fn start(&self, assignment: &Assignment) -> Result<Start>;

    fn shows_question(&self, _screen: &str) -> bool {
        false
    }

    fn limit_notice(&self) -> Option<fn(&str) -> bool> {
        None
    }

    /// How to find out what it offers.
    fn questions(&self) -> &'static [Question] {
        &[]
    }

    /// What was used in these conversations since then. `None` if it keeps no record
    /// that can be read.
    fn spent(&self, _conversations: &[Conversation], _since_ms: u64) -> Result<Option<Spent>> {
        Ok(None)
    }

    /// How large a conversation was at its end. Whoever goes on with it reads all of it
    /// again. `None` if [`Recipe::start`] can't go on with one.
    fn size(&self, _conversation: &Conversation) -> Result<Option<Size>> {
        Ok(None)
    }

    /// Whether a conversation is still there to go on with in this folder.
    fn has_kept(&self, _conversation: &str, _folder: &Path) -> bool {
        false
    }

    fn read_hook(&self, _role: Option<Role>, _question: &str) -> Result<Hook> {
        bail!("it asks nothing this way")
    }

    fn answer_hook(&self, allowed: Option<bool>) -> Result<String> {
        match allowed {
            Some(_) => bail!("it asks nothing this way"),
            None => Ok(String::new()),
        }
    }

    /// Whether [`Recipe::start`] has a manager's answers come as [`Hook::Turn`].
    fn reports_turns(&self) -> bool {
        false
    }
}

const KNOWN_AGENTS: &[AgentCli] = &[
    claude::CLI,
    codex::CLI,
    gemini::CLI,
    antigravity::CLI,
    opencode::CLI,
    grok::CLI,
    cursor::CLI,
    amp::CLI,
    pi::CLI,
];

pub fn known_agents() -> &'static [AgentCli] {
    KNOWN_AGENTS
}

pub fn installed(search_path: &OsStr) -> Vec<AgentCli> {
    installed_programs(search_path)
        .into_iter()
        .map(|(agent, _)| agent)
        .collect()
}

/// The resolved program distinguishes an upgrade from another look at the same CLI.
pub fn installed_programs(search_path: &OsStr) -> Vec<(AgentCli, PathBuf)> {
    let dirs: Vec<PathBuf> = std::env::split_paths(search_path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .collect();

    // One program can be installed under two names: Grok also links itself as
    // `cursor-agent`, which would then be offered as Cursor.
    let mut seen = Vec::new();
    KNOWN_AGENTS
        .iter()
        .copied()
        .filter_map(|agent| {
            let dir = dirs
                .iter()
                .find(|dir| is_program_in_dir(dir, agent.program))?;
            let program = dir.join(agent.program);
            let program = program.canonicalize().unwrap_or(program);
            if seen.contains(&program) {
                return None;
            }
            seen.push(program.clone());
            Some((agent, program))
        })
        .collect()
}

#[cfg(unix)]
fn is_program_in_dir(dir: &Path, program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt as _;

    let candidate = dir.join(program);
    std::fs::metadata(candidate)
        .is_ok_and(|metadata| metadata.is_file() && (metadata.permissions().mode() & 0o111 != 0))
}

#[cfg(windows)]
fn is_program_in_dir(dir: &Path, program: &str) -> bool {
    let candidate = dir.join(program);
    if candidate.is_file() {
        return true;
    }
    if candidate.extension().is_none() {
        for ext in [".exe", ".cmd", ".bat", ".com"] {
            if dir.join(format!("{program}{ext}")).is_file() {
                return true;
            }
        }
    }
    false
}

#[cfg(not(any(unix, windows)))]
fn is_program_in_dir(dir: &Path, program: &str) -> bool {
    dir.join(program).is_file()
}
