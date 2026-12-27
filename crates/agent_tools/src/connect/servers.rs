//! The servers that a CLI has, in its own file.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};
use toml_edit::{Array, DocumentMut, InlineTable, Item};

use super::files::{
    atomic_write, edit_json, ensure_object_field, parse_jsonc_object, read_json, read_jsonc,
    read_optional_file, read_toml, write_toml,
};
use crate::tools::HOLD_VARIABLE;

const CODEX_TOOL_SECONDS: i64 = 3600;
/// Left for the reply to arrive before Codex gives up.
const CODEX_SPARE_SECONDS: i64 = 30;
const CODEX_ENV_VARS: &[&str] = &["HC_TERMINAL_ID", "HC_TERMINAL_SOCKET"];

pub enum Servers {
    Json { file: PathBuf, table: &'static str },
    Codex { file: PathBuf },
    Grok { file: PathBuf },
    OpenCode { file: PathBuf },
}

impl Servers {
    pub fn file(&self) -> &Path {
        match self {
            Self::Json { file, .. }
            | Self::Codex { file }
            | Self::Grok { file }
            | Self::OpenCode { file } => file,
        }
    }

    /// The program of the server `name`, if there is one. It is empty for a server that
    /// runs elsewhere.
    pub fn program(&self, name: &str) -> Result<Option<PathBuf>> {
        let program = match self {
            Self::Json { file, table } => {
                let root = read_json(file)?;
                let server = root.get(*table).and_then(|servers| servers.get(name));
                server.map(|server| program_of(server).to_owned())
            }
            Self::Codex { file } | Self::Grok { file } => {
                let document = read_toml(file)?;
                let server = toml_server(&document, name);
                server.map(|server| {
                    let command = server.get("command").and_then(Item::as_str);
                    command.unwrap_or("").to_owned()
                })
            }
            Self::OpenCode { file } => {
                let root = read_jsonc(file)?;
                let server = root.get("mcp").and_then(|mcp| {
                    let nested = mcp.get("servers").and_then(|servers| servers.get(name));
                    nested.or_else(|| mcp.get(name))
                });
                server.map(|server| program_of(server).to_owned())
            }
        };
        Ok(program.map(PathBuf::from))
    }

    /// Only for a CLI that has no command for it.
    pub fn write(&self, name: &str, program: &Path) -> Result<()> {
        let Self::Json { file, table } = self else {
            bail!("this file is written by its own program");
        };
        edit_json(file, |root| {
            let servers = ensure_object_field(root, table, file)?;
            let server =
                json!({ "type": "stdio", "command": program.to_string_lossy(), "args": [] });
            servers.insert(name.to_owned(), server);
            Ok(())
        })?;
        Ok(())
    }

    /// Whether it was there.
    pub fn remove(&self, name: &str) -> Result<bool> {
        match self {
            Self::Json { file, table } => {
                if read_optional_file(file)?.is_none() {
                    return Ok(false);
                }
                edit_json(file, |root| {
                    if let Some(servers) = root.get_mut(*table) {
                        let servers = servers.as_object_mut();
                        servers
                            .with_context(|| {
                                format!("expected object at {table} in {}", file.display())
                            })?
                            // `remove` would move another entry of the user's.
                            .shift_remove(name);
                    }
                    Ok(())
                })
            }
            Self::Codex { file } | Self::Grok { file } => {
                let mut document = read_toml(file)?;
                let servers = document.get_mut("mcp_servers");
                let servers = servers.and_then(Item::as_table_like_mut);
                match servers.and_then(|servers| servers.remove(name)) {
                    Some(_) => write_toml(file, &document),
                    None => Ok(false),
                }
            }
            Self::OpenCode { file } => remove_opencode_server(file, name),
        }
    }

    /// Whatever the CLI does not set by itself. Says whether something was missing.
    pub fn set_up(&self, name: &str) -> Result<bool> {
        match self {
            Self::Codex { file } => set_up_codex(file, name),
            Self::Json { .. } | Self::Grok { .. } | Self::OpenCode { .. } => Ok(false),
        }
    }
}

fn program_of(server: &Value) -> &str {
    let command = match server.get("command") {
        Some(Value::Array(command)) => command.first(),
        command => command,
    };
    command.and_then(Value::as_str).unwrap_or("")
}

pub fn toml_server<'a>(document: &'a DocumentMut, name: &str) -> Option<&'a Item> {
    document.get("mcp_servers")?.get(name)
}

fn remove_opencode_server(path: &Path, name: &str) -> Result<bool> {
    let Some(mut text) = read_optional_file(path)? else {
        return Ok(false);
    };
    let mut changed = false;
    for table_path in [&["mcp", "servers"][..], &["mcp"][..]] {
        let root = Value::Object(parse_jsonc_object(&text, path)?);
        let table = table_path
            .iter()
            .try_fold(&root, |value, key| value.get(*key));
        if table.and_then(|table| table.get(name)).is_none() {
            continue;
        }
        let key_path = table_path.iter().copied().chain([name]).collect::<Vec<_>>();
        let (range, replacement) =
            settings_json::replace_value_in_json_text(&text, &key_path, 2, None, None);
        text.replace_range(range, &replacement);
        changed = true;
    }
    if changed {
        parse_jsonc_object(&text, path)?;
        atomic_write(path, &text)?;
    }
    Ok(changed)
}

/// Codex starts servers with a clean environment, and without these an agent is
/// nobody and cannot be answered.
fn set_up_codex(path: &Path, name: &str) -> Result<bool> {
    let mut document = read_toml(path)?;
    let server = document
        .get_mut("mcp_servers")
        .and_then(|servers| servers.get_mut(name))
        .and_then(Item::as_table_mut)
        .with_context(|| format!("{} has no [mcp_servers.{name}]", path.display()))?;
    let env_vars = server
        .entry("env_vars")
        .or_insert_with(|| toml_edit::value(Array::new()))
        .as_array_mut()
        .context("env_vars is not a list")?;
    for variable in CODEX_ENV_VARS {
        if !env_vars
            .iter()
            .any(|value| value.as_str() == Some(variable))
        {
            env_vars.push(*variable);
        }
    }
    // An agent can take longer than the minute that Codex gives a tool.
    if !server.contains_key("tool_timeout_sec") {
        server.insert("tool_timeout_sec", toml_edit::value(CODEX_TOOL_SECONDS));
        let env = server
            .entry("env")
            .or_insert_with(|| toml_edit::value(InlineTable::new()))
            .as_table_like_mut()
            .context("env is not a table")?;
        let hold = CODEX_TOOL_SECONDS - CODEX_SPARE_SECONDS;
        env.insert(HOLD_VARIABLE, toml_edit::value(hold.to_string()));
    }
    write_toml(path, &document)
}
