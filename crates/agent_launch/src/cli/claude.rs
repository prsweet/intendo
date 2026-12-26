//! Claude Code.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};

use agent_hub_client::{Account, Limit, Model, Role, Spent, TOOL_SERVER};
use anyhow::{Context as _, Result};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{AgentCli, Recipe, ends_with_hint};
use crate::models::{Input, Offer, Question, percent};
use crate::shell::command_line;
use crate::spent::{Conversation, conversations_path, time_ms};
use crate::start::{
    branch_folders, environment, git_directories, hook_command, instructions, instructions_again,
    path_text, tool_names,
};
use crate::{Assignment, Hook, Start};

pub(super) const CLI: AgentCli = AgentCli {
    id: "claude",
    name: "Claude Code",
    program: "claude",
    chat_id: "claude-acp",
    reports_status: true,
    recipe: &Claude,
};

/// Longer than the hook itself waits for the user.
const HOOK_SECONDS: u64 = 600;

/// It cuts what a hook tells it after 10,000 characters.
const TOLD_BY_A_HOOK: usize = 9_500;

/// How many characters the list of skills may take in a plan. All of them stay in it
/// by name, but describing each one costs more than the task of a small step.
const SKILLS_LIST: &str = "3000";

/// Its tools that reach the user's other sessions, here or in the cloud.
const OTHER_SESSIONS: [&str; 5] = [
    "SendMessage",
    "ListAgents",
    "RemoteTrigger",
    "SendToProject",
    "SendToProjectContext",
];

/// Its tools that have no place in a step: publishing pages, waking itself up later,
/// and asking the user past the branch manager. Each request carries what they are,
/// and that of `Artifact` alone is longer than everything else in it.
const NOT_FOR_A_STEP: [&str; 6] = [
    "Artifact",
    "ArtifactComments",
    "ArtifactData",
    "AskUserQuestion",
    "CronCreate",
    "ScheduleWakeup",
];

#[derive(Debug)]
struct Claude;

impl Recipe for Claude {
    fn is_suited(&self, _role: Role) -> bool {
        true
    }

    // Some of its questions, such as "Teach auto mode about your environment?",
    // look like a finished turn from outside. Only the last lines count, so that
    // the same words higher up in an answer do not.
    fn shows_question(&self, screen: &str) -> bool {
        ends_with_hint(screen, &["esc to cancel"])
    }

    fn start(&self, assignment: &Assignment) -> Result<Start> {
        let role = assignment.role;
        let mut files = Vec::new();
        let mut words = vec![CLI.program.to_owned()];
        let mut push = |flag: &str, value: String| {
            words.push(flag.to_owned());
            words.push(value);
        };
        if let Some(model) = assignment.model {
            push("--model", model.to_owned());
        }
        if let Some(effort) = assignment.effort {
            push("--effort", effort.to_owned());
        }

        // No command rules for those who may not write: `git diff --output`
        // writes. The sandbox is what keeps reviewers and readers from it.
        match role {
            Some(role) if role.is_manager() => {
                push("--permission-mode", "dontAsk".to_owned());
                push("--tools", "Read,Grep,Glob".to_owned());
            }
            Some(role) if !role.may_change_files() => {
                push("--permission-mode", "dontAsk".to_owned());
                push("--tools", "Read,Grep,Glob,Bash".to_owned());
            }
            Some(Role::Writer) => push("--permission-mode", "auto".to_owned()),
            _ => {}
        }

        let tools = assignment.session.join("tools.json");
        let server = json!({
            "command": path_text(&assignment.tools.program)?,
            "args": [],
            "env": environment(assignment),
            // It hides the tools of a server until the model looks for them. Calls
            // to hand in work were wrong as often as one in eight because of that.
            "alwaysLoad": true,
        });
        push("--mcp-config", path_text(&tools)?);
        files.push((
            tools,
            json!({ "mcpServers": { TOOL_SERVER: server } }).to_string(),
        ));

        let mut settings = match role {
            Some(role) if role.is_manager() => json!({}),
            Some(role) if !role.may_change_files() => sandbox(assignment)?,
            _ => hooks(assignment)?,
        };
        let is_in_a_plan = role.is_some_and(Role::is_in_a_plan);
        if is_in_a_plan {
            settings["env"] = json!({ "SLASH_COMMAND_TOOL_CHAR_BUDGET": SKILLS_LIST });
        }
        let mut readable = Vec::new();
        if let Some(folders) = branch_folders(assignment) {
            readable.push(reading(&folders.join("**"))?);
        }
        // That of a worktree is in the project, so outside of what it may read.
        if let Some(git) = git_directories(assignment.folder).pop() {
            readable.push(reading(&git.join("**"))?);
        }

        let mut when_opened = vec![when_opened(&conversations_path(assignment.session))?];
        let instructions = instructions(assignment);
        if !instructions.is_empty() {
            let path = assignment.session.join("instructions.md");
            push("--append-system-prompt-file", path_text(&path)?);

            let again = assignment.session.join("instructions-again.md");
            when_opened.push(when_reopened(&again)?);
            files.push((again, told_again(&instructions, &path)));
            readable.push(reading(&path)?);
            files.push((path, instructions));
        }
        settings["hooks"]["SessionStart"] = json!(when_opened);
        if !readable.is_empty() {
            settings["permissions"] = json!({ "allow": readable });
        }
        let path = assignment.session.join("settings.json");
        push("--settings", path_text(&path)?);
        files.push((path, settings.to_string()));

        let allowed = tool_names(role)
            .map(|tool| format!("mcp__{TOOL_SERVER}__{tool}"))
            .collect::<Vec<_>>();
        push("--allowedTools", allowed.join(","));
        // Without it the user's own servers and connectors would be there, and a
        // way around the plan with them. They also fill up what it can remember.
        if is_in_a_plan {
            words.push("--strict-mcp-config".to_owned());
            // The browser tools are built in and not left out by that.
            words.push("--no-chrome".to_owned());
            let mut left_out = OTHER_SESSIONS.to_vec();
            if role == Some(Role::Writer) {
                left_out.extend(NOT_FOR_A_STEP);
            }
            words.extend(["--disallowedTools".to_owned(), left_out.join(",")]);
        }
        if let Some(message) = assignment.message {
            words.extend(["--".to_owned(), message.to_owned()]);
        }

        Ok(Start {
            line: command_line(words.iter().map(String::as_str)),
            files,
            has_message: assignment.message.is_some(),
        })
    }

    fn questions(&self) -> &'static [Question] {
        &[Question {
            // Nothing of the user's is loaded, and nothing is kept.
            arguments: &[
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--strict-mcp-config",
                "--no-session-persistence",
                "--setting-sources",
                "",
            ],
            input: Some(Input {
                text: concat!(
                    r#"{"type":"control_request","request_id":"models","request":{"subtype":"initialize"}}"#,
                    "\n",
                    r#"{"type":"control_request","request_id":"limits","request":{"subtype":"get_usage"}}"#,
                    "\n",
                ),
                is_last: |line| {
                    serde_json::from_str::<Value>(line)
                        .is_ok_and(|line| line["response"]["request_id"] == "limits")
                },
            }),
            read: read_offer,
        }]
    }

    fn spent(&self, conversations: &[Conversation], since_ms: u64) -> Result<Option<Spent>> {
        // One answer is written several times, also into a copy of the conversation.
        let mut answers = HashMap::new();
        for record in conversations.iter().filter_map(|it| it.record.as_deref()) {
            let record = where_it_is(record);
            read_answers(&record, since_ms, &mut answers)?;
            for subagent in subagents(&record) {
                read_answers(&subagent, since_ms, &mut answers)?;
            }
        }
        Ok(Some(answers.into_values().sum()))
    }

    fn read_hook(&self, role: Option<Role>, question: &str) -> Result<Hook> {
        if role.is_some_and(|role| !role.may_change_files()) {
            return Ok(Hook::Decided(decision(
                json!({ "behavior": "deny", "message": "Your role can't do that." }),
            )));
        }
        let question: Value = serde_json::from_str(question).context("it is not JSON")?;
        let tool = question["tool_name"]
            .as_str()
            .context("it names no tool")?
            .to_owned();
        let input = &question["tool_input"];
        let detail = ["command", "file_path", "url"]
            .into_iter()
            .find_map(|field| input[field].as_str())
            .map_or_else(|| input.to_string(), str::to_owned);
        Ok(Hook::AsksUser { tool, detail })
    }

    fn answer_hook(&self, allowed: Option<bool>) -> Result<String> {
        Ok(match allowed {
            Some(true) => decision(json!({ "behavior": "allow" })),
            Some(false) => decision(json!({ "behavior": "deny", "message": "The user said no." })),
            None => String::new(),
        })
    }
}

fn read_offer(output: &str, offer: &mut Offer) -> Result<()> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Listed {
        value: String,
        display_name: String,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        supported_effort_levels: Vec<String>,
    }
    let answers = output
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect::<Vec<_>>();
    let answer = |id: &str| {
        let mut answers = answers.iter().map(|line| &line["response"]);
        answers.find(|answer| answer["request_id"] == id)
    };
    let first = answer("models").context("it did not list its models")?;
    let first = &first["response"];
    let listed = Vec::<Listed>::deserialize(&first["models"]).context("reading its models")?;
    offer.models = listed
        .into_iter()
        // That is one of the others, and what it is without a choice.
        .filter(|model| model.value != "default")
        .map(|model| Model {
            efforts: model.supported_effort_levels,
            about: model.description,
            ..Model::new(model.value, model.display_name)
        })
        .collect();
    let plan = first["account"]["subscriptionType"].as_str();
    let limits = answer("limits").map(|answer| &answer["response"]["rate_limits"]);
    let limit = |field: &str, name: &str| {
        let limit = &limits?[field];
        Some(Limit {
            name: name.to_owned(),
            used_percent: percent(limit["utilization"].as_f64()?),
            resets_ms: limit["resets_at"].as_str().and_then(time_ms),
        })
    };
    let limits = [
        ("five_hour", "5 hours"),
        ("seven_day", "week"),
        ("seven_day_opus", "week of Opus"),
        ("seven_day_sonnet", "week of Sonnet"),
    ];
    let limits = limits
        .into_iter()
        .filter_map(|(field, name)| limit(field, name))
        .collect::<Vec<_>>();
    // Without a subscription there is neither.
    offer.account = (plan.is_some() || !limits.is_empty()).then(|| Account {
        plan: plan.map(str::to_owned),
        limits,
    });
    Ok(())
}

/// Claude names a record in the folder of the project that it runs in. One that was
/// begun in another project stays in the folder of that one.
fn where_it_is(record: &Path) -> Cow<'_, Path> {
    let elsewhere = || {
        let name = record.file_name()?;
        let projects = std::fs::read_dir(record.parent()?.parent()?).ok()?;
        projects
            .filter_map(|project| Some(project.ok()?.path().join(name)))
            .find(|path| path.exists())
    };
    match record.exists() {
        true => Cow::Borrowed(record),
        false => elsewhere().map_or(Cow::Borrowed(record), Cow::Owned),
    }
}

/// The records of the subagents of a conversation.
fn subagents(record: &Path) -> Vec<PathBuf> {
    let folder = record.with_extension("").join("subagents");
    let entries = std::fs::read_dir(folder).into_iter().flatten();
    entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "jsonl")
        })
        .collect()
}

fn read_answers(path: &Path, since_ms: u64, answers: &mut HashMap<String, Spent>) -> Result<()> {
    #[derive(Deserialize)]
    struct Line {
        timestamp: Option<String>,
        message: Option<Message>,
    }
    #[derive(Deserialize)]
    struct Message {
        id: Option<String>,
        usage: Option<Usage>,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Usage {
        input_tokens: u64,
        cache_creation_input_tokens: u64,
        cache_read_input_tokens: u64,
        output_tokens: u64,
    }
    let file = match std::fs::File::open(path) {
        // It is made with the first message.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        file => file.with_context(|| format!("opening {}", path.display()))?,
    };
    for line in BufReader::new(file).lines() {
        let line = line?;
        // Most lines are long and have none.
        if !line.contains("\"usage\"") {
            continue;
        }
        let Ok(line) = serde_json::from_str::<Line>(&line) else {
            continue;
        };
        let time = line.timestamp.as_deref().and_then(time_ms);
        if time.is_none_or(|time| time < since_ms) {
            continue;
        }
        if let Some(Message {
            id: Some(id),
            usage: Some(usage),
        }) = line.message
        {
            let spent = Spent {
                input: usage.input_tokens,
                kept: usage.cache_creation_input_tokens,
                again: usage.cache_read_input_tokens,
                output: usage.output_tokens,
            };
            answers.insert(id, spent);
        }
    }
    Ok(())
}

fn decision(decision: Value) -> String {
    json!({
        "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": decision }
    })
    .to_string()
}

// A rule to read allows Read, Grep and Glob there. `--add-dir` would also let
// whatever can edit do so. Two slashes begin a path from the root.
fn reading(path: &Path) -> Result<String> {
    Ok(format!("Read(/{})", path_text(path)?))
}

// It makes its instructions once for a conversation and keeps them when that is
// opened again, whatever it was started with. What this hook prints is told to the
// model. A conversation that is open elsewhere is copied, which it calls a fork.
fn when_reopened(told: &Path) -> Result<Value> {
    let command = command_line(["cat", &path_text(told)?]);
    Ok(json!({
        "matcher": "resume|fork",
        "hooks": [{ "type": "command", "command": command }],
    }))
}

// Its hooks are told which conversation it is and where it is kept. It prints
// nothing, as that would be told to the model.
fn when_opened(conversations: &Path) -> Result<Value> {
    let command = command_line(["sh", "-c", "cat >> \"$0\"", &path_text(conversations)?]);
    Ok(json!({ "hooks": [{ "type": "command", "command": command }] }))
}

fn told_again(instructions: &str, whole: &Path) -> String {
    let told = instructions_again(instructions);
    let Some((end, _)) = told.char_indices().nth(TOLD_BY_A_HOOK) else {
        return told;
    };
    let fitting = told.get(..end).unwrap_or_default();
    let fitting = fitting
        .rsplit_once('\n')
        .map_or(fitting, |(lines, _)| lines);
    format!(
        "{fitting}\n\nThis is not all of it. Read the rest in `{}` before you go on.\n",
        whole.display()
    )
}

fn hooks(assignment: &Assignment) -> Result<Value> {
    let hook = json!({
        "type": "command",
        "command": hook_command(assignment)?,
        "timeout": HOOK_SECONDS,
    });
    Ok(json!({ "hooks": { "PermissionRequest": [{ "matcher": "*", "hooks": [hook] }] } }))
}

fn sandbox(assignment: &Assignment) -> Result<Value> {
    let mut denied = vec![
        assignment.folder.to_owned(),
        assignment.project.to_owned(),
        assignment.session.to_owned(),
    ];
    // A worktree shares these with the project, and `git commit` writes there.
    denied.extend(git_directories(assignment.folder));
    denied.dedup();
    let denied = denied
        .iter()
        .map(|path| path_text(path))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "sandbox": {
            "enabled": true,
            "autoAllowBashIfSandboxed": true,
            "allowUnsandboxedCommands": false,
            "filesystem": { "denyWrite": denied },
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_trust_question_is_a_question() {
        let asks =
            " ❯ No, exit\n   Yes, I trust this folder\n\n enter to confirm · esc to cancel\n";
        assert!(CLI.shows_question(asks));
    }

    #[test]
    fn rules_too_long_for_a_hook_are_cut_at_a_line_and_say_where_the_rest_is() {
        let whole = Path::new("/session/instructions.md");
        let short = told_again("Plan, and never do the work.", whole);
        assert!(
            short.ends_with("\n\nPlan, and never do the work."),
            "{short}"
        );

        let long = told_again(&"Remember the ü.\n".repeat(1_000), whole);
        assert!(long.chars().count() < 10_000);
        let (rules, rest) = long.split_once("\n\nThis is not all of it.").unwrap();
        assert!(rules.ends_with("\nRemember the ü."), "{rules}");
        assert!(rest.contains("`/session/instructions.md`"), "{rest}");
    }

    #[test]
    fn an_open_question_is_told_from_the_same_words_further_up() {
        let asks =
            "Teach auto mode about your environment?\n  1. Yes\n  2. No\n\n Esc to cancel\n\n";
        assert!(CLI.shows_question(asks));
        let said = "Press esc to cancel it.\n1\n2\n3\n4\n> \n";
        assert!(!CLI.shows_question(said));
    }
}
