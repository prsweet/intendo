//! OpenCode. All that a start needs goes into one variable, which it reads after the
//! settings of the user and of the project.

use std::path::Path;

use agent_hub_client::{Model, Role, Spent, TOOL_SERVER};
use anyhow::{Context as _, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use util::command::new_command;

use super::{AgentCli, Guard, Recipe};
use crate::models::{Offer, Question};
use crate::shell::command_line;
use crate::spent::{Conversation, Size, conversations_path, entry};
use crate::start::{environment, instructions, path_text, rules_path};
use crate::{Assignment, Start};

pub(super) const CLI: AgentCli = AgentCli {
    id: "opencode",
    name: "OpenCode",
    program: "opencode",
    chat_id: "opencode",
    reports_status: true,
    recipe: &OpenCode,
};

const SETTINGS_VARIABLE: &str = "OPENCODE_CONFIG_CONTENT";

/// What it calls the things that whoever plans may do.
const TO_READ: [&str; 5] = ["read", "grep", "glob", "list", "external_directory"];
/// And what everybody who works may do too.
const TO_WORK: [&str; 6] = [
    "edit",
    "shell",
    "webfetch",
    "websearch",
    "todowrite",
    "skill",
];

#[derive(Debug)]
struct OpenCode;

// The title of a dialog ends in the key to dismiss it. The hint about
// interrupting a turn continues after the key. The sidebar can stand beside both.
fn dialog_title(line: &str) -> Option<&str> {
    let (title, after) = line.rsplit_once("  esc")?;
    (after.trim_end().is_empty() || after.starts_with("  ")).then(|| title.trim_end())
}

fn shows_limit(screen: &str) -> bool {
    if let Some(title) = screen.lines().rev().find_map(dialog_title) {
        return title.ends_with("Free limit reached");
    }
    // With "don't show again" only the notice above the composer remains.
    // The same notice further up can belong to a previous turn.
    let bottom = screen
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(10);
    let mut lines = bottom.skip_while(|line| !line.contains("Switch model → /models"));
    lines.next().is_some()
        && lines.take(2).any(|line| {
            line.trim_start()
                .starts_with("You've used today's free messages.")
        })
}

impl Recipe for OpenCode {
    fn guard(&self) -> Guard {
        Guard::Lock
    }

    fn limit_notice(&self) -> Option<fn(&str) -> bool> {
        Some(shows_limit)
    }

    fn shows_question(&self, screen: &str) -> bool {
        screen.lines().any(|line| dialog_title(line).is_some())
    }

    fn start(&self, assignment: &Assignment) -> Result<Start> {
        let role = assignment.role;
        let mut settings = json!({
            "mcp": { "servers": { TOOL_SERVER: {
                "type": "local",
                "command": [path_text(&assignment.tools.program)?],
                "environment": environment(assignment),
                // It would show the tools of a server only to code that a model writes.
                "codemode": false,
            } } },
        });
        if !instructions(assignment).is_empty() {
            let rules = path_text(&rules_path(assignment.session))?;
            settings["instructions"] = json!([rules]);
        }
        if let Some(model) = assignment.model {
            settings["model"] = chosen_model(model, assignment.effort)?;
        }
        if let Some(role) = role.filter(|role| role.is_in_a_plan()) {
            settings["permissions"] = permissions(role);
            settings["share"] = json!("disabled");
        }

        // As long as its own are.
        let conversation = match assignment.goes_on_with {
            Some(conversation) => conversation.to_owned(),
            None => {
                let id = assignment.conversation.get(..26);
                format!("ses_{}", id.context("the id of its conversation")?)
            }
        };
        let variable = format!("{SETTINGS_VARIABLE}={settings}");
        // One server runs for all of its windows otherwise, outside of the lock and
        // without what this start says.
        let mut words = vec!["env", &variable, CLI.program, "--standalone"];
        words.extend(["--session", &conversation]);
        if role.is_some_and(Role::is_in_a_plan) {
            // What is not denied is allowed: nobody sits there to be asked.
            words.push("--auto");
        }
        if let Some(message) = assignment.message {
            words.extend(["--prompt", message]);
        }
        Ok(Start {
            line: command_line(words),
            files: vec![(
                conversations_path(assignment.session),
                entry(&conversation)?,
            )],
            has_message: assignment.message.is_some(),
        })
    }

    fn questions(&self) -> &'static [Question] {
        &[Question {
            arguments: &["models", "--standalone"],
            input: None,
            read: read_models,
        }]
    }

    fn spent(&self, conversations: &[Conversation], since_ms: u64) -> Result<Option<Spent>> {
        let mut all = Spent::default();
        for conversation in conversations {
            let mut page = answers(&conversation.id, None)?;
            loop {
                let (spent, is_last) = spent_in(&page, since_ms);
                all += spent;
                let next = page.cursor.next.filter(|_| !is_last);
                let Some(next) = next else {
                    break;
                };
                page = answers(&conversation.id, Some(&next))?;
            }
        }
        Ok(Some(all))
    }

    fn size(&self, conversation: &Conversation) -> Result<Option<Size>> {
        let page = answers(&conversation.id, None)?;
        let last = page.data.iter().find_map(|answer| answer.tokens.as_ref());
        Ok(last.map(|it| Size {
            tokens: it.input + it.cache.read + it.cache.write + it.output,
            window: None,
        }))
    }

    fn has_kept(&self, conversation: &str, _folder: &Path) -> bool {
        answers(conversation, None)
            .inspect_err(|error| log::warn!("checking whether OpenCode can resume: {error:#}"))
            .is_ok_and(|page| !page.data.is_empty())
    }
}

/// Some of the answers in a conversation, the newest first.
#[derive(Deserialize)]
struct Answers {
    data: Vec<Answer>,
    cursor: Cursor,
}

#[derive(Deserialize)]
struct Cursor {
    next: Option<String>,
}

#[derive(Deserialize)]
struct Answer {
    time: Time,
    /// Not before it is complete.
    tokens: Option<Tokens>,
}

#[derive(Deserialize)]
struct Time {
    created: u64,
}

#[derive(Deserialize)]
struct Tokens {
    input: u64,
    output: u64,
    cache: Cache,
}

#[derive(Deserialize)]
struct Cache {
    read: u64,
    write: u64,
}

/// A server of its own answers this, and ends. Nothing goes to a model.
fn answers(conversation: &str, cursor: Option<&str>) -> Result<Answers> {
    let mut path = format!("/api/session/{conversation}/message?type=assistant");
    if let Some(cursor) = cursor {
        path.push_str(&format!("&cursor={cursor}"));
    }
    let mut command = new_command(CLI.program);
    command.args(["api", "--standalone", "GET", &path]);
    let output = smol::block_on(crate::cli_output(&mut command, crate::CLI_TIMEOUT))
        .context("asking what was used")?;
    if !output.status.success() {
        bail!(
            "it did not say what was used: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    serde_json::from_slice(&output.stdout).context("reading what was used")
}

/// What was used since then, and whether there is nothing else to look at.
fn spent_in(page: &Answers, since_ms: u64) -> (Spent, bool) {
    let answers = page.data.iter();
    let spent = answers
        .take_while(|answer| answer.time.created >= since_ms)
        .filter_map(|answer| answer.tokens.as_ref())
        .map(|tokens| Spent {
            input: tokens.input,
            kept: tokens.cache.write,
            again: tokens.cache.read,
            output: tokens.output,
        })
        .sum();
    let oldest = page.data.last();
    let is_last = oldest.is_none_or(|answer| answer.time.created < since_ms);
    (spent, is_last)
}

/// The last rule that fits counts. Whatever is not named here is not even shown to the
/// model, like the servers and plugins of the user.
fn permissions(role: Role) -> Value {
    let rule =
        |action: &str, effect: &str| json!({ "action": action, "resource": "*", "effect": effect });
    let mut rules = vec![rule("*", "deny")];
    rules.extend(TO_READ.map(|action| rule(action, "allow")));
    if !role.is_manager() {
        rules.extend(TO_WORK.map(|action| rule(action, "allow")));
    }
    rules.push(rule(&format!("{TOOL_SERVER}_*"), "allow"));
    Value::Array(rules)
}

/// The effort is one of the variants of a model, so there is none without a model.
fn chosen_model(model: &str, effort: Option<&str>) -> Result<Value> {
    let Some((provider, model)) = model.split_once('/') else {
        bail!("its models are called provider/model, unlike {model}");
    };
    let mut chosen = json!({ "providerID": provider, "model": model });
    if let Some(effort) = effort {
        chosen["variant"] = json!(effort);
    }
    Ok(chosen)
}

/// One on each line, as provider/model.
pub(crate) fn read_models(output: &str, offer: &mut Offer) -> Result<()> {
    offer.models = output
        .lines()
        .map(str::trim)
        .filter_map(|id| Some((id, id.split_once('/')?.1)))
        .map(|(id, name)| Model::new(id, name))
        .collect();
    if offer.models.is_empty() {
        bail!("there are no models in the list");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_limit_is_recognized_with_or_without_the_dialog() {
        let limit = "┃  Fix it\n\n        Free limit reached              esc\n        You've used today's free messages. Resets at 12:09 AM.\n        don't show again       dismiss     subscribe\n\n┃  Build auto · Big Pickle\n";
        let notice = "   You've used today's free messages. They reset at 12:09 AM.\n   Upgrade to OpenCode Go → /connect · Switch model → /models\n\n┃  Build auto · Big Pickle\n";
        assert!(CLI.shows_limit(limit));
        assert!(CLI.shows_limit(notice));
        assert!(!CLI.shows_limit("    Select model            esc    Context"));
        assert!(!CLI.shows_limit(&format!(
            "{notice}    Select model            esc    Context"
        )));
        assert!(!CLI.shows_limit("Free limit reached  esc interrupt"));
        assert!(!CLI.shows_limit("You wrote: Free limit reached\n┃  Build auto · Big Pickle"));
        assert!(!CLI.shows_limit(&format!("{notice}{}", "another turn\n".repeat(20))));
    }

    #[test]
    fn its_dialogs_are_told_from_its_composer() {
        let beside_its_sidebar = "    Select model            esc    Context\n    big-pickle                     6% used\n";
        assert!(CLI.shows_question(beside_its_sidebar));
        assert!(!CLI.shows_question(
            "┃  Build auto · Big Pickle\n ⬝⬝■■ esc interrupt     11.6K (6%)  ctrl+p commands\n"
        ));
    }

    #[test]
    fn what_was_used_is_counted_since_a_time() {
        let page = serde_json::from_str::<Answers>(
            r#"{"data":[
                {"id":"msg_3","type":"assistant","time":{"created":30}},
                {"id":"msg_2","type":"assistant","time":{"created":20,"completed":25},"cost":0,
                 "tokens":{"input":375,"output":3,"reasoning":1,"cache":{"read":23040,"write":7}}},
                {"id":"msg_1","type":"assistant","time":{"created":10,"completed":15},
                 "tokens":{"input":100,"output":10,"reasoning":0,"cache":{"read":0,"write":0}}}
            ],"cursor":{"previous":"a","next":"b"}}"#,
        )
        .expect("a page");
        let last = Spent {
            input: 375,
            kept: 7,
            again: 23_040,
            output: 3,
        };
        assert_eq!(spent_in(&page, 20), (last, true));
        let (all, is_last) = spent_in(&page, 0);
        assert_eq!((all.input, all.output, is_last), (475, 13, false));
    }
}
