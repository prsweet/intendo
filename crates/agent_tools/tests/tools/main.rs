//! The program as a CLI runs it, with a hub that only does what the test says.
#![cfg(unix)]

mod fake_hub;
mod mcp_client;
mod trials;

use std::io::Write as _;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use agent_hub_client::{
    AskPermission, BranchId, Change, Finish, InstalledCli, MyWork, PlanId, ProjectChange,
    ProjectState, ProposePlan, ROLE_VARIABLE, Remember, Role, SavedAgent, SavedTeam, Seat, StepId,
    Tool, Verdict,
};
use fake_hub::FakeHub;
use mcp_client::{McpClient, PROGRAM, program, program_at};
use serde_json::{Value, json};

fn saved(name: &str) -> SavedAgent {
    SavedAgent {
        name: name.into(),
        cli: Some("claude".into()),
        ..SavedAgent::default()
    }
}

fn project() -> ProjectState {
    ProjectState {
        project: "shop".into(),
        clis: vec![InstalledCli {
            id: "claude".into(),
            name: "Claude Code".into(),
            roles: vec![
                Role::BranchManager,
                Role::Writer,
                Role::Reviewer,
                Role::Tester,
                Role::Reader,
            ],
            ..InstalledCli::default()
        }],
        saved: vec![saved("maker")],
        ..ProjectState::default()
    }
}

fn seat_of_an_employee() -> Seat {
    Seat::Employee {
        plan: PlanId(1),
        branch: BranchId("typo".into()),
        step: StepId("review".into()),
    }
}

fn tools(hub: &FakeHub, role: Option<Role>) -> McpClient {
    McpClient::start(hub.set_up(program(), role))
}

fn plan_with(agent: &str) -> Value {
    json!({
        "title": "Fix the typo",
        "user_asked": "There is a typo in the README",
        "why_this_team": "A typo needs one agent",
        "branches": [{
            "id": "typo", "title": "Typo", "goal": "README is right",
            "steps": [{
                "id": "fix", "title": "Fix it", "task": "Fix the typo in README",
                "agent": { "name": agent }, "does": "write", "no_check": true,
            }],
        }],
    })
}

#[test]
fn everybody_gets_the_tools_of_their_role_and_no_others() {
    let hub = FakeHub::start(project(), None);
    let roles = [
        None,
        Some(Role::ProjectManager),
        Some(Role::BranchManager),
        Some(Role::Writer),
        Some(Role::Reviewer),
        Some(Role::Tester),
        Some(Role::Runner),
        Some(Role::Reader),
    ];
    for role in roles {
        let expected = Tool::ALL.iter().copied();
        let expected = expected.filter(|tool| agent_launch::has_tool(role.into(), *tool));
        let expected = expected.map(Tool::name).collect::<Vec<_>>();
        let listed = tools(&hub, role).call("tools/list", json!({}));
        let listed = listed["result"]["tools"].as_array().expect("the tools");
        let listed: Vec<_> = listed.iter().map(|tool| &tool["name"]).collect();
        assert_eq!(listed, expected, "{role:?}");
    }
}

#[cfg(target_os = "macos")]
fn look_description(writer: &mut McpClient) -> String {
    let listed = writer.call("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    let look = tools.iter().find(|tool| tool["name"] == "look").unwrap();
    look["description"].as_str().unwrap().to_owned()
}

#[cfg(target_os = "macos")]
#[test]
fn looking_is_local_and_finishing_closes_the_terminal() {
    use rustix::io::Errno;
    use rustix::process::{Pid, test_kill_process};

    let hub = FakeHub::start(project(), None);
    let folder = tempfile::tempdir().unwrap();
    let mut command = hub.set_up(program(), Some(Role::Writer));
    command.env(agent_hub_client::FOLDER_VARIABLE, folder.path());
    let mut writer = McpClient::start(command);
    assert!(look_description(&mut writer).contains("The program reaches only this computer."));
    let shell = "echo $$; touch seen; env | grep -E '^(INTENDO_|HC_|HERDR_)'; read -r word";
    let (screen, failed) = writer.call_tool("look", json!({"command":shell}));
    assert!(!failed, "{screen}");
    assert_eq!(screen.lines().count(), 2, "{screen}");
    let pid = Pid::from_raw(screen.lines().nth(1).unwrap().parse().unwrap()).unwrap();
    assert!(folder.path().join("seen").is_file());
    assert!(test_kill_process(pid).is_ok());
    let (answer, failed) = writer.call_tool("finish", json!({"answer":"Done"}));
    assert!(!failed, "{answer}");
    assert_eq!(test_kill_process(pid), Err(Errno::SRCH));
    assert_eq!(hub.calls::<Finish>().len(), 1);
    let (answer, failed) = writer.call_tool("look", json!({}));
    assert!(failed && answer.contains("command"), "{answer}");
}

#[cfg(target_os = "macos")]
#[test]
fn inside_the_lock_of_an_agent_a_program_is_held_to_that_one() {
    let folder = tempfile::tempdir().unwrap();
    let closed = folder.path().canonicalize().unwrap().join("closed");
    std::fs::create_dir(&closed).unwrap();
    let rules = format!("(version 1)(allow default)(deny file-write* (subpath {closed:?}))");
    let hub = FakeHub::start(project(), None);
    let mut command = hub.set_up(
        program_at("/usr/bin/sandbox-exec".as_ref()),
        Some(Role::Writer),
    );
    command
        .args(["-p", &rules, PROGRAM])
        .env(agent_hub_client::FOLDER_VARIABLE, folder.path())
        .env(agent_hub_client::LOCK_VARIABLE, "1");
    let mut writer = McpClient::start(command);
    let description = look_description(&mut writer);
    assert!(!description.contains("only this computer") && !description.contains("localhost"));
    let shell = "touch open; touch closed/file; echo done";
    let (screen, failed) = writer.call_tool("look", json!({"command": shell}));
    assert!(!failed && screen.ends_with("done"), "{screen}");
    assert!(folder.path().join("open").is_file());
    assert!(!closed.join("file").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn the_dock_locale_defaults_to_utf8_and_an_explicit_locale_survives() {
    let hub = FakeHub::start(project(), None);
    let folder = tempfile::tempdir().unwrap();
    for (given, wanted) in [(None, "en_US.UTF-8"), (Some("C"), "C")] {
        let mut command = hub.set_up(program(), Some(Role::Writer));
        command
            .env(agent_hub_client::FOLDER_VARIABLE, folder.path())
            .env_remove("LANG")
            .env_remove("LC_ALL")
            .env_remove("LC_CTYPE");
        if let Some(locale) = given {
            command.env("LC_CTYPE", locale);
        }
        let mut writer = McpClient::start(command);
        let (answer, failed) =
            writer.call_tool("look", json!({"command": "echo ${LC_CTYPE:-$LANG}"}));
        assert!(!failed && answer.ends_with(wanted), "{answer}");
    }
}

#[test]
fn whatever_scope_a_role_is_offered_for_a_fact_is_taken() {
    for (role, expected) in [
        (Role::ProjectManager, &["project", "yourself"][..]),
        (Role::Solo, &["project", "yourself"]),
        (Role::BranchManager, &["branch", "project", "yourself"]),
        (Role::Writer, &["branch", "project", "yourself"]),
    ] {
        let hub = FakeHub::start(project(), None);
        let mut agent = tools(&hub, Some(role));
        let listed = agent.call("tools/list", json!({}));
        let listed = listed["result"]["tools"].as_array().expect("the tools");
        let remember = listed.iter().find(|tool| tool["name"] == "remember");
        let about = &remember.expect("remember")["inputSchema"]["properties"]["about"];
        assert_eq!(about["enum"], json!(expected), "{role:?}");
        for scope in expected {
            let fact = json!({
                "fact": "Tests are slow", "about": scope, "users_words": "none",
            });
            let (answer, is_error) = agent.call_tool(Tool::Remember.name(), fact);
            assert!(!is_error, "{role:?}: {answer}");
        }
        let kept = hub.calls::<Remember>();
        let kept = kept.iter().map(|it| json!(it.about)).collect::<Vec<_>>();
        assert_eq!(json!(kept), json!(expected), "{role:?}");
    }
}

#[test]
fn a_plan_with_a_mistake_never_reaches_the_hub_and_the_right_one_does() {
    let hub = FakeHub::start(project(), Some(Seat::ProjectManager));
    let mut manager = tools(&hub, Some(Role::ProjectManager));

    let (refusal, is_error) = manager.call_tool(Tool::ProposePlan.name(), plan_with("nobody"));
    assert!(is_error);
    assert!(
        refusal.contains("branches[0].steps[0].agent") && refusal.contains("maker"),
        "{refusal}"
    );
    assert!(hub.calls::<ProposePlan>().is_empty());

    let (answer, is_error) = manager.call_tool(Tool::ProposePlan.name(), plan_with("maker"));
    assert!(!is_error, "{answer}");
    assert!(answer.contains("plan 1"), "{answer}");
    assert!(answer.contains("End your turn"), "{answer}");
    let proposed = hub.calls::<ProposePlan>();
    assert_eq!(proposed.len(), 1);
    assert_eq!(proposed[0].title, "Fix the typo");
}

#[test]
fn a_proposal_from_a_local_branch_explains_where_a_merge_goes() {
    let hub = FakeHub::start(project(), Some(Seat::ProjectManager));
    let mut manager = tools(&hub, Some(Role::ProjectManager));
    let mut proposal = plan_with("maker");
    proposal["branches"][0]["starts_from"] = json!("intendo/icons");
    let (answer, is_error) = manager.call_tool(Tool::ProposePlan.name(), proposal);
    assert!(!is_error, "{answer}");
    assert!(
        answer.contains("merging updates that branch alone"),
        "{answer}"
    );
}

#[test]
fn what_the_hub_refuses_is_told_as_it_is() {
    let hub = FakeHub::start(project(), Some(Seat::ProjectManager));
    hub.refuse_next_plan("the branches wait for each other");
    let mut manager = tools(&hub, Some(Role::ProjectManager));
    let refused = manager.call_tool(Tool::ProposePlan.name(), plan_with("maker"));
    assert_eq!(
        refused,
        ("the branches wait for each other".to_owned(), true)
    );
}

#[test]
fn what_the_user_did_is_told_once_in_front_of_the_next_answer_about_a_plan() {
    let hub = FakeHub::start(project(), Some(Seat::ProjectManager));
    let mut manager = tools(&hub, Some(Role::ProjectManager));
    hub.user_did("The user merged `typo`.");
    hub.refuse_next_plan("the branches wait for each other");
    let (refusal, _) = manager.call_tool(Tool::ProposePlan.name(), plan_with("maker"));
    assert!(!refusal.contains("merged"), "{refusal}");

    let (answer, _) = manager.call_tool(Tool::ProposePlan.name(), plan_with("maker"));
    assert!(
        answer.starts_with("The user merged `typo`.\n\nThis is plan 1."),
        "{answer}"
    );

    hub.user_did("The user discarded `typo`.");
    let (report, _) = manager.call_tool(Tool::CheckPlan.name(), json!({}));
    assert!(report.starts_with("The user discarded `typo`."), "{report}");
    let (report, _) = manager.call_tool(Tool::CheckPlan.name(), json!({}));
    assert!(!report.contains("discarded"), "{report}");
}

#[test]
fn a_reviewer_hands_in_a_verdict() {
    let hub = FakeHub::start(project(), Some(seat_of_an_employee()));
    let mut reviewer = tools(&hub, Some(Role::Reviewer));

    let (refusal, is_error) = reviewer.call_tool(Tool::Finish.name(), json!({ "answer": "Bad" }));
    assert!(is_error);
    assert!(refusal.contains("verdict"), "{refusal}");
    reviewer.call_tool(
        Tool::Finish.name(),
        json!({ "answer": "README:3 is still wrong", "verdict": "needs_changes" }),
    );
    assert_eq!(
        hub.calls::<Finish>(),
        [Finish {
            screen: None,
            answer: "README:3 is still wrong".into(),
            verdict: Some(Verdict::NeedsChanges),
        }]
    );
}

#[test]
fn the_tools_only_change_when_what_can_be_chosen_did() {
    let hub = FakeHub::start(project(), Some(Seat::ProjectManager));
    let mut manager = tools(&hub, Some(Role::ProjectManager));
    let before = manager.call("tools/list", json!({}));
    assert!(manager.notifications.is_empty());

    let change = |change| ProjectChange {
        project: "shop".into(),
        change,
    };
    hub.change(change(Change::Agents { agents: Vec::new() }));
    let saves = |teams| {
        change(Change::Saved {
            saved: vec![saved("maker"), saved("checker")],
            teams,
            problems: Vec::new(),
        })
    };
    // Each change of a tool costs an agent all that its CLI has kept of the conversation,
    // and `list_agents` shows who there is.
    hub.change(saves(Vec::new()));
    let team = SavedTeam {
        name: "careful".into(),
        purpose: String::new(),
        manager: None,
        steps: Vec::new(),
        limit: 3,
        for_all_projects: false,
    };
    hub.change(saves(vec![team]));
    manager.wait_notification("notifications/tools/list_changed");
    let after = manager.call("tools/list", json!({}));
    assert!(!before.to_string().contains("careful"));
    assert!(after.to_string().contains("careful"));
    assert!(!after.to_string().contains("checker"));
    // A second real change puts any extra notice from the first batch ahead of its reply.
    hub.change(saves(Vec::new()));
    manager.wait_notification("notifications/tools/list_changed");
    let restored = manager.call("tools/list", json!({}));
    assert_eq!(restored["result"], before["result"]);
    assert_eq!(manager.notifications, [Value::Null; 0]);
}

#[test]
fn an_update_goes_on_with_the_cli_that_started_the_former_version() {
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("intendo-agents");
    let install = |days: u64| {
        let new = folder.path().join("new");
        std::fs::copy(PROGRAM, &new).expect("copy the program");
        let built = SystemTime::UNIX_EPOCH + Duration::from_secs(days * 24 * 60 * 60);
        let opened = std::fs::File::options().append(true).open(&new);
        opened.expect("open").set_modified(built).expect("date it");
        std::fs::rename(&new, &file).expect("replace the program");
    };
    install(20_000);
    let hub = FakeHub::start(project(), Some(Seat::ProjectManager));
    let command = hub.set_up(program_at(&file), Some(Role::ProjectManager));
    let mut manager = McpClient::start(command);
    let before = manager.call("tools/list", json!({}));

    install(20_001);
    let after = manager.call("tools/list", json!({}));
    assert_eq!(before["result"], after["result"]);
    manager.wait_notification("notifications/tools/list_changed");
    assert_eq!(manager.notifications, [Value::Null; 0]);
    let (answer, is_error) = manager.call_tool(Tool::ProposePlan.name(), plan_with("maker"));
    assert!(!is_error, "{answer}");
}

#[test]
fn a_role_that_does_not_exist_gets_no_tools() {
    let hub = FakeHub::start(project(), None);
    let mut command = hub.set_up(program(), None);
    command.env(ROLE_VARIABLE, "king");
    let hello = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
    let answer = answer_to(command, &format!("{hello}\n"));
    let answer: Value = serde_json::from_slice(&answer.stdout).expect("one answer");
    let error = answer["error"]["message"].as_str().expect("an error");
    assert!(error.contains("king"), "{error}");
}

#[test]
fn the_tools_themselves_say_how_to_get_the_work_back() {
    let hub = FakeHub::start(project(), None);
    let hello = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
    for &role in Role::ALL {
        let command = hub.set_up(program(), Some(role));
        let answer = answer_to(command, &format!("{hello}\n"));
        let answer: Value = serde_json::from_slice(&answer.stdout).expect("one answer");
        let told = answer["result"]["instructions"].as_str();
        let told = told.expect("what the server says about itself");
        assert!(told.contains("`my_work`"), "{role:?}: {told}");
        // All that Codex shows of it.
        assert!(told.len() <= 250, "{role:?}: {} characters", told.len());
    }
}

fn ask_hook(hub: &FakeHub, role: Role, cli: &str, question: &str) -> Output {
    let mut command = hub.set_up(program(), Some(role));
    command.args(["hook", cli]);
    answer_to(command, question)
}

// The test waits for a program that ends by itself.
#[allow(clippy::disallowed_methods)]
fn answer_to(mut command: Command, question: &str) -> Output {
    let mut hook = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the hook");
    let mut input = hook.stdin.take().expect("its input");
    // It may have refused before it read anything.
    if let Err(error) = input.write_all(question.as_bytes()) {
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }
    drop(input);
    hook.wait_with_output().expect("wait for the hook")
}

#[test]
fn a_question_that_nobody_understands_is_never_allowed() {
    let hub = FakeHub::start(project(), Some(seat_of_an_employee()));
    hub.answer_permissions(Some(true));
    for (cli, question) in [
        ("claude", ""),
        ("claude", "not json"),
        ("claude", "{}"),
        ("agy", "[]"),
        ("nothing-like-it", "{}"),
    ] {
        let answer = ask_hook(&hub, Role::Writer, cli, question);
        let said = String::from_utf8_lossy(&answer.stdout).to_lowercase();
        assert!(!said.contains("allow"), "{cli} {question:?}: {said}");
    }
    assert!(hub.calls::<AskPermission>().is_empty());
}

#[test]
fn every_role_gets_its_work_back_through_the_tools_alone() {
    let hub = FakeHub::start(project(), Some(seat_of_an_employee()));
    for &role in Role::ALL {
        let mut agent = tools(&hub, Some(role));
        let (work, is_error) = agent.call_tool(Tool::MyWork.name(), json!({}));
        assert!(!is_error, "{role:?}: {work}");
        assert_eq!(work, "You review step `api`.", "{role:?}");
    }
    assert_eq!(hub.calls::<MyWork>().len(), Role::ALL.len());
}

#[test]
fn a_command_is_the_users_to_decide() {
    let question = json!({
        "session_id": "s",
        "hook_event_name": "PermissionRequest",
        "tool_name": "Bash",
        "tool_input": { "command": "cargo publish" },
    });
    for (decision, expected) in [
        (Some(true), Some("allow")),
        (Some(false), Some("deny")),
        // Claude then asks in its terminal.
        (None, None),
    ] {
        let hub = FakeHub::start(project(), Some(seat_of_an_employee()));
        hub.answer_permissions(decision);
        let answer = ask_hook(&hub, Role::Writer, "claude", &question.to_string());
        assert!(answer.status.success());
        let asked = hub.calls::<AskPermission>();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].tool, "Bash");
        assert!(asked[0].detail.contains("cargo publish"));
        let said = String::from_utf8_lossy(&answer.stdout);
        let said = serde_json::from_str::<Value>(&said).ok();
        let said = said.and_then(|said| {
            let decision = &said["hookSpecificOutput"]["decision"]["behavior"];
            decision.as_str().map(str::to_owned)
        });
        assert_eq!(said.as_deref(), expected, "{decision:?}");
    }
}
