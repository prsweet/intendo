//! Antigravity. Our tools, instructions and hook are a plugin in a folder of the
//! session.

use std::path::{Path, PathBuf};

use agent_hub_client::{Account, Limit, Model, Role, TOOL_SERVER};
use anyhow::{Result, bail};
use serde_json::{Value, json};

use super::{AgentCli, Guard, Recipe, ends_with_hint};
use crate::models::{Offer, Question, percent};
use crate::shell::command_line;
use crate::spent::time_ms;
use crate::start::{
    branch_folders, environment, git_directories, hook_command, instructions, path_text, tool_names,
};
use crate::{Assignment, Hook, Start};

pub(super) const CLI: AgentCli = AgentCli {
    id: "agy",
    name: "Antigravity",
    program: "agy",
    chat_id: "antigravity-acp",
    reports_status: true,
    recipe: &Antigravity,
};

// Our tools are there from its second turn on. A first turn that needs none of
// them lets the message that the hub types be the second.
const WARM_UP: &str = "Say ready, then wait for your task.";

/// The least first.
const EFFORTS: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

#[derive(Debug)]
struct Antigravity;

fn shows_limit(screen: &str) -> bool {
    let mut bottom = screen
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(8);
    CLI.shows_question(screen)
        && bottom.any(|line| line.contains("Wait until quota resets"))
        && bottom.any(|line| line.contains("Switch model"))
}

impl Recipe for Antigravity {
    fn guard(&self) -> Guard {
        Guard::ItsCli
    }

    fn limit_notice(&self) -> Option<fn(&str) -> bool> {
        Some(shows_limit)
    }

    // Its trust, quota and permission dialogs all take keys, so typed text
    // answers them. Only the permission one is reported as `blocked`.
    fn shows_question(&self, screen: &str) -> bool {
        ends_with_hint(screen, &["↑/↓ navigate"])
    }

    fn start(&self, assignment: &Assignment) -> Result<Start> {
        line(assignment, is_trusted(assignment.project))
    }

    fn questions(&self) -> &'static [Question] {
        &[
            Question {
                arguments: &["models"],
                input: None,
                read: read_models,
            },
            Question {
                arguments: &["usage"],
                input: None,
                read: read_limits,
            },
        ]
    }

    // Its hook runs before every tool and has no other way to ask the user than
    // its own, so everything is decided here.
    fn read_hook(&self, role: Option<Role>, question: &str) -> Result<Hook> {
        Ok(Hook::Decided(gate(role, question).to_string()))
    }

    fn answer_hook(&self, _allowed: Option<bool>) -> Result<String> {
        Ok("{}".to_owned())
    }
}

/// Trust is for one folder, so ours gets it only where the user has given it to
/// the project.
pub(crate) fn line(assignment: &Assignment, is_project_trusted: bool) -> Result<Start> {
    let role = assignment.role;
    let may_write = role.is_none_or(Role::may_change_files);
    let kit = assignment.session.join("kit");
    let plugin = kit.join(".agents/plugins/intendo");
    let settings = assignment.session.join("antigravity.json");

    let mut files = vec![
        (
            plugin.join("plugin.json"),
            json!({ "name": "intendo" }).to_string(),
        ),
        (
            plugin.join("mcp_config.json"),
            json!({ "mcpServers": { TOOL_SERVER: {
                "command": path_text(&assignment.tools.program)?,
                "args": [],
                "env": environment(assignment),
            } } })
            .to_string(),
        ),
        (
            plugin.join("hooks.json"),
            json!({ "intendo": { "PreToolUse": [{
                "matcher": "*",
                "hooks": [{ "type": "command", "command": hook_command(assignment)?, "timeout": 10 }],
            }] } })
            .to_string(),
        ),
    ];
    let instructions = instructions(assignment);
    if !instructions.is_empty() {
        files.push((plugin.join("rules/AGENTS.md"), instructions));
    }

    let mut trusted = vec![path_text(&kit)?];
    if is_project_trusted {
        trusted.push(path_text(assignment.folder)?);
    }
    // Its name for a server of a plugin is the plugin's and the server's.
    let mut allowed = tool_names(role)
        .map(|tool| format!("mcp(intendo_{TOOL_SERVER}/{tool})"))
        .collect::<Vec<_>>();
    let mut denied = Vec::new();
    // It asks before it opens anything called `.git`, also the file that says where
    // that of a worktree is. A rule for the directory itself would keep git from
    // writing there.
    let git_file = assignment.folder.join(".git");
    if git_file.is_file() {
        allowed.push(format!("read_file({})", path_text(&git_file)?));
    }
    // A rule inside another one, or around the folder, keeps its sandbox from
    // blocking anything. So only the folder and the git directory outside it are
    // denied; it writes nowhere else without asking.
    if !may_write {
        denied.push(format!("write_file({})", path_text(assignment.folder)?));
        // The last one is what a worktree shares with the project.
        if let Some(git) = git_directories(assignment.folder).pop() {
            let git = path_text(&git)?;
            allowed.push(format!("read_file({git})"));
            if !Path::new(&git).starts_with(assignment.folder) {
                denied.push(format!("write_file({git})"));
            }
        }
    }
    // Writing there stays a question, and its hook denies a manager that.
    if let Some(folders) = branch_folders(assignment) {
        allowed.push(format!("read_file({})", path_text(&folders)?));
    }
    // Its hook lets a command through if the hook itself fails.
    if role.is_some_and(Role::is_manager) {
        denied.push("command(*)".to_owned());
    }
    let mut session = json!({
        "trustedWorkspaces": trusted,
        "permissions": { "allow": allowed, "deny": denied },
    });
    if !may_write {
        // Its automatic mode approves what it finds harmless.
        session["agentMode"] = json!("");
        session["toolPermission"] = json!("proceed-in-sandbox");
    }
    files.push((settings.clone(), session.to_string()));

    let mut words = vec![CLI.program.to_owned()];
    if let Some(model) = assignment.model {
        let model = model_and_effort(model, assignment.effort);
        words.extend(["--model".to_owned(), model]);
    }
    if let Some(effort) = assignment.effort {
        words.extend(["--effort".to_owned(), effort.to_owned()]);
    }
    words.extend([
        "--add-dir".to_owned(),
        path_text(&kit)?,
        "--settings".to_owned(),
        path_text(&settings)?,
    ]);
    let is_in_a_plan = role.is_some_and(Role::is_in_a_plan);
    if is_in_a_plan {
        words.push("--sandbox".to_owned());
    }

    if is_in_a_plan || assignment.message.is_some() {
        words.extend(["--prompt-interactive".to_owned(), WARM_UP.to_owned()]);
    }

    Ok(Start {
        line: command_line(words.iter().map(String::as_str)),
        files,
        has_message: false,
    })
}

fn gate(role: Option<Role>, question: &str) -> Value {
    let may_write = role.is_none_or(Role::may_change_files);
    let deny = |reason: &str| json!({ "decision": "deny", "reason": reason });
    let question = serde_json::from_str::<Value>(question).unwrap_or_default();
    let call = &question["toolCall"];
    let Some(tool) = call["name"].as_str() else {
        return if may_write {
            json!({})
        } else {
            deny("What this is can't be told.")
        };
    };
    if tool == "call_mcp_tool" {
        let server = call["args"]["ServerName"].as_str().unwrap_or_default();
        if server == format!("intendo_{TOOL_SERVER}") {
            return json!({});
        }
        // A server the user connected for good is a second copy of ours, which
        // does not know who calls.
        if server == TOOL_SERVER || !may_write {
            return deny("Use the tools of intendo_intendo.");
        }
        return json!({});
    }
    // It reaches other conversations, which may be the user's own.
    if tool == "send_message" && role.is_some_and(Role::is_in_a_plan) {
        return deny("Use the tools of intendo_intendo.");
    }
    if tool.contains("subagent") && role.is_some_and(Role::is_in_a_plan) {
        return deny("Do it yourself. Nobody would see your helpers in the plan.");
    }
    if may_write {
        return json!({});
    }
    let reads = [
        "read_", "view_", "list_", "find_", "grep_", "search_", "glob",
    ]
    .iter()
    .any(|prefix| tool.starts_with(prefix))
        || matches!(tool, "ask_question" | "update_steps" | "manage_task");
    let is_sandboxed_command = tool == "run_command"
        && !role.is_some_and(Role::is_manager)
        && call["args"]["BypassSandbox"].as_bool() != Some(true);
    if reads || is_sandboxed_command {
        json!({})
    } else {
        deny("Your role can't do that.")
    }
}

fn is_trusted(project: &Path) -> bool {
    let Some(home) = std::env::home_dir() else {
        return false;
    };
    let settings: PathBuf = home.join(".gemini/antigravity-cli/settings.json");
    let Ok(text) = std::fs::read_to_string(settings) else {
        return false;
    };
    serde_json::from_str::<Value>(&text).is_ok_and(|settings| {
        settings["trustedWorkspaces"]
            .as_array()
            .is_some_and(|folders| {
                folders
                    .iter()
                    .any(|folder| folder.as_str().map(Path::new) == Some(project))
            })
    })
}

/// The effort is part of each model's name, so there is none to choose.
fn read_models(output: &str, offer: &mut Offer) -> Result<()> {
    for line in output.lines() {
        let Some((id, name)) = line.split_once('\t') else {
            continue;
        };
        let (id, name) = (id.trim(), name.trim());
        // It lists a model once for each effort.
        let effort = id.rsplit_once('-');
        let effort = effort.filter(|(_, effort)| EFFORTS.contains(effort));
        let Some((id, effort)) = effort else {
            offer.models.push(Model::new(id, name));
            continue;
        };
        let known = offer.models.iter_mut().find(|model| model.id == id);
        if let Some(model) = known {
            model.efforts.push(effort.to_owned());
        } else {
            let name = name.rsplit_once(" (").map_or(name, |(name, _)| name);
            offer.models.push(Model {
                efforts: vec![effort.to_owned()],
                ..Model::new(id, name)
            });
        }
    }
    for model in &mut offer.models {
        let place = |effort: &String| EFFORTS.iter().position(|known| known == effort);
        model.efforts.sort_by_key(place);
    }
    if offer.models.is_empty() {
        bail!("there are no models in the list");
    }
    Ok(())
}

/// The model as it is called on the command line, where the effort is a part of it.
fn model_and_effort(model: &str, effort: Option<&str>) -> String {
    let has_effort = |model: &str| {
        let end = model.rsplit_once('-');
        end.is_some_and(|(_, effort)| EFFORTS.contains(&effort))
    };
    match effort {
        Some(effort) if EFFORTS.contains(&effort) && !has_effort(model) => {
            format!("{model}-{effort}")
        }
        _ => model.to_owned(),
    }
}

/// Such as `gemini` of `Gemini Models`, as in the ids of these models.
fn words_of(models: &str) -> Vec<String> {
    let words = models.split_whitespace().map(str::to_lowercase);
    let words = words.filter(|word| !matches!(word.as_str(), "models" | "and"));
    words.collect()
}

/// Lines of what is limited, which limit, how much is left and when it begins anew.
fn read_limits(output: &str, offer: &mut Offer) -> Result<()> {
    let limits = output
        .lines()
        .filter_map(|line| {
            let mut columns = line.split('\t').map(str::trim);
            let (models, name, left) = (columns.next()?, columns.next()?, columns.next()?);
            let left = left.strip_suffix('%')?.parse::<f64>().ok()?;
            let name = match name.trim_end_matches(" Limit Remaining") {
                "Weekly" => "week".to_owned(),
                "Five Hour" => "5 hours".to_owned(),
                name => name.to_lowercase(),
            };
            Some(Limit {
                name,
                used_percent: percent(100. - left),
                resets_ms: columns.next().and_then(time_ms),
                only_models: words_of(models),
            })
        })
        .collect::<Vec<_>>();
    if limits.is_empty() {
        bail!("there are no limits in the list");
    }
    offer.account = Some(Account { plan: None, limits });
    Ok(())
}

#[cfg(test)]
mod tests {
    use agent_hub_client::Role;
    use serde_json::json;

    use super::{CLI, gate};

    #[test]
    fn its_questions_are_told_from_its_composer() {
        let trust = "Do you trust the contents of this project?\n\n> Yes, I trust this folder\n  No, exit\n\n  ↑/↓ Navigate · enter Confirm\n          Gemini Helium · low\n";
        let quota = "  Switch model\n  Not now\n  Wait until quota resets tomorrow at 12:09 AM\n\nKeyboard: ↑/↓ Navigate  enter Select  esc Close\n\n          auto · Gemini Helium · xhigh\n";
        let permission = "Run this command?\n> 1. Yes, run command\n  4. No, cancel\n  ↑/↓ Navigate · tab Amend · ctrl+g edit/expand command\nesc to cancel          Gemini Helium · low\n";
        assert!(CLI.shows_limit(quota));
        assert!(!CLI.shows_limit(&format!("Wait until quota resets tomorrow\n{trust}")));
        for asks in [trust, permission] {
            assert!(!CLI.shows_limit(asks));
            assert!(CLI.shows_question(asks), "{asks}");
        }
        assert!(
            !CLI.shows_question("────\n>\n────\n? for shortcuts          Gemini Helium · low\n")
        );
    }

    #[test]
    fn an_agent_of_a_plan_sends_nothing_to_other_conversations() {
        let question = r#"{"toolCall":{"name":"send_message","args":{}}}"#;
        assert_eq!(gate(Some(Role::Writer), question)["decision"], "deny");
        assert_eq!(gate(Some(Role::Solo), question), json!({}));
    }
}
