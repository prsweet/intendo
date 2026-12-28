//! Claude Code.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};

use agent_hub_client::{
    Account, Limit, Model, ReportTurn, Role, Spent, TOOL_SERVER, TurnEvent, TurnId,
};
use anyhow::{Context as _, Result};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{AgentCli, Guard, Recipe, ends_with_hint};
use crate::models::{Input, Offer, Question, percent};
use crate::shell::command_line;
use crate::spent::{Conversation, Size, conversations_path, time_ms};
use crate::start::{
    branch_folders, environment, git_directories, hook_command, instructions, path_text, real,
    rules_path, tool_names,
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

/// They say what a manager answers, while it writes. It waits for each of them.
const TURN_HOOKS: [&str; 5] = [
    "UserPromptSubmit",
    "MessageDisplay",
    "Stop",
    "StopFailure",
    "Interrupt",
];
const TURN_HOOK_SECONDS: u64 = 5;

/// How many characters the list of skills may take in a plan. All of them stay in it
/// by name, but describing each one costs more than the task of a small step.
const SKILLS_LIST: &str = "3000";

const TO_READ: &str = "Read,Grep,Glob";
const TO_READ_AND_RUN: &str = "Read,Grep,Glob,Bash";
/// Each request carries what these are, and an update adds others: for publishing
/// pages, for helpers that nobody sees in the plan, for asking the user past the branch
/// manager. So they are named, and not those to leave out. `ToolSearch` keeps the rare
/// ones out of the request until they are needed. Bash finds and searches.
const TO_WORK: &str = "Bash,Read,Edit,Write,ToolSearch,NotebookEdit,WebFetch,WebSearch,Monitor,\
                       TaskStop,Skill";

/// These don't count as built in, so they are there in spite of such a list: what reaches
/// the user's other sessions, here or in the cloud, and what draws charts in a chat.
const NOT_IN_A_PLAN: [&str; 6] = [
    "SendMessage",
    "ListAgents",
    "RemoteTrigger",
    "SendToProject",
    "SendToProjectContext",
    "mcp__easel",
];

#[derive(Debug)]
struct Claude;

impl Recipe for Claude {
    fn guard(&self) -> Guard {
        Guard::ItsCli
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
        // writes. The sandbox is what keeps readers from it.
        match role {
            Some(role) if role.is_manager() => {
                push("--permission-mode", "dontAsk".to_owned());
                push("--tools", TO_READ.to_owned());
            }
            Some(role) if !role.may_change_files() => {
                push("--permission-mode", "dontAsk".to_owned());
                push("--tools", TO_READ_AND_RUN.to_owned());
            }
            Some(role) if role.is_in_a_plan() => {
                push("--permission-mode", "auto".to_owned());
                push("--tools", TO_WORK.to_owned());
            }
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
        if assignment.hands_over {
            let hook = hook(assignment, TURN_HOOK_SECONDS)?;
            for event in TURN_HOOKS {
                settings["hooks"][event] = json!([{ "hooks": [hook] }]);
            }
        }
        let is_in_a_plan = role.is_some_and(Role::is_in_a_plan);
        if is_in_a_plan {
            settings["env"] = json!({ "SLASH_COMMAND_TOOL_CHAR_BUDGET": SKILLS_LIST });
            // Those of the user and of the project are left, and have the space.
            settings["disableBundledSkills"] = json!(true);
        }
        if role.is_some_and(Role::has_its_own_folder) {
            // Its own memory is one for each folder, and this folder is new and gone
            // again soon. The path of it also kept agents from sharing what is cached of
            // their beginning: 4,000 tokens for each.
            settings["autoMemoryEnabled"] = json!(false);
            // It would ask a model that nobody has put into the plan.
            settings["advisorModel"] = json!("");
        }
        let mut readable = Vec::new();
        if let Some(folders) = branch_folders(assignment) {
            readable.push(reading(&folders.join("**"))?);
        }
        // That of a worktree is in the project, so outside of what it may read.
        if let Some(git) = git_directories(assignment.folder).pop() {
            readable.push(reading(&git.join("**"))?);
        }

        if !instructions(assignment).is_empty() {
            let rules = path_text(&rules_path(assignment.session))?;
            push("--append-system-prompt-file", rules);
        }
        let opened = when_opened(&conversations_path(assignment.session))?;
        settings["hooks"]["SessionStart"] = json!([opened]);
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
            words.extend(["--disallowedTools".to_owned(), NOT_IN_A_PLAN.join(",")]);
        }
        if let Some(conversation) = assignment.goes_on_with {
            words.extend(["--resume".to_owned(), conversation.to_owned()]);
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

    fn size(&self, conversation: &Conversation) -> Result<Option<Size>> {
        let Some(record) = conversation.record.as_deref() else {
            return Ok(None);
        };
        last_context(&where_it_is(record))
    }

    // It only finds those that it had in the same folder.
    fn has_kept(&self, conversation: &str, folder: &Path) -> bool {
        let Some(home) = std::env::home_dir() else {
            return false;
        };
        let folder = real(folder);
        let name = folder.to_string_lossy();
        let name = name.replace(|it: char| !it.is_ascii_alphanumeric(), "-");
        let kept = home.join(".claude/projects").join(name);
        kept.join(format!("{conversation}.jsonl")).exists()
    }

    fn read_hook(&self, role: Option<Role>, question: &str) -> Result<Hook> {
        let question: Value = serde_json::from_str(question).context("it is not JSON")?;
        let event = question["hook_event_name"].as_str();
        if event.is_some_and(|event| TURN_HOOKS.contains(&event)) {
            return Ok(turn(question)?.map_or_else(Hook::nothing, Hook::Turn));
        }
        if role.is_some_and(|role| !role.may_change_files()) {
            return Ok(Hook::Decided(decision(
                json!({ "behavior": "deny", "message": "Your role can't do that." }),
            )));
        }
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

    fn reports_turns(&self) -> bool {
        true
    }
}

/// It puts what is long into tags, as pasted, and everything that Intendo types is pasted.
fn without_tags(prompt: &str) -> &str {
    let inside = || {
        let (_, inside) = prompt
            .trim()
            .strip_prefix("<pasted_content ")?
            .split_once('>')?;
        let (inside, end) = inside.rsplit_once("</pasted_content")?;
        (!end.contains('\n')).then_some(inside)
    };
    inside().unwrap_or(prompt)
}

fn turn(said: Value) -> Result<Option<ReportTurn>> {
    #[derive(Deserialize)]
    #[serde(tag = "hook_event_name")]
    enum Said {
        UserPromptSubmit {
            prompt: String,
        },
        MessageDisplay {
            message_id: String,
            index: u64,
            delta: String,
        },
        Stop {
            last_assistant_message: Option<String>,
        },
        // Its message is what went wrong. That stands in the terminal, and the user is told
        // by how the agent stands.
        StopFailure {},
        Interrupt {},
    }
    // What a helper says is for the one who started it.
    if said.get("agent_id").is_some_and(|id| !id.is_null()) {
        return Ok(None);
    }
    let Some(turn) = said["prompt_id"].as_str() else {
        return Ok(None);
    };
    let turn = TurnId(turn.to_owned());
    let said = serde_json::from_value(said).context("it says something else than before")?;
    let event = match said {
        Said::UserPromptSubmit { prompt } => TurnEvent::Began {
            prompt: without_tags(&prompt).to_owned(),
        },
        Said::MessageDisplay {
            message_id,
            index,
            delta,
        } => TurnEvent::Writing {
            message: message_id,
            piece: index,
            text: delta,
        },
        Said::Stop {
            last_assistant_message,
        } => TurnEvent::Ended {
            prompt: None,
            said: last_assistant_message,
        },
        Said::StopFailure {} => TurnEvent::Ended {
            prompt: None,
            said: None,
        },
        Said::Interrupt {} => TurnEvent::Stopped,
    };
    Ok(Some(ReportTurn { turn, event }))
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
    let limit = |field: &str, name: &str, only_model: Option<&str>| {
        let limit = &limits?[field];
        Some(Limit {
            name: name.to_owned(),
            used_percent: percent(limit["utilization"].as_f64()?),
            resets_ms: limit["resets_at"].as_str().and_then(time_ms),
            only_models: only_model.map(str::to_owned).into_iter().collect(),
        })
    };
    let limits = [
        ("five_hour", "5 hours", None),
        ("seven_day", "week", None),
        ("seven_day_opus", "week of Opus", Some("opus")),
        ("seven_day_sonnet", "week of Sonnet", Some("sonnet")),
    ];
    let limits = limits
        .into_iter()
        .filter_map(|(field, name, only_model)| limit(field, name, only_model))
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

/// All that the last answer read and said, which is what the next one begins with.
fn last_context(record: &Path) -> Result<Option<Size>> {
    let mut last = None;
    each_answer(record, |_, _, spent| last = Some(spent))?;
    Ok(last.map(|last| Size {
        tokens: last.input + last.kept + last.again + last.output,
        window: None,
    }))
}

fn read_answers(path: &Path, since_ms: u64, answers: &mut HashMap<String, Spent>) -> Result<()> {
    each_answer(path, |id, time, spent| {
        if time >= since_ms {
            answers.insert(id, spent);
        }
    })
}

/// With the id of each answer, when it was written and what it used.
fn each_answer(path: &Path, mut found: impl FnMut(String, u64, Spent)) -> Result<()> {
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
        if let Some(Message {
            id: Some(id),
            usage: Some(usage),
        }) = line.message
            && let Some(time) = time
        {
            let spent = Spent {
                input: usage.input_tokens,
                kept: usage.cache_creation_input_tokens,
                again: usage.cache_read_input_tokens,
                output: usage.output_tokens,
            };
            found(id, time, spent);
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

// Its hooks are told which conversation it is and where it is kept. It prints
// nothing, as that would be told to the model.
fn when_opened(conversations: &Path) -> Result<Value> {
    let command = command_line(["sh", "-c", "cat >> \"$0\"", &path_text(conversations)?]);
    Ok(json!({ "hooks": [{ "type": "command", "command": command }] }))
}

fn hook(assignment: &Assignment, seconds: u64) -> Result<Value> {
    Ok(json!({
        "type": "command",
        "command": hook_command(assignment)?,
        "timeout": seconds,
    }))
}

fn hooks(assignment: &Assignment) -> Result<Value> {
    let hook = hook(assignment, HOOK_SECONDS)?;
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
    fn an_open_question_is_told_from_the_same_words_further_up() {
        let asks =
            "Teach auto mode about your environment?\n  1. Yes\n  2. No\n\n Esc to cancel\n\n";
        assert!(CLI.shows_question(asks));
        let said = "Press esc to cancel it.\n1\n2\n3\n4\n> \n";
        assert!(!CLI.shows_question(said));
    }

    // Shortened from what version 2.1.352 sent.
    #[test]
    fn what_it_says_about_a_turn_is_understood() {
        let read = |said: Value| {
            let role = Some(Role::ProjectManager);
            Claude.read_hook(role, &said.to_string()).unwrap()
        };
        let turn = |event| {
            let turn = TurnId("p1".into());
            Hook::Turn(ReportTurn { turn, event })
        };
        assert_eq!(
            read(json!({
                "hook_event_name": "MessageDisplay", "session_id": "s1", "prompt_id": "p1",
                "turn_id": "t1", "message_id": "m1", "index": 0, "final": false,
                "delta": "A cart is a list.\n\n",
            })),
            turn(TurnEvent::Writing {
                message: "m1".into(),
                piece: 0,
                text: "A cart is a list.\n\n".into(),
            })
        );
        let long = "\n\n<pasted_content id=\"e4cd\">\nIs a > b?\nSay why.\n</pasted_content id=\"e4cd\">\n";
        assert_eq!(
            read(json!({"hook_event_name": "UserPromptSubmit", "prompt_id": "p1", "prompt": long})),
            turn(TurnEvent::Began {
                prompt: "\nIs a > b?\nSay why.\n".into(),
            })
        );
        assert_eq!(
            read(json!({
                "hook_event_name": "Stop", "prompt_id": "p1", "stop_hook_active": false,
                "last_assistant_message": "A cart is a list.",
            })),
            turn(TurnEvent::Ended {
                prompt: None,
                said: Some("A cart is a list.".into()),
            })
        );
        assert_eq!(
            read(json!({"hook_event_name": "Interrupt", "prompt_id": "p1", "via": "esc"})),
            turn(TurnEvent::Stopped)
        );
        let of_a_helper = json!({
            "hook_event_name": "Stop", "prompt_id": "p1", "agent_id": "a1",
            "last_assistant_message": "I looked.",
        });
        assert_eq!(read(of_a_helper), Hook::nothing());
        let asks = json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash"});
        assert!(matches!(read(asks), Hook::Decided(answer) if answer.contains("deny")));
    }
}
