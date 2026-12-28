//! Codex.

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};

use agent_hub_client::{
    Account, Limit, Model, ReportTurn, Role, SESSION_VARIABLE, Spent, TOOL_SERVER, TurnEvent,
    TurnId,
};
use anyhow::{Context as _, Result, bail};
use serde::Deserialize;
use serde_json::Value;
use util::command::new_command;

use super::{AgentCli, Guard, Recipe, ends_with_hint};
use crate::models::{Input, Offer, Question, percent, span_in_words};
use crate::shell::command_line;
use crate::spent::{Conversation, Size, time_ms};
use crate::start::{environment, hook_words, instructions, path_text, tool_names};
use crate::{Assignment, Hook, Start};

pub(super) const CLI: AgentCli = AgentCli {
    id: "codex",
    name: "Codex",
    program: "codex",
    chat_id: "codex-acp",
    reports_status: true,
    recipe: &Codex,
};

#[derive(Debug)]
struct Codex;

impl Recipe for Codex {
    fn guard(&self) -> Guard {
        Guard::ItsCli
    }

    // Its trust screen, its offer to update and popups such as the yearly recap
    // take what is typed, while the status that Codex reports is not `blocked`.
    // Enter accepts the trust question and would run the update.
    fn shows_question(&self, screen: &str) -> bool {
        ends_with_hint(screen, &["enter continue", "esc dismiss"])
    }

    fn start(&self, assignment: &Assignment) -> Result<Start> {
        let others = match assignment.role {
            Some(role) if role.is_in_a_plan() => configured_servers(assignment)?,
            _ => Vec::new(),
        };
        line(assignment, &others)
    }

    fn questions(&self) -> &'static [Question] {
        &[Question {
            arguments: &["app-server"],
            input: Some(Input {
                text: concat!(
                    r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"intendo","version":"1"},"capabilities":{}}}"#,
                    "\n",
                    r#"{"method":"initialized"}"#,
                    "\n",
                    r#"{"id":2,"method":"model/list","params":{}}"#,
                    "\n",
                    r#"{"id":3,"method":"account/rateLimits/read"}"#,
                    "\n",
                ),
                is_last: |line| {
                    serde_json::from_str::<Value>(line).is_ok_and(|line| line["id"] == 3)
                },
            }),
            read: read_offer,
        }]
    }

    fn spent(&self, conversations: &[Conversation], since_ms: u64) -> Result<Option<Spent>> {
        let Some(home) = home() else {
            return Ok(None);
        };
        let records = records(&home.join("sessions"));
        let mut all = Spent::default();
        for conversation in conversations {
            if let Some(path) = record_of(&records, &conversation.id) {
                all += read_record(path, since_ms)?.0;
            }
        }
        Ok(Some(all))
    }

    fn size(&self, conversation: &Conversation) -> Result<Option<Size>> {
        let Some(home) = home() else {
            return Ok(None);
        };
        let records = records(&home.join("sessions"));
        match record_of(&records, &conversation.id) {
            Some(path) => Ok(read_record(path, 0)?.1),
            None => Ok(None),
        }
    }

    fn has_kept(&self, conversation: &str, _folder: &Path) -> bool {
        let records = home().map(|home| records(&home.join("sessions")));
        records.is_some_and(|records| record_of(&records, conversation).is_some())
    }

    fn read_hook(&self, _role: Option<Role>, said: &str) -> Result<Hook> {
        let Some((conversation, turn)) = turn(said)? else {
            return Ok(Hook::nothing());
        };
        // It has another conversation write a title for this one, and reports that too. Only
        // those that somebody can go on with are kept.
        match self.has_kept(&conversation, Path::new("")) {
            true => Ok(Hook::Turn(turn)),
            false => Ok(Hook::nothing()),
        }
    }

    fn reports_turns(&self) -> bool {
        true
    }
}

/// And of which conversation it is. It says nothing before the end, and nothing at all if the
/// user stops it.
fn turn(said: &str) -> Result<Option<(String, ReportTurn)>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "kebab-case")]
    struct Said {
        r#type: String,
        thread_id: String,
        turn_id: String,
        #[serde(default)]
        input_messages: Vec<String>,
        last_assistant_message: Option<String>,
    }
    let said = serde_json::from_str::<Said>(said).context("it says something else than before")?;
    if said.r#type != "agent-turn-complete" {
        return Ok(None);
    }
    let event = TurnEvent::Ended {
        prompt: Some(said.input_messages.join("\n")),
        said: said.last_assistant_message,
    };
    let turn = TurnId(said.turn_id);
    Ok(Some((said.thread_id, ReportTurn { turn, event })))
}

/// `others` are the tool servers of the user, which nobody in a plan gets: one of
/// them could write for a role that may not, and all of them take room.
pub(crate) fn line(assignment: &Assignment, others: &[String]) -> Result<Start> {
    let role = assignment.role;
    let mut words = vec![CLI.program.to_owned()];
    if assignment.goes_on_with.is_some() {
        words.push("resume".to_owned());
    }
    if let Some(model) = assignment.model {
        words.extend(["--model".to_owned(), model.to_owned()]);
    }

    match role {
        Some(Role::Solo) | None => {}
        Some(role) if role.may_change_files() => {
            words.extend(["--sandbox", "workspace-write"].map(str::to_owned));
        }
        Some(_) => {
            words.extend(
                ["--sandbox", "read-only", "--ask-for-approval", "never"].map(str::to_owned),
            );
        }
    }
    let is_in_a_plan = role.is_some_and(Role::is_in_a_plan);
    if is_in_a_plan {
        // The hooks are the user's too. One could answer what an agent asks, and one that
        // fails is shown after every call.
        for own in ["apps", "plugins", "hooks"] {
            words.extend(["--disable", own].map(str::to_owned));
        }
    }

    let mut set = |setting: String| words.extend(["--config".to_owned(), setting]);
    if let Some(effort) = assignment.effort {
        set(format!("model_reasoning_effort={}", text(effort)?));
    }
    // Its question whether to update would stand before the first message.
    set("check_for_update_on_startup=false".to_owned());
    if assignment.hands_over {
        let words = hook_words(assignment)?;
        let words = words.iter().map(|word| text(word));
        let words = words.collect::<Result<Vec<_>>>()?;
        set(format!("notify=[{}]", words.join(",")));
    }
    if is_in_a_plan {
        // Nobody would see its helpers in the plan, and they would come on top of those
        // who may work at once.
        set("agents.enabled=false".to_owned());
    }
    // Its sandboxes read everything, so a manager needs no more than to know
    // where the folders are.
    let instructions = instructions(assignment);
    let mut environment = environment(assignment);
    environment.insert(SESSION_VARIABLE.to_owned(), path_text(assignment.session)?);
    if !instructions.is_empty() {
        set(format!("developer_instructions={}", text(&instructions)?));
    }
    set(format!(
        "mcp_servers={}",
        servers(assignment, &environment, others)?
    ));
    if assignment.goes_on_with.is_some() || assignment.message.is_some() {
        words.push("--".to_owned());
        words.extend(assignment.goes_on_with.map(str::to_owned));
        words.extend(assignment.message.map(str::to_owned));
    }

    Ok(Start {
        line: command_line(words.iter().map(String::as_str)),
        files: Vec::new(),
        has_message: assignment.message.is_some(),
    })
}

// One table for all servers: a second `mcp_servers` setting would replace it.
fn servers(
    assignment: &Assignment,
    environment: &BTreeMap<String, String>,
    others: &[String],
) -> Result<String> {
    let environment = environment
        .iter()
        .map(|(name, value)| Ok(format!("{}={}", text(name)?, text(value)?)))
        .collect::<Result<Vec<_>>>()?;
    let tools = tool_names(assignment.role)
        .map(text)
        .collect::<Result<Vec<_>>>()?;
    let mut servers = BTreeMap::new();
    servers.insert(
        TOOL_SERVER.to_owned(),
        format!(
            "{{command={},env={{{}}},env_vars=[\"HC_TERMINAL_ID\",\"HC_TERMINAL_SOCKET\"],\
             default_tools_approval_mode=\"approve\",enabled_tools=[{}],\
             omit_tools_from=[\"code_mode\"]}}",
            text(&path_text(&assignment.tools.program)?)?,
            environment.join(","),
            tools.join(","),
        ),
    );
    for name in others.iter().filter(|name| *name != TOOL_SERVER) {
        servers.insert(name.clone(), "{enabled=false}".to_owned());
    }
    // Codex's own server, which starts threads and sends them messages. This
    // takes those tools away. Listing, reading, waiting for, naming and
    // archiving threads stay: no setting removes them, and none of them changes
    // a file or starts an agent.
    if assignment.role.is_some_and(Role::is_in_a_plan) {
        servers.insert(
            "codex_tui".to_owned(),
            "{command=\"none\",enabled=false}".to_owned(),
        );
    }
    let entries = servers
        .iter()
        .map(|(name, value)| Ok(format!("{}={value}", text(name)?)))
        .collect::<Result<Vec<_>>>()?;
    Ok(format!("{{{}}}", entries.join(",")))
}

/// A TOML string. JSON writes them the same way.
fn text(value: &str) -> Result<String> {
    serde_json::to_string(value).context("writing a setting")
}

fn configured_servers(assignment: &Assignment) -> Result<Vec<String>> {
    #[derive(Deserialize)]
    struct Server {
        name: String,
    }
    let output = smol::block_on(crate::cli_output(
        new_command(CLI.program)
            .args([
                "mcp",
                "list",
                "--json",
                "--disable",
                "plugins",
                "--disable",
                "apps",
            ])
            .current_dir(assignment.folder),
        crate::CLI_TIMEOUT,
    ))
    .context("asking which tool servers are set up")?;
    if !output.status.success() {
        bail!(
            "it did not list its tool servers: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let servers: Vec<Server> =
        serde_json::from_slice(&output.stdout).context("reading the list of tool servers")?;
    Ok(servers.into_iter().map(|server| server.name).collect())
}

fn read_offer(output: &str, offer: &mut Offer) -> Result<()> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Listed {
        id: String,
        display_name: String,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        hidden: bool,
        #[serde(default)]
        supported_reasoning_efforts: Vec<Effort>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Effort {
        reasoning_effort: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Limits {
        primary: Option<Window>,
        secondary: Option<Window>,
        plan_type: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Window {
        used_percent: f64,
        window_duration_mins: Option<u64>,
        resets_at: Option<u64>,
    }
    let answers = output
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect::<Vec<_>>();
    let answer = |id: u64| answers.iter().find(|line| line["id"] == id);
    let list = answer(2).context("it did not list its models")?;
    let list = Vec::<Listed>::deserialize(&list["result"]["data"]).context("reading its models")?;
    offer.models = list
        .into_iter()
        .filter(|model| !model.hidden)
        .map(|model| Model {
            efforts: model
                .supported_reasoning_efforts
                .into_iter()
                .map(|effort| effort.reasoning_effort)
                .collect(),
            about: model.description,
            ..Model::new(model.id, model.display_name)
        })
        .collect();
    // With an API key there are no limits.
    let limits = answer(3).map(|answer| &answer["result"]["rateLimits"]);
    offer.account = limits
        .and_then(|limits| Limits::deserialize(limits).ok())
        .map(|limits| Account {
            plan: limits.plan_type.map(|plan| format!("Codex {plan}")),
            limits: [limits.primary, limits.secondary]
                .into_iter()
                .flatten()
                .map(|window| Limit {
                    name: window
                        .window_duration_mins
                        .map_or_else(|| "limit".into(), span_in_words),
                    used_percent: percent(window.used_percent),
                    resets_ms: window.resets_at.map(|seconds| seconds * 1_000),
                    only_models: Vec::new(),
                })
                .collect(),
        });
    Ok(())
}

fn home() -> Option<PathBuf> {
    match std::env::var_os("CODEX_HOME") {
        Some(home) => Some(home.into()),
        None => Some(std::env::home_dir()?.join(".codex")),
    }
}

/// The records of all conversations, which are in a folder for each day.
fn records(sessions: &Path) -> Vec<PathBuf> {
    let mut folders = vec![sessions.to_owned()];
    let mut found = Vec::new();
    while let Some(folder) = folders.pop() {
        let entries = std::fs::read_dir(folder).into_iter().flatten();
        for entry in entries.filter_map(Result::ok) {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(entry.path()),
                Ok(_) => found.push(entry.path()),
                Err(_) => {}
            }
        }
    }
    found
}

fn record_of<'a>(records: &'a [PathBuf], conversation: &str) -> Option<&'a PathBuf> {
    let end = format!("-{conversation}.jsonl");
    let mut records = records.iter();
    records.find(|path| path.to_string_lossy().ends_with(&end))
}

/// What a conversation used since then, and how large it is by now. Codex writes how much
/// it used in all, so what was before is taken off.
fn read_record(path: &Path, since_ms: u64) -> Result<(Spent, Option<Size>)> {
    #[derive(Deserialize)]
    struct Line {
        timestamp: Option<String>,
        payload: Payload,
    }
    #[derive(Deserialize)]
    struct Payload {
        info: Option<Info>,
    }
    #[derive(Deserialize)]
    struct Info {
        total_token_usage: Usage,
        last_token_usage: Option<Usage>,
        model_context_window: Option<u64>,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Usage {
        input_tokens: u64,
        cached_input_tokens: u64,
        cache_write_input_tokens: u64,
        output_tokens: u64,
    }
    let file = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let (mut before, mut all) = (Usage::default(), Usage::default());
    let mut size = None;
    for line in BufReader::new(file).lines() {
        let line = line?;
        if !line.contains("\"token_count\"") {
            continue;
        }
        let Ok(Line {
            timestamp,
            payload: Payload { info: Some(info) },
        }) = serde_json::from_str::<Line>(&line)
        else {
            continue;
        };
        if let Some(last) = info.last_token_usage {
            size = Some(Size {
                tokens: last.input_tokens + last.output_tokens,
                window: info.model_context_window,
            });
        }
        let time = timestamp.as_deref().and_then(time_ms);
        if time.is_none_or(|time| time < since_ms) {
            before = info.total_token_usage;
        } else {
            all = info.total_token_usage;
        }
    }
    let since = |of: fn(&Usage) -> u64| of(&all).saturating_sub(of(&before));
    let (again, kept) = (
        since(|it| it.cached_input_tokens),
        since(|it| it.cache_write_input_tokens),
    );
    let spent = Spent {
        // All of what it read, also what it read again.
        input: since(|it| it.input_tokens).saturating_sub(again + kept),
        kept,
        again,
        output: since(|it| it.output_tokens),
    };
    Ok((spent, size))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn its_record_says_what_was_used_since_a_time_and_how_large_the_conversation_is() {
        let folder = tempfile::tempdir().expect("a folder");
        let record = folder.path().join("rollout-1-chat.jsonl");
        let line = |hour: u32, input: u64, again: u64, output: u64, last: u64| {
            let all = json!({
                "input_tokens": input, "cached_input_tokens": again, "output_tokens": output,
            });
            let info = json!({
                "total_token_usage": all,
                "last_token_usage": { "input_tokens": last, "output_tokens": 40 },
                "model_context_window": 258_400,
            });
            let line = json!({
                "timestamp": format!("2026-12-27T0{hour}:00:00.000Z"),
                "payload": { "type": "token_count", "info": info },
            });
            format!("{line}\n")
        };
        let lines = line(1, 1_000, 600, 50, 1_000) + &line(3, 3_000, 2_100, 90, 2_000);
        std::fs::write(&record, lines).expect("the record");
        let since_ms = time_ms("2026-12-27T02:00:00Z").expect("a time");
        let (spent, size) = read_record(&record, since_ms).expect("it is read");
        let expected = Spent {
            input: 500,
            kept: 0,
            again: 1_500,
            output: 40,
        };
        assert_eq!(spent, expected);
        let expected = Size {
            tokens: 2_040,
            window: Some(258_400),
        };
        assert_eq!(size, Some(expected));
    }

    // Shortened from what version 0.180.0 sent.
    #[test]
    fn what_it_says_at_the_end_of_a_turn_is_understood() {
        let said = json!({
            "type": "agent-turn-complete", "thread-id": "c1", "turn-id": "t1", "cwd": "/p",
            "client": "codex-tui", "input-messages": ["What does total do?"],
            "last-assistant-message": "It adds up the prices.",
        });
        let turn = turn(&said.to_string()).expect("it is read");
        let expected = ReportTurn {
            turn: TurnId("t1".into()),
            event: TurnEvent::Ended {
                prompt: Some("What does total do?".into()),
                said: Some("It adds up the prices.".into()),
            },
        };
        assert_eq!(turn, Some(("c1".to_owned(), expected)));
    }

    const COMPOSER: &str =
        "› Ask Codex to do anything\n\n  GPT-6-Luna low\n  ← for agents · ? for shortcuts\n";

    #[test]
    fn its_questions_are_told_from_its_composer() {
        let trust = "  Trust this folder? Codex can read, edit, and run files here. Your trust decision will be saved.\n\n› 1. Trust and continue\n  2. Back to Agent Command Center\n\n  enter continue · esc back · ⌃c quit\n";
        let update = "  Update available · 0.179.0 → 0.180.0\n\n› 1. Update now (runs `brew upgrade --cask codex`)\n  2. Skip\n  3. Skip until next version\n\n  enter continue · esc skip\n";
        let recap = "  Your 2026 Codex Recap\n› Watch now\n  Don’t ask again for 2026\n\n  ↑↓ choose · enter select · esc dismiss · type to continue\n\n";
        assert!(CLI.shows_question(trust));
        assert!(CLI.shows_question(update));
        assert!(CLI.shows_question(&format!("{recap}{COMPOSER}")));
        assert!(!CLI.shows_question(COMPOSER));
    }
}
