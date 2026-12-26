//! What a CLI may call without asking the user. Only what is harmless is ever allowed
//! here: seeing who is there, and answering what somebody asked.

use std::path::{Path, PathBuf};

use agent_hub_client::Tool;
use anyhow::{Context as _, Result, bail};
use serde_json::{Map, Value, json};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, TableLike};

use super::files::{
    edit_json, ensure_array_field, ensure_object_field, parse_json_object, parse_jsonc_object,
    read_json, read_jsonc, read_optional_file, read_toml, write_json, write_toml,
};
use super::servers::toml_server;

const SAFE_TOOLS: [Tool; 3] = [Tool::ListAgents, Tool::CheckRequest, Tool::Reply];

pub enum Replies {
    /// The CLI can't allow single tools.
    AlwaysAsked,
    /// A list of rules at `permissions.allow`.
    Json {
        file: PathBuf,
        /// How the CLI writes a tool of a server.
        rule: fn(&str, &str) -> String,
    },
    /// Part of the server itself.
    Codex {
        file: PathBuf,
    },
    Grok {
        file: PathBuf,
    },
    OpenCode {
        file: PathBuf,
    },
}

impl Replies {
    pub fn are_allowed(&self, server: &str) -> Result<bool> {
        Ok(match self {
            Self::AlwaysAsked => false,
            Self::Json { file, rule } => {
                let root = read_json(file)?;
                let allowed = root.get("permissions").and_then(|it| it.get("allow"));
                let allowed = allowed.and_then(Value::as_array);
                let mut rules = SAFE_TOOLS.iter().map(|tool| rule(server, tool.name()));
                allowed.is_some_and(|allowed| {
                    rules.all(|rule| allowed.iter().any(|it| it.as_str() == Some(&rule)))
                })
            }
            Self::Codex { file } => {
                let document = read_toml(file)?;
                let tools = toml_server(&document, server).and_then(|it| it.get("tools"));
                SAFE_TOOLS.iter().all(|tool| {
                    let mode = tools.and_then(|it| it.get(tool.name())?.get("approval_mode"));
                    mode.and_then(Item::as_str) == Some("approve")
                })
            }
            Self::Grok { file } => {
                let document = read_toml(file)?;
                let mut rules = grok_rules(server).into_iter();
                rules.all(|rule| has_grok_rule(&document, &rule))
            }
            Self::OpenCode { file } => {
                let root = read_jsonc(file)?;
                let allowed = root.get("permissions").and_then(Value::as_array);
                let mut rules = opencode_rules(server).into_iter();
                allowed.is_some_and(|allowed| {
                    rules.all(|rule| allowed.iter().any(|it| is_opencode_allow_rule(it, &rule)))
                })
            }
        })
    }

    /// Whether something had to be changed for it.
    pub fn allow(&self, server: &str) -> Result<bool> {
        match self {
            Self::AlwaysAsked => bail!("this CLI can't allow single tools"),
            Self::Json { file, rule } => edit_json(file, |root| {
                let permissions = ensure_object_field(root, "permissions", file)?;
                let allowed = ensure_array_field(permissions, "allow", file)?;
                for tool in SAFE_TOOLS {
                    let rule = Value::from(rule(server, tool.name()));
                    if !allowed.contains(&rule) {
                        allowed.push(rule);
                    }
                }
                Ok(())
            }),
            Self::Codex { file } => allow_in_codex(file, server),
            Self::Grok { file } => allow_in_grok(file, server),
            Self::OpenCode { file } => allow_in_opencode(file, server),
        }
    }

    /// Whether there was something to remove.
    pub fn forget(&self, server: &str) -> Result<bool> {
        match self {
            // With Codex it went away with the server.
            Self::AlwaysAsked | Self::Codex { .. } => Ok(false),
            Self::Json { file, rule } => {
                if read_optional_file(file)?.is_none() {
                    return Ok(false);
                }
                let rules = SAFE_TOOLS.map(|tool| rule(server, tool.name()));
                edit_json(file, |root| {
                    let allowed = root
                        .get_mut("permissions")
                        .and_then(|it| it.get_mut("allow"));
                    if let Some(allowed) = allowed {
                        let allowed = allowed.as_array_mut().with_context(|| {
                            format!("expected array at permissions.allow in {}", file.display())
                        })?;
                        allowed.retain(|it| !rules.iter().any(|rule| it.as_str() == Some(rule)));
                    }
                    Ok(())
                })
            }
            Self::Grok { file } => forget_in_grok(file, server),
            Self::OpenCode { file } => forget_in_opencode(file, server),
        }
    }
}

fn grok_rules(server: &str) -> [String; 3] {
    SAFE_TOOLS.map(|tool| format!("{server}__{}", tool.name()))
}

fn opencode_rules(server: &str) -> [String; 3] {
    SAFE_TOOLS.map(|tool| format!("{server}_{}", tool.name()))
}

fn allow_in_codex(path: &Path, name: &str) -> Result<bool> {
    let mut document = read_toml(path)?;
    let server = document
        .get_mut("mcp_servers")
        .and_then(|servers| servers.get_mut(name))
        .and_then(Item::as_table_mut)
        .with_context(|| format!("{} has no [mcp_servers.{name}]", path.display()))?;
    let tools = server
        .entry("tools")
        .or_insert_with(|| {
            let mut tools = Table::new();
            tools.set_implicit(true);
            Item::Table(tools)
        })
        .as_table_mut()
        .context("tools is not a table")?;
    for tool in SAFE_TOOLS.map(Tool::name) {
        tools
            .entry(tool)
            .or_insert_with(toml_edit::table)
            .as_table_mut()
            .with_context(|| format!("tools.{tool} is not a table"))?
            .insert("approval_mode", toml_edit::value("approve"));
    }
    write_toml(path, &document)
}

fn is_opencode_allow_rule(rule: &Value, action: &str) -> bool {
    rule.get("action").and_then(Value::as_str) == Some(action)
        && rule.get("resource").and_then(Value::as_str) == Some("*")
        && rule.get("effect").and_then(Value::as_str) == Some("allow")
}

/// The rules are a list, and a list with comments in it can't be written back
/// whole, so such a file is left to its owner.
fn edit_opencode_rules(path: &Path, edit: impl FnOnce(&mut Vec<Value>)) -> Result<bool> {
    let text = read_optional_file(path)?;
    let mut root = match &text {
        Some(text) => parse_jsonc_object(text, path)?,
        None => Map::new(),
    };
    let rules = ensure_array_field(&mut root, "permissions", path)?;
    let before = rules.clone();
    edit(rules);
    if *rules == before {
        return Ok(false);
    }
    if rules.is_empty() {
        root.shift_remove("permissions");
    }
    if let Some(text) = &text
        && parse_json_object(text, path).is_err()
    {
        bail!(
            "{} has comments, so change its permissions by hand",
            path.display()
        );
    }
    write_json(path, root)?;
    Ok(true)
}

fn allow_in_opencode(path: &Path, server: &str) -> Result<bool> {
    edit_opencode_rules(path, |rules| {
        for action in opencode_rules(server) {
            if !rules
                .iter()
                .any(|rule| is_opencode_allow_rule(rule, &action))
            {
                rules.push(json!({ "action": action, "resource": "*", "effect": "allow" }));
            }
        }
    })
}

fn forget_in_opencode(path: &Path, server: &str) -> Result<bool> {
    edit_opencode_rules(path, |rules| {
        let actions = opencode_rules(server);
        rules.retain(|rule| {
            !actions
                .iter()
                .any(|action| is_opencode_allow_rule(rule, action))
        });
    })
}

fn grok_rules_in(document: &DocumentMut) -> Option<&Item> {
    document.get("permission")?.get("rules")
}

fn is_grok_allow_rule(rule: &dyn TableLike, pattern: &str) -> bool {
    let field = |name| rule.get(name).and_then(Item::as_str);
    field("action") == Some("allow")
        && field("tool") == Some("MCPTool")
        && field("pattern") == Some(pattern)
}

fn has_grok_rule(document: &DocumentMut, pattern: &str) -> bool {
    match grok_rules_in(document) {
        Some(Item::Value(toml_edit::Value::Array(rules))) => rules
            .iter()
            .filter_map(toml_edit::Value::as_inline_table)
            .any(|rule| is_grok_allow_rule(rule, pattern)),
        Some(Item::ArrayOfTables(rules)) => {
            rules.iter().any(|rule| is_grok_allow_rule(rule, pattern))
        }
        _ => false,
    }
}

fn allow_in_grok(path: &Path, server: &str) -> Result<bool> {
    let mut document = read_toml(path)?;
    for pattern in grok_rules(server) {
        if has_grok_rule(&document, &pattern) {
            continue;
        }
        let rules = document
            .entry("permission")
            .or_insert_with(toml_edit::table)
            .as_table_mut()
            .context("permission is not a table")?
            .entry("rules")
            .or_insert_with(|| toml_edit::value(Array::new()));
        let fields = [
            ("action", "allow"),
            ("tool", "MCPTool"),
            ("pattern", pattern.as_str()),
        ];
        match rules {
            Item::Value(toml_edit::Value::Array(rules)) => {
                rules.push(InlineTable::from_iter(fields))
            }
            Item::ArrayOfTables(rules) => rules.push(Table::from_iter(fields)),
            _ => bail!("permission.rules is not a list in {}", path.display()),
        }
    }
    write_toml(path, &document)
}

fn forget_in_grok(path: &Path, server: &str) -> Result<bool> {
    let mut document = read_toml(path)?;
    let patterns = grok_rules(server);
    let is_ours = |rule: &dyn TableLike| {
        patterns
            .iter()
            .any(|pattern| is_grok_allow_rule(rule, pattern))
    };
    if !patterns
        .iter()
        .any(|pattern| has_grok_rule(&document, pattern))
    {
        return Ok(false);
    }
    let Some(permission) = document
        .get_mut("permission")
        .and_then(Item::as_table_like_mut)
    else {
        return Ok(false);
    };
    let is_empty = match permission.get_mut("rules") {
        Some(Item::Value(toml_edit::Value::Array(rules))) => {
            rules.retain(|rule| !rule.as_inline_table().is_some_and(|rule| is_ours(rule)));
            rules.is_empty()
        }
        Some(Item::ArrayOfTables(rules)) => {
            rules.retain(|rule| !is_ours(rule));
            rules.is_empty()
        }
        _ => false,
    };
    if is_empty {
        permission.remove("rules");
    }
    if permission.is_empty() {
        document.remove("permission");
    }
    write_toml(path, &document)
}
