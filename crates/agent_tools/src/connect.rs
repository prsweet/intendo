//! Connects the CLIs of the user to our tools for good, so that agents which were
//! not started by Intendo have them too.

mod clis;
mod files;
mod replies;
mod servers;

use std::path::{Path, PathBuf};

use agent_hub_client::TOOL_SERVER;
use agent_launch::AgentCli;
use anyhow::{Result, bail};
use serde::Serialize;

use clis::{Env, Setup, Way};
use replies::Replies;

const NO_SUPPORT: &str = "it has no built-in MCP support";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ConnectionState {
    Connected,
    NotConnected,
    OtherPath,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct CliStatus {
    id: &'static str,
    name: &'static str,
    status: ConnectionState,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_path: Option<String>,
    replies_allowed: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Status {
        json: bool,
    },
    Connect {
        only: Vec<String>,
        allow_replies: bool,
    },
    Disconnect {
        only: Vec<String>,
    },
    Help,
}

pub fn run_cli(args: &[String]) -> i32 {
    let command = match parse_args(args) {
        Ok(command) => command,
        Err(err) => {
            eprintln!("intendo-agents: {err}");
            eprintln!("Run 'intendo-agents --help' for usage.");
            return 2;
        }
    };

    if matches!(command, Command::Help) {
        print_help();
        return 0;
    }

    let env = match Env::from_process() {
        Ok(env) => env,
        Err(err) => {
            eprintln!("intendo-agents: {err:#}");
            return 1;
        }
    };

    match command {
        Command::Status { json } => run_status(&env, json),
        Command::Connect {
            only,
            allow_replies,
        } => run_connect(&env, &only, allow_replies),
        Command::Disconnect { only } => run_disconnect(&env, &only),
        Command::Help => 0,
    }
}

fn parse_args(args: &[String]) -> Result<Command> {
    let Some((first, rest)) = args.split_first() else {
        bail!("missing subcommand");
    };
    match first.as_str() {
        "-h" | "--help" | "help" => Ok(Command::Help),
        "status" => {
            let mut json = false;
            for arg in rest {
                match arg.as_str() {
                    "--json" => json = true,
                    "-h" | "--help" => return Ok(Command::Help),
                    other => bail!("unknown flag for status: {other}"),
                }
            }
            Ok(Command::Status { json })
        }
        "connect" => {
            let (only, allow_replies) = parse_connect_flags(rest, true)?;
            Ok(Command::Connect {
                only,
                allow_replies,
            })
        }
        "disconnect" => {
            let (only, _) = parse_connect_flags(rest, false)?;
            Ok(Command::Disconnect { only })
        }
        other => bail!("unknown subcommand: {other}"),
    }
}

fn parse_connect_flags(args: &[String], accept_allow_replies: bool) -> Result<(Vec<String>, bool)> {
    let mut only = Vec::new();
    let mut allow_replies = false;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if arg == "--only" {
            index += 1;
            let start = index;
            while index < args.len() && !args[index].starts_with('-') {
                for part in args[index].split(',') {
                    let trimmed = part.trim();
                    if !trimmed.is_empty() {
                        only.push(trimmed.to_owned());
                    }
                }
                index += 1;
            }
            if index == start {
                bail!("--only requires at least one CLI id");
            }
        } else if let Some(value) = arg.strip_prefix("--only=") {
            let mut added = false;
            for part in value.split(',') {
                let trimmed = part.trim();
                if !trimmed.is_empty() {
                    only.push(trimmed.to_owned());
                    added = true;
                }
            }
            if !added {
                bail!("--only requires at least one CLI id");
            }
            index += 1;
        } else if accept_allow_replies && arg == "--allow-replies" {
            allow_replies = true;
            index += 1;
        } else {
            bail!("unknown flag: {arg}");
        }
    }
    Ok((only, allow_replies))
}

fn print_help() {
    println!("Usage:");
    println!("  intendo-agents                                    Run the stdio MCP server");
    println!(
        "  intendo-agents status [--json]                    Show connection status for installed CLIs"
    );
    println!("  intendo-agents connect [--only <id>...] [--allow-replies]");
    println!(
        "                                                   Connect installed CLIs to this binary"
    );
    println!("  intendo-agents disconnect [--only <id>...]        Remove entries added by connect");
}

fn run_status(env: &Env, as_json: bool) -> i32 {
    let installed = agent_launch::installed(&env.path);
    let statuses: Vec<CliStatus> = installed
        .iter()
        .map(|agent| inspect_cli(env, *agent))
        .collect();
    if as_json {
        match serde_json::to_string_pretty(&statuses) {
            Ok(text) => {
                println!("{text}");
                0
            }
            Err(err) => {
                eprintln!("intendo-agents: failed to serialize status: {err}");
                1
            }
        }
    } else {
        for status in statuses {
            let state = match status.status {
                ConnectionState::Connected => "connected",
                ConnectionState::NotConnected => "not connected",
                ConnectionState::OtherPath => "other path",
                ConnectionState::Unsupported => "unsupported",
            };
            let replies = if status.replies_allowed {
                ", replies allowed"
            } else {
                ""
            };
            match (&status.reason, &status.current_path) {
                (Some(reason), _) => {
                    println!("{} ({}): {state} ({reason})", status.name, status.id)
                }
                (None, Some(path)) => {
                    println!("{} ({}): {state} ({path}{replies})", status.name, status.id)
                }
                (None, None) => println!("{} ({}): {state}{replies}", status.name, status.id),
            }
        }
        0
    }
}

fn run_connect(env: &Env, only: &[String], allow_replies: bool) -> i32 {
    let (targets, unknown) = select_targets(env, only);
    let mut had_error = !unknown.is_empty();
    for id in unknown {
        eprintln!("{id}: unknown or not installed");
    }
    for agent in targets {
        match connect_cli(env, agent, allow_replies) {
            Ok(note) => println!("{} ({}): {note}", agent.name, agent.id),
            Err(err) => {
                had_error = true;
                eprintln!("{} ({}): failed: {err:#}", agent.name, agent.id);
            }
        }
    }
    i32::from(had_error)
}

fn run_disconnect(env: &Env, only: &[String]) -> i32 {
    let (targets, unknown) = select_targets(env, only);
    let mut had_error = !unknown.is_empty();
    for id in unknown {
        eprintln!("{id}: unknown or not installed");
    }
    for agent in targets {
        match disconnect_cli(env, agent) {
            Ok(note) => println!("{} ({}): {note}", agent.name, agent.id),
            Err(err) => {
                had_error = true;
                eprintln!("{} ({}): failed: {err:#}", agent.name, agent.id);
            }
        }
    }
    i32::from(had_error)
}

fn select_targets(env: &Env, only: &[String]) -> (Vec<AgentCli>, Vec<String>) {
    let installed = agent_launch::installed(&env.path);
    if only.is_empty() {
        return (installed, Vec::new());
    }
    let mut targets = Vec::new();
    let mut missing = Vec::new();
    for requested in only {
        if let Some(agent) = installed
            .iter()
            .copied()
            .find(|agent| agent.id == requested.as_str())
        {
            if !targets.contains(&agent) {
                targets.push(agent);
            }
        } else {
            missing.push(requested.clone());
        }
    }
    (targets, missing)
}

fn inspect_cli(env: &Env, agent: AgentCli) -> CliStatus {
    let status = |status, reason| CliStatus {
        id: agent.id,
        name: agent.name,
        status,
        reason,
        current_path: None,
        replies_allowed: false,
    };
    let setup = Setup::of(&agent, env);
    let entry = match setup.and_then(|setup| setup.as_ref().map(entry).transpose()) {
        Ok(Some(entry)) => entry,
        Ok(None) => return status(ConnectionState::Unsupported, Some(NO_SUPPORT.to_owned())),
        Err(error) => return status(ConnectionState::Unsupported, Some(format!("{error:#}"))),
    };
    let Some(entry) = entry else {
        return status(ConnectionState::NotConnected, None);
    };
    let state = match entry.is_current(env) {
        true => ConnectionState::Connected,
        false => ConnectionState::OtherPath,
    };
    CliStatus {
        current_path: Some(entry.program.to_string_lossy().into_owned()),
        replies_allowed: entry.replies_allowed,
        ..status(state, None)
    }
}

/// The server that a CLI has for our tools.
struct Entry {
    program: PathBuf,
    replies_allowed: bool,
}

impl Entry {
    fn is_current(&self, env: &Env) -> bool {
        real_path(&self.program) == real_path(&env.exe_path)
    }
}

fn entry(setup: &Setup) -> Result<Option<Entry>> {
    let Some(program) = setup.servers.program(TOOL_SERVER)? else {
        return Ok(None);
    };
    Ok(Some(Entry {
        program,
        replies_allowed: setup.replies.are_allowed(TOOL_SERVER)?,
    }))
}

fn real_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn connect_cli(env: &Env, agent: AgentCli, allow_replies: bool) -> Result<String> {
    let Some(setup) = Setup::of(&agent, env)? else {
        return Ok(format!("unsupported ({NO_SUPPORT})"));
    };
    let mut notes = Vec::new();
    match entry(&setup)? {
        Some(entry) if entry.is_current(env) => notes.push("already connected"),
        Some(_) => {
            remove(env, &agent, &setup)?;
            add(env, &agent, &setup)?;
            notes.push("updated connection");
        }
        None => {
            add(env, &agent, &setup)?;
            notes.push("connected");
        }
    }
    if setup.servers.set_up(TOOL_SERVER)? {
        notes.push("configured env_vars");
    }

    match setup.replies {
        _ if !allow_replies => {}
        Replies::AlwaysAsked => {
            notes.push("this CLI can't allow single tools, so it asks about each reply");
        }
        _ => notes.push(match setup.replies.allow(TOOL_SERVER)? {
            true => "allowed replies",
            false => "replies already allowed",
        }),
    }
    Ok(notes.join(", "))
}

fn disconnect_cli(env: &Env, agent: AgentCli) -> Result<String> {
    let Some(setup) = Setup::of(&agent, env)? else {
        return Ok(format!("unsupported ({NO_SUPPORT})"));
    };
    let was_connected = remove(env, &agent, &setup)?;
    let were_allowed = setup.replies.forget(TOOL_SERVER)?;
    Ok(match (was_connected, were_allowed) {
        (false, false) => "not connected",
        (true, false) => "disconnected",
        (false, true) => "removed reply allow rules",
        (true, true) => "disconnected, removed reply allow rules",
    }
    .to_owned())
}

fn add(env: &Env, agent: &AgentCli, setup: &Setup) -> Result<()> {
    match setup.add {
        Way::Told { before, after } => {
            let program = env.exe_path.to_string_lossy();
            let arguments = [before, &[TOOL_SERVER], after, &[&program]].concat();
            env.run(agent.program, &arguments)
        }
        Way::Written => setup.servers.write(TOOL_SERVER, &env.exe_path),
    }
}

/// Whether it was there.
fn remove(env: &Env, agent: &AgentCli, setup: &Setup) -> Result<bool> {
    let is_there = setup.servers.program(TOOL_SERVER)?.is_some();
    if is_there && let Way::Told { before, after } = setup.remove {
        env.run(agent.program, &[before, &[TOOL_SERVER], after].concat())?;
    }
    // Some leave a part of it in their file.
    let is_left = setup.servers.remove(TOOL_SERVER)?;
    Ok(is_there || is_left)
}

#[cfg(all(test, unix))]
mod tests;
