use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use agent_hub_client::{Limit, Model, Role, Spent};
use serde_json::{Value, json};

use crate::cli::{antigravity, codex, grok, opencode, pi};
use crate::shell::command_line;
use crate::start::git_directories;
use crate::{
    AgentCli, Assignment, Hook, Offer, Start, ToolServer, answer_hook, is_suited, known_agents,
    read_hook, rules_path, start,
};

fn cli(id: &str) -> &'static AgentCli {
    known_agents()
        .iter()
        .find(|cli| cli.id == id)
        .expect("a known CLI")
}

fn tools() -> ToolServer {
    ToolServer {
        program: PathBuf::from("/app/intendo-agents"),
        environment: BTreeMap::from([("INTENDO_HOME".to_owned(), "/home/me/.intendo".to_owned())]),
    }
}

fn assignment<'a>(
    cli: &'static AgentCli,
    role: Option<Role>,
    tools: &'a ToolServer,
) -> Assignment<'a> {
    Assignment {
        cli,
        model: Some(match cli.id {
            "opencode" => "tiny/small",
            _ => "small",
        }),
        effort: Some("low"),
        role,
        hands_over: false,
        facts: "",
        instructions: if role.is_some() {
            "Follow the rules."
        } else {
            ""
        },
        message: Some("Fix it"),
        folder: Path::new("/trees/shop/writer"),
        project: Path::new("/code/shop"),
        worktrees: Some(Path::new("/trees")),
        session: Path::new("/tmp/session"),
        conversation: "0123456789abcdef0123456789abcdef",
        goes_on_with: None,
        home: Path::new("/people/me"),
        kept: &[],
        tools,
    }
}

// The two that ask the computer something are given the answer here.
fn started(assignment: &Assignment) -> Start {
    match assignment.cli.id {
        "codex" if assignment.role.is_some_and(Role::is_in_a_plan) => {
            codex::line(assignment, &["node_repl".to_owned()])
        }
        "codex" => codex::line(assignment, &[]),
        "agy" => antigravity::line(assignment, false),
        _ => start(assignment),
    }
    .expect("it can be started")
}

fn roles() -> impl Iterator<Item = Option<Role>> {
    std::iter::once(None).chain(Role::ALL.iter().copied().map(Some))
}

#[test]
fn every_cli_and_role_starts_with_exactly_this() {
    let tools = tools();
    let mut snapshots = String::new();
    for cli in known_agents() {
        for role in roles() {
            let title = role.map_or("no role", Role::id);
            snapshots.push_str(&format!("=== {} as {title}\n", cli.id));
            if role.is_some_and(|role| !is_suited(cli, role)) {
                snapshots.push_str("not offered\n");
                continue;
            }
            let start = started(&assignment(cli, role, &tools));
            snapshots.push_str(&format!(
                "{}\nsays what it begins with: {}\n",
                start.line, start.has_message
            ));
            for (path, content) in start.files {
                snapshots.push_str(&format!("--- {}\n{content}\n", path.display()));
            }
        }
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/snapshots.txt");
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, &snapshots).expect("writing the snapshots");
    }
    let expected = std::fs::read_to_string(path).expect("reading the snapshots");
    pretty_assertions::assert_eq!(snapshots, expected);
}

#[test]
fn only_a_manager_that_hands_over_gets_turn_hooks_or_notify() {
    let tools = tools();
    for role in roles() {
        let mut claude = assignment(cli("claude"), role, &tools);
        let mut codex = assignment(cli("codex"), role, &tools);
        for hands_over in [false, true] {
            if hands_over && !role.is_some_and(Role::is_manager) {
                continue;
            }
            claude.hands_over = hands_over;
            codex.hands_over = hands_over;
            let settings = started(&claude)
                .files
                .into_iter()
                .find(|(path, _)| path.ends_with("settings.json"))
                .expect("Claude settings")
                .1;
            let settings: Value = serde_json::from_str(&settings).expect("JSON");
            for event in [
                "UserPromptSubmit",
                "MessageDisplay",
                "Stop",
                "StopFailure",
                "Interrupt",
            ] {
                let command = &settings["hooks"][event][0]["hooks"][0]["command"];
                assert_eq!(
                    command.is_string(),
                    hands_over,
                    "{role:?} {event}: {settings}"
                );
            }
            let line = started(&codex).line;
            assert_eq!(line.contains("notify=["), hands_over, "{role:?}: {line}");
        }
    }
}

#[test]
fn whoever_may_not_change_files_gets_no_way_to_write() {
    let tools = tools();
    for cli in known_agents() {
        for &role in Role::ALL {
            if role.may_change_files() || !is_suited(cli, role) {
                continue;
            }
            let start = started(&assignment(cli, Some(role), &tools));
            let line = &start.line;
            for word in [
                "workspace-write",
                "danger",
                "yolo",
                "acceptEdits",
                "mode auto",
            ] {
                assert!(!line.contains(word), "{} {role:?}: {line}", cli.id);
            }
            match cli.id {
                "claude" => {
                    assert!(line.contains("--permission-mode dontAsk"), "{line}");
                    assert!(line.contains("--strict-mcp-config"), "{line}");
                    assert!(!line.contains("Edit") && !line.contains("Write"), "{line}");
                }
                "codex" => assert!(
                    line.contains("--sandbox read-only --ask-for-approval never"),
                    "{line}"
                ),
                "agy" => {
                    assert!(line.contains(" --sandbox "), "{line}");
                    let (_, settings) = start.files.last().expect("its settings");
                    assert!(
                        settings.contains("write_file(/trees/shop/writer)"),
                        "{settings}"
                    );
                }
                "opencode" => {
                    assert!(line.starts_with("/usr/bin/sandbox-exec -f "), "{line}");
                    let (_, rules) = start.files.last().expect("its lock");
                    assert!(!rules.contains("/trees/shop/writer"), "{rules}");
                }
                other => panic!("say here what keeps {other} from writing"),
            }
        }
    }
}

#[test]
fn a_role_that_a_cli_cannot_keep_is_refused() {
    let tools = tools();
    let error = start(&assignment(cli("pi"), Some(Role::ProjectManager), &tools))
        .expect_err("pi can't be given our tools");
    assert_eq!(
        error.to_string(),
        "pi can't be held to what a project manager may do"
    );
}

#[test]
fn a_shell_gets_every_word_back_as_it_was() {
    let words = [
        "",
        "plain",
        "two words",
        "it's",
        "'",
        "a\\b",
        "ends with \\",
        "\\'",
        "$HOME `id` $(id)",
        "line\nand another",
        "\"quoted\" {a,b} * ~ # ; & | > <",
        "=x",
    ];
    let line = command_line(["printf", "%s\\0"].into_iter().chain(words));
    let expected: Vec<u8> = words
        .iter()
        .flat_map(|word| word.bytes().chain([0]))
        .collect();
    for shell in ["sh", "bash", "zsh", "fish"] {
        let output = smol::block_on(
            util::command::new_command(shell)
                .args(["-c", &line])
                .output(),
        );
        match output {
            Ok(output) => assert_eq!(
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&expected),
                "{shell}"
            ),
            // Not every computer has all of them.
            Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{shell}"),
        }
    }
}

#[test]
fn claude_asks_the_user_and_passes_the_answer_on() {
    let claude = cli("claude");
    let question = r#"{"tool_name":"Bash","tool_input":{"command":"cargo test"}}"#;
    let hook = read_hook(claude, Some(Role::Writer), question).expect("a question");
    assert_eq!(
        hook,
        Hook::AsksUser {
            tool: "Bash".to_owned(),
            detail: "cargo test".to_owned()
        }
    );
    let allowed = answer_hook(claude, Some(true)).expect("an answer");
    assert!(allowed.contains(r#""behavior":"allow""#), "{allowed}");
    assert_eq!(answer_hook(claude, None).expect("no decision"), "");
    let refused = read_hook(claude, Some(Role::Reader), question).expect("decided");
    assert!(matches!(refused, Hook::Decided(answer) if answer.contains("deny")));
}

#[test]
fn antigravity_is_held_back_by_its_hook() {
    let decision = |role, call: Value| {
        let question = json!({ "toolCall": call }).to_string();
        let hook = read_hook(cli("agy"), role, &question).expect("decided");
        let Hook::Decided(answer) = hook else {
            panic!("it can't ask");
        };
        let answer: Value = serde_json::from_str(&answer).expect("JSON");
        answer["decision"] != "deny"
    };
    let run = |bypass| json!({ "name": "run_command", "args": { "BypassSandbox": bypass } });
    let server = |name: &str| json!({ "name": "call_mcp_tool", "args": { "ServerName": name } });
    let write = json!({ "name": "write_file" });
    let subagent = json!({ "name": "invoke_subagent" });

    let reader = Some(Role::Reader);
    assert!(decision(reader, run(false)));
    assert!(!decision(reader, run(true)));
    assert!(!decision(reader, write.clone()));
    assert!(!decision(reader, subagent.clone()));
    assert!(!decision(reader, server("github")));
    assert!(decision(reader, server("intendo_intendo")));
    assert!(decision(reader, json!({ "name": "read_file" })));
    assert!(!decision(Some(Role::ProjectManager), run(false)));
    for role in [None, Some(Role::Writer), Some(Role::Tester)] {
        assert!(decision(role, write.clone()));
        assert!(decision(role, server("github")));
        assert!(!decision(role, server("intendo")));
        assert_eq!(decision(role, subagent.clone()), role.is_none(), "{role:?}");
    }
}

/// Everybody who works is in the chart, and counts for how many may work at once.
#[test]
fn nobody_in_a_plan_has_helpers_of_its_own() {
    let tools = tools();
    for cli in known_agents() {
        for &role in Role::ALL {
            if !role.is_in_a_plan() || !is_suited(cli, role) {
                continue;
            }
            let line = started(&assignment(cli, Some(role), &tools)).line;
            match cli.id {
                "claude" => {
                    let (_, tools) = line.split_once(" --tools ").expect("a list");
                    let tools = tools.split(' ').next().unwrap_or_default();
                    let mut tools = tools.split(',');
                    let helps = |tool| matches!(tool, "Agent" | "Task" | "Workflow" | "default");
                    assert!(!tools.any(helps), "{role:?}: {line}");
                }
                "codex" => assert!(line.contains("agents.enabled=false"), "{role:?}: {line}"),
                // Nothing is allowed except what is named.
                "opencode" => {
                    let nothing = r#""permissions":[{"action":"*","resource":"*","effect":"deny"}"#;
                    assert!(line.contains(nothing), "{role:?}: {line}");
                    assert!(!line.contains(r#""action":"task""#), "{role:?}: {line}");
                }
                "agy" => {} // Its hook is asked, see above.
                other => panic!("say here what keeps {other} from it"),
            }
        }
    }
}

#[test]
fn grok_pi_and_opencode_list_their_models() {
    let mut offer = Offer::default();
    opencode::read_models("opencode/big-pickle\ntiny/a/b:free\n", &mut offer).expect("a list");
    assert_eq!(
        offer.models,
        [
            Model::new("opencode/big-pickle", "big-pickle"),
            Model::new("tiny/a/b:free", "a/b:free")
        ]
    );

    grok::read_models(
        "You are logged in.\n\nDefault model: grok-4.7\n\nAvailable models:\n  * grok-4.7 (default)\n",
        &mut offer,
    )
    .expect("a list");
    assert_eq!(offer.models, [Model::new("grok-4.7", "grok-4.7")]);

    pi::read_models(
        "provider      model     context  max-out  thinking  images\n\
         openai-codex  gpt-5.4   272K     128K     yes       yes\n",
        &mut offer,
    )
    .expect("a list");
    assert_eq!(offer.models[0].id, "openai-codex/gpt-5.4");
    assert_eq!(offer.models[0].efforts.len(), 6);
}

/// Everything that a CLI says when it is asked, as it printed it on 26 December 2026.
fn read_all(id: &str, said: &[&str]) -> Offer {
    let mut offer = Offer::default();
    for (question, said) in cli(id).recipe.questions().iter().zip(said) {
        (question.read)(said, &mut offer).expect(id);
    }
    offer
}

#[test]
fn claude_says_what_it_offers_and_what_is_left() {
    let offer = read_all(
        "claude",
        &[concat!(
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"models","response":{"models":[{"value":"default","displayName":"Default (recommended)","description":"Opus 5.5","supportedEffortLevels":["low","high"]},{"value":"claude-opus-5-6","resolvedModel":"claude-opus-5-6","displayName":"Opus 5.6","description":"For complex work","supportsEffort":true,"supportedEffortLevels":["low","high","max"]},{"value":"haiku","displayName":"Haiku 5.5"}],"account":{"email":"someone@example.com","subscriptionType":"Claude Pro"}}}}"#,
            "\n",
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"limits","response":{"rate_limits":{"five_hour":{"utilization":19.9,"resets_at":"2026-12-26T02:30:00+00:00"},"seven_day":{"utilization":39,"resets_at":null},"seven_day_opus":{"utilization":100,"resets_at":null}}}}}"#,
        )],
    );
    let names = offer
        .models
        .iter()
        .map(|it| (it.id.as_str(), it.name.as_str()));
    assert_eq!(
        names.collect::<Vec<_>>(),
        [("claude-opus-5-6", "Opus 5.6"), ("haiku", "Haiku 5.5")]
    );
    assert_eq!(offer.models[0].efforts, ["low", "high", "max"]);
    let account = offer.account.expect("an account");
    assert_eq!(account.plan.as_deref(), Some("Claude Pro"));
    assert_eq!(
        account.limits,
        [
            Limit {
                name: "5 hours".into(),
                used_percent: 19,
                resets_ms: Some(1_798_252_200_000),
                only_models: Vec::new(),
            },
            Limit {
                name: "week".into(),
                used_percent: 39,
                resets_ms: None,
                only_models: Vec::new(),
            },
            Limit {
                name: "week of Opus".into(),
                used_percent: 100,
                resets_ms: None,
                only_models: vec!["opus".into()],
            },
        ]
    );
}

#[test]
fn codex_says_what_it_offers_and_what_is_left() {
    let offer = read_all(
        "codex",
        &[concat!(
            r#"{"id":1,"result":{"userAgent":"intendo"}}"#,
            "\n",
            r#"{"id":2,"result":{"data":[{"id":"gpt-6-luna","displayName":"GPT-6-Luna","description":"Fast","hidden":false,"supportedReasoningEfforts":[{"reasoningEffort":"low","description":"Fast"},{"reasoningEffort":"high","description":"Deep"}]},{"id":"old","displayName":"Old","hidden":true,"supportedReasoningEfforts":[]}]}}"#,
            "\n",
            r#"{"id":3,"result":{"rateLimits":{"primary":{"usedPercent":25,"windowDurationMins":1440,"resetsAt":1798285224},"secondary":null,"planType":"free"}}}"#,
        )],
    );
    assert_eq!(offer.models.len(), 1);
    assert_eq!(offer.models[0].efforts, ["low", "high"]);
    let account = offer.account.expect("an account");
    assert_eq!(account.plan.as_deref(), Some("Codex free"));
    assert_eq!(account.limits[0].name, "day");
    assert_eq!(account.limits[0].used_percent, 25);
    assert_eq!(account.limits[0].resets_ms, Some(1_798_285_224_000));
}

#[test]
fn the_efforts_of_antigravity_belong_to_one_model() {
    let offer = read_all(
        "agy",
        &[
            "Fetching available models...\n\
             gemini-helium-high\tGemini Helium (High)\n\
             gemini-helium-low\tGemini Helium (Low)\n\
             gemini-3-flash\tGemini 3 Flash\n",
            "Gemini Models\tWeekly Limit Remaining\t71%\t2026-12-28T04:08:57Z\n\
             Gemini Models\tFive Hour Limit Remaining\t65%\t2026-12-26T00:21:35Z\n",
        ],
    );
    assert_eq!(
        offer.models,
        [
            Model {
                efforts: vec!["low".into(), "high".into()],
                ..Model::new("gemini-helium", "Gemini Helium")
            },
            Model::new("gemini-3-flash", "Gemini 3 Flash"),
        ]
    );
    let limits = offer.account.expect("an account").limits;
    assert_eq!(limits[0].only_models, ["gemini"]);
    let used = limits.iter().map(|it| (it.name.as_str(), it.used_percent));
    assert_eq!(used.collect::<Vec<_>>(), [("week", 29), ("5 hours", 35)]);
}

#[test]
fn what_claude_used_is_counted_once_and_from_then_on() {
    let folder = tempfile::tempdir().expect("a folder");
    let record = folder.path().join("other-project/one.jsonl");
    let copy = folder.path().join("project/two.jsonl");
    let helper = folder.path().join("project/two/subagents/agent-1.jsonl");
    std::fs::create_dir_all(record.parent().expect("a folder")).expect("folders");
    std::fs::create_dir_all(helper.parent().expect("a folder")).expect("folders");
    let line = |time: &str, id: &str, output: u32| {
        format!(
            r#"{{"type":"assistant","timestamp":"2026-12-26T0{time}:00:00.000Z","message":{{"id":"{id}","usage":{{"input_tokens":1,"cache_creation_input_tokens":20,"cache_read_input_tokens":300,"output_tokens":{output}}}}}}}"#
        ) + "\n"
    };
    // An answer is written again as it grows, and into the copy of a conversation.
    let old = line("1", "a", 9);
    std::fs::write(
        &record,
        old.clone() + &line("3", "b", 1) + &line("3", "b", 5),
    )
    .expect("it");
    std::fs::write(&copy, old + &line("3", "b", 5) + &line("4", "c", 7)).expect("it");
    std::fs::write(&helper, line("4", "d", 2)).expect("it");

    let session = folder.path().join("session");
    std::fs::create_dir_all(&session).expect("a folder");
    let entry = |id: &str, record: &Path| {
        format!(r#"{{"session_id":"{id}","transcript_path":{record:?},"source":"resume"}}"#)
    };
    // Its hook writes no end of line.
    let named = folder.path().join("project/one.jsonl");
    let entries = entry("one", &named) + &entry("two", &copy) + &entry("two", &copy);
    std::fs::write(session.join("conversations.jsonl"), entries).expect("it");
    let conversations = crate::conversations(&session);
    assert_eq!(conversations.len(), 2);

    let since = crate::spent::time_ms("2026-12-26T02:00:00Z").expect("a time");
    let usage = crate::usage(cli("claude"), &conversations, since);
    assert_eq!(
        usage.expect("it is read"),
        Some(crate::Usage {
            spent: Spent {
                input: 3,
                kept: 60,
                again: 900,
                output: 14,
            },
            conversation: Some("two".into()),
            // The last answer: 1 + 20 + 300 + 7.
            context: Some(328),
            window: None,
        })
    );
    assert_eq!(
        crate::usage(cli("agy"), &conversations, 0).expect("it"),
        None
    );
}

#[test]
fn whoever_goes_on_with_a_conversation_is_started_with_it() {
    let tools = tools();
    for (id, words) in [
        ("claude", "--resume chat-1 -- 'Fix it'"),
        ("codex", "-- chat-1 'Fix it'"),
        ("opencode", "--session chat-1"),
    ] {
        let assignment = Assignment {
            goes_on_with: Some("chat-1"),
            ..assignment(cli(id), None, &tools)
        };
        let line = started(&assignment).line;
        assert!(line.contains(words), "{line}");
        assert_eq!(line.contains("codex resume "), id == "codex", "{line}");
    }
}

#[test]
fn a_worktree_has_two_git_directories() {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path().canonicalize().expect("its path");
    let own = root.join("project/.git/worktrees/step");
    let step = root.join("step");
    std::fs::create_dir_all(&own).expect("folders");
    std::fs::create_dir_all(step.join("src")).expect("folders");
    std::fs::write(step.join(".git"), format!("gitdir: {}\n", own.display())).expect("a file");
    std::fs::write(own.join("commondir"), "../..\n").expect("a file");

    assert_eq!(
        git_directories(&step.join("src")),
        [own, root.join("project/.git")]
    );
    assert_eq!(
        git_directories(&root.join("project")),
        [root.join("project/.git")]
    );
}

#[test]
fn antigravity_is_never_given_one_denied_path_inside_another() {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path().canonicalize().expect("its path");
    let own = root.join("project/.git/worktrees/step");
    let step = root.join("step");
    std::fs::create_dir_all(&own).expect("folders");
    std::fs::create_dir_all(&step).expect("folders");
    std::fs::write(step.join(".git"), format!("gitdir: {}\n", own.display())).expect("a file");
    std::fs::write(own.join("commondir"), "../..\n").expect("a file");
    let project = root.join("project");

    let tools = tools();
    for (folder, expected) in [
        (&step, vec![step.clone(), project.join(".git")]),
        (&project, vec![project.clone()]),
    ] {
        let mut assignment = assignment(cli("agy"), Some(Role::Reader), &tools);
        assignment.folder = folder;
        assignment.project = &project;
        let start = antigravity::line(&assignment, false).expect("a start");
        let (_, settings) = start.files.last().expect("its settings");
        let settings: Value = serde_json::from_str(settings).expect("JSON");
        let expected: Vec<String> = expected
            .iter()
            .map(|path| format!("write_file({})", path.display()))
            .collect();
        assert_eq!(settings["permissions"]["deny"], json!(expected));
    }

    // The file is all that it may read without a question: a rule for more would
    // take the git directory out of what git may change.
    let mut writer = assignment(cli("agy"), Some(Role::Writer), &tools);
    writer.folder = &step;
    writer.project = &project;
    let start = antigravity::line(&writer, false).expect("a start");
    let (_, settings) = start.files.last().expect("its settings");
    let settings: Value = serde_json::from_str(settings).expect("JSON");
    let reads = settings["permissions"]["allow"].as_array().expect("rules");
    let reads = reads
        .iter()
        .filter_map(Value::as_str)
        .filter(|rule| rule.starts_with("read_file"));
    let git_file = format!("read_file({})", step.join(".git").display());
    assert_eq!(reads.collect::<Vec<_>>(), [git_file]);
}

#[test]
fn nobody_in_a_plan_gets_the_users_own_tools() {
    let tools = tools();
    let line = |id, role| started(&assignment(cli(id), role, &tools)).line;
    for &role in Role::ALL {
        let is_in_a_plan = role.is_in_a_plan();
        let claude = line("claude", Some(role));
        assert_eq!(
            claude.contains("--strict-mcp-config"),
            is_in_a_plan,
            "{claude}"
        );
        // The others name the few tools that they get.
        let publishes = !claude.contains("--tools ") && !claude.contains(",Artifact,");
        assert_eq!(publishes, !is_in_a_plan, "{claude}");
        let codex = line("codex", Some(role));
        assert_eq!(codex.contains("--disable plugins"), is_in_a_plan, "{codex}");
        assert_eq!(codex.contains("node_repl"), is_in_a_plan, "{codex}");
    }
    assert!(!line("claude", None).contains("--strict-mcp-config"));
}

#[test]
fn a_message_that_pi_would_read_as_a_flag_is_typed_instead() {
    let tools = tools();
    let mut assignment = assignment(cli("pi"), None, &tools);
    assignment.message = Some("-h");
    let start = start(&assignment).expect("a start");
    assert!(!start.has_message);
    assert!(!start.line.contains("-h"), "{}", start.line);
}

#[test]
fn antigravity_warms_up_unless_the_user_just_opens_their_own_agent() {
    let tools = tools();
    let line = |role, message| {
        let mut assignment = assignment(cli("agy"), role, &tools);
        assignment.message = message;
        antigravity::line(&assignment, false).expect("a start").line
    };
    for (role, message, warms_up) in [
        (None, None, false),
        (Some(Role::Solo), None, false),
        (None, Some("Fix it"), true),
        (Some(Role::ProjectManager), None, true),
        (Some(Role::Writer), Some("Fix it"), true),
    ] {
        let line = line(role, message);
        assert_eq!(line.contains("--prompt-interactive"), warms_up, "{line}");
        assert!(!line.contains("Fix it"), "{line}");
    }
}

#[test]
fn a_manager_reads_the_folders_of_its_branches_and_no_more() {
    let tools = tools();
    let claude = |role| {
        let mut assignment = assignment(cli("claude"), Some(role), &tools);
        assignment.folder = Path::new("/trees/discount/branch");
        let start = started(&assignment);
        assert!(!start.line.contains("--add-dir"), "{}", start.line);
        start
            .files
            .into_iter()
            .find(|(path, _)| path.ends_with("settings.json"))
            .map(|(_, contents)| serde_json::from_str::<Value>(&contents).expect("JSON"))
            .expect("its settings")
    };
    for (role, rule) in [
        (Role::ProjectManager, "Read(//trees/**)"),
        (Role::BranchManager, "Read(//trees/discount/**)"),
    ] {
        assert_eq!(claude(role)["permissions"], json!({ "allow": [rule] }),);
    }
}

#[test]
fn the_rules_of_every_agent_are_kept_where_our_tools_find_them() {
    let tools = tools();
    for id in ["claude", "agy", "pi"] {
        for role in roles().filter(|role| role.is_none_or(|role| is_suited(cli(id), role))) {
            let start = start(&assignment(cli(id), role, &tools)).expect("a start");
            let kept = rules_path(Path::new("/tmp/session"));
            let mut files = start.files.iter().filter(|(path, _)| *path == kept);
            let rules = files.next().map(|(_, rules)| rules);
            assert_eq!(rules.is_some(), role.is_some(), "{id} {role:?}");
            assert!(rules.is_none_or(|rules| rules.contains("Follow the rules.")));
            assert!(files.next().is_none(), "{id} {role:?} has them twice");
        }
    }
}
