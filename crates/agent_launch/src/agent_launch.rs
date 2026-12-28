//! How a command line agent is started in Intendo, which ones are installed, and
//! what they are called.

mod cli;
mod connection;
mod hook;
mod lock;
mod models;
mod output;
#[cfg(test)]
mod recipe_tests;
mod shell;
mod spent;
mod start;

use util::shell::ShellKind;

pub use cli::{AgentCli, installed, installed_programs, known_agents};
pub use connection::{Connection, ConnectionState};
pub use hook::{Hook, answer_hook, read_hook};
pub use lock::{has_tool, is_usable, program_arguments, program_uses_own_lock};
pub use models::{Offer, offer};
pub use output::{CLI_TIMEOUT, cli_output};
pub use spent::{Conversation, Usage, conversations, note_conversation, usage};
pub use start::{
    Assignment, Start, ToolServer, can_go_on, is_suited, rules_path, standing, start, with_facts,
};

const MAX_AGENT_NAME_LEN: usize = 32;
// After `t` and a first digit 1-9, herdr-core ids use these 30 characters.
const HC_ID_SYMBOLS: &[u8; 30] = b"0123456789bcdfghjkmnpqrstvwxyz";

/// Which known CLI a running process is, if any.
pub fn agent_for_process(name: &str, argv: &[String]) -> Option<&'static AgentCli> {
    // A CLI written in a script language runs as `node /path/to/codex`.
    [Some(name), argv.get(1).map(String::as_str)]
        .into_iter()
        .flatten()
        .find_map(agent_for_command)
}

pub fn agent_for_command(command: &str) -> Option<&'static AgentCli> {
    let words = ShellKind::Posix.split(command)?;
    let program = words.iter().find(|word| !is_env_assignment(word))?;
    let basename = program.rsplit(['/', '\\']).next()?;
    known_agents()
        .iter()
        .find(|agent| agent.program == basename)
}

fn is_env_assignment(word: &str) -> bool {
    let Some((name, _value)) = word.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// Whether two names mean the same agent, however they are written.
pub fn is_same_name(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
        || agent_name(left).is_some_and(|left| agent_name(right) == Some(left))
}

pub fn agent_name(input: &str) -> Option<String> {
    let mut slug = String::with_capacity(input.len().min(MAX_AGENT_NAME_LEN));
    let mut pending_dash = false;
    let mut has_alnum = false;

    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_dash && !slug.is_empty() {
                if slug.len() >= MAX_AGENT_NAME_LEN {
                    break;
                }
                slug.push('-');
            }
            if slug.len() >= MAX_AGENT_NAME_LEN {
                break;
            }
            slug.push(ch.to_ascii_lowercase());
            pending_dash = false;
            has_alnum = true;
        } else if ch == '_' {
            if slug.is_empty() {
                continue;
            }
            if slug.len() >= MAX_AGENT_NAME_LEN {
                break;
            }
            slug.push('_');
            pending_dash = false;
        } else if !slug.is_empty() {
            pending_dash = true;
        }
    }

    while slug.ends_with('-') {
        slug.pop();
    }

    if !has_alnum || !is_valid_hc_name(&slug) {
        None
    } else {
        Some(slug)
    }
}

fn is_id_shaped(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('t') else {
        return false;
    };
    rest.starts_with(|character: char| matches!(character, '1'..='9'))
        && rest.bytes().all(|byte| HC_ID_SYMBOLS.contains(&byte))
}

fn is_valid_hc_name(name: &str) -> bool {
    name.bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && is_valid_agent_name(name)
        && !is_id_shaped(name)
}

fn is_valid_agent_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_AGENT_NAME_LEN
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    fn agent_by_id(id: &str) -> AgentCli {
        *known_agents()
            .iter()
            .find(|agent| agent.id == id)
            .expect("a known agent")
    }

    #[test]
    fn known_agents_contains_all_expected_entries() {
        let ids: Vec<(&str, &str, &str)> = known_agents()
            .iter()
            .map(|agent| (agent.id, agent.name, agent.program))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("claude", "Claude Code", "claude"),
                ("codex", "Codex", "codex"),
                ("gemini", "Gemini", "gemini"),
                ("agy", "Antigravity", "agy"),
                ("opencode", "OpenCode", "opencode"),
                ("grok", "Grok", "grok"),
                ("cursor-agent", "Cursor", "cursor-agent"),
                ("amp", "Amp", "amp"),
                ("pi", "pi", "pi"),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn installed_finds_only_executable_files_on_given_path() {
        use std::os::unix::fs::PermissionsExt as _;

        let first = tempfile::tempdir().expect("tempdir 1");
        let second = tempfile::tempdir().expect("tempdir 2");

        let claude = first.path().join("claude");
        std::fs::write(&claude, "#!/bin/sh\n").expect("write claude");
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755))
            .expect("chmod claude");

        let non_exec = first.path().join("codex");
        std::fs::write(&non_exec, "#!/bin/sh\n").expect("write codex");
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644))
            .expect("chmod codex");

        // Directory with the same name as an agent must not count as installed.
        std::fs::create_dir(first.path().join("gemini")).expect("mkdir gemini");

        let pi = second.path().join("pi");
        std::fs::write(&pi, "#!/bin/sh\n").expect("write pi");
        std::fs::set_permissions(&pi, std::fs::Permissions::from_mode(0o755)).expect("chmod pi");

        // Duplicate entry in second directory must not emit claude twice.
        let claude_dup = second.path().join("claude");
        std::fs::write(&claude_dup, "#!/bin/sh\n").expect("write claude dup");
        std::fs::set_permissions(&claude_dup, std::fs::Permissions::from_mode(0o755))
            .expect("chmod claude dup");

        let search_path =
            std::env::join_paths([first.path(), second.path()]).expect("join search path");
        let found: Vec<&str> = installed(&search_path)
            .into_iter()
            .map(|agent| agent.id)
            .collect();
        assert_eq!(found, vec!["claude", "pi"]);
        assert!(installed(OsStr::new("")).is_empty());
    }

    #[test]
    fn agent_for_command_handles_paths_and_leading_env_assignments() {
        assert_eq!(agent_for_command("claude"), Some(&agent_by_id("claude")));
        assert_eq!(
            agent_for_command("/opt/homebrew/bin/codex --model o3"),
            Some(&agent_by_id("codex"))
        );
        assert_eq!(
            agent_for_command("FOO=bar API_KEY=\"a b\" /usr/local/bin/pi --model sonnet:high"),
            Some(&agent_by_id("pi"))
        );
        assert_eq!(
            agent_for_command(r"'C:\tools\agy.exe'"),
            None,
            "unexpected suffix should not match"
        );
        assert_eq!(
            agent_for_command(r"'C:\tools\agy' --model x"),
            Some(&agent_by_id("agy"))
        );
        assert_eq!(
            agent_for_command("C:/tools/agy --model x"),
            Some(&agent_by_id("agy"))
        );
        assert_eq!(agent_for_command("custom-agent --flag"), None);
        assert_eq!(agent_for_command("FOO=bar"), None);
        assert_eq!(agent_for_command("   "), None);
    }

    #[test]
    fn agent_name_normalizes_and_validates() {
        assert_eq!(
            agent_name("Code Reviewer").as_deref(),
            Some("code-reviewer")
        );
        assert_eq!(agent_name("Grok").as_deref(), Some("grok"));
        assert_eq!(agent_name("my_agent 2!").as_deref(), Some("my_agent-2"));
        assert_eq!(agent_name("  A---B  ").as_deref(), Some("a-b"));
        assert_eq!(agent_name("_helper").as_deref(), Some("helper"));
        assert_eq!(agent_name("__my_agent").as_deref(), Some("my_agent"));
        assert_eq!(agent_name("t0").as_deref(), Some("t0"));
        assert_eq!(agent_name("t3po").as_deref(), Some("t3po"));
        assert_eq!(agent_name("tmp").as_deref(), Some("tmp"));
        assert_eq!(agent_name("tty").as_deref(), Some("tty"));
        assert_eq!(agent_name("t7"), None);
        assert_eq!(agent_name("T7"), None);
        assert_eq!(agent_name("t1b"), None);
        assert_eq!(agent_name("t9zzzzzzzzzz"), None);
        assert_eq!(agent_name(""), None);
        assert_eq!(agent_name("   !!!  "), None);
        assert_eq!(agent_name("日本語"), None);
        assert_eq!(agent_name("___"), None);

        let long = agent_name(&"abcdefghij ".repeat(5)).expect("long slug");
        assert!(long.len() <= MAX_AGENT_NAME_LEN);
        assert!(!long.ends_with('-'));
        assert!(is_valid_hc_name(&long));
    }

    #[cfg(unix)]
    #[test]
    fn one_program_under_two_names_is_offered_once() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("tempdir");
        let grok = dir.path().join("grok");
        std::fs::write(&grok, "#!/bin/sh\n").expect("write grok");
        std::fs::set_permissions(&grok, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        std::os::unix::fs::symlink(&grok, dir.path().join("cursor-agent")).expect("symlink");

        let ids: Vec<_> = installed(dir.path().as_os_str())
            .iter()
            .map(|agent| agent.id)
            .collect();
        assert_eq!(ids, ["grok"]);
    }
}
