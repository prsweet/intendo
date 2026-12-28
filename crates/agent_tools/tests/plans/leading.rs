use std::path::Path;

use agent_hub_client::{Agent, AgentProgram, AgentStatus, ListRunning, Need, StartAgent};
use serde_json::json;

use crate::mcp_client::McpClient;
use crate::orders::{branch, plan, write_file};
use crate::stand_in::journal;
use crate::world::World;

fn ask(world: &mut World, address: &str, tool: &str) -> String {
    let order = format!("call {tool}");
    world.say(address, &format!("> {order}"));
    world.wait("the chat answered", |w| {
        let entries = journal(&w.core, address);
        let entry = entries.iter().find(|entry| entry["did"] == order)?;
        assert_eq!(entry["failed"], false, "{entry}");
        Some(entry["answer"].as_str().unwrap().to_owned())
    })
}

fn own_chat(world: &mut World, name: &str, cli: &str) -> String {
    let project = world.project.clone();
    chat_in(world, &project, name, cli)
}

fn everybody(world: &World) -> Vec<Agent> {
    let projects = world.call(ListRunning {}).unwrap();
    projects.into_iter().flat_map(|it| it.agents).collect()
}

fn chat_in(world: &mut World, folder: &Path, name: &str, cli: &str) -> String {
    let started = world
        .call(StartAgent {
            directory: Some(folder.to_owned()),
            name: Some(name.into()),
            program: AgentProgram::Cli {
                id: cli.into(),
                model: None,
                effort: None,
            },
            ..StartAgent::default()
        })
        .unwrap();
    let address = started.address;
    world.wait("the user's chat is open", |w| {
        let mut agents = everybody(w).into_iter();
        let agent = agents.find(|agent| agent.address == address)?;
        (agent.has_tools && agent.status == AgentStatus::Idle).then_some(())
    });
    address
}

fn check_list(client: &mut McpClient, session: &str, leads: bool) {
    let listed = client.call(
        "tools/list",
        json!({"_meta":{"ai.opencode/sessionID":session}}),
    );
    let has = |name: &str| {
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == name)
    };
    assert_eq!(has("lead_project"), !leads);
    assert!(has("my_work"));
    assert_eq!(has("try_out"), leads);
    assert!(has("reply"));
}

#[test]
#[ignore = "needs hc"]
fn an_existing_chat_leads_plans_hands_over_and_still_answers() {
    let mut world = World::new();
    let folder = world.core.folder("home/projects/shop");
    std::fs::write(folder.join("manager.md"), "Keep each order separate.").unwrap();
    let first = own_chat(&mut world, "one", "claude");
    let reply = ask(&mut world, &first, "lead_project");
    assert!(
        reply.contains("You are the project manager")
            && reply.contains("Keep each order separate."),
        "{reply}"
    );
    let proposal = plan(&[branch(
        "label",
        &[write_file("put", "Label", "label", "green")],
    )]);
    world.say(
        &first,
        &format!("Please do this.\n> call propose_plan {proposal}"),
    );
    let proposed = world.wait("the adopted chat proposes", |w| {
        w.state.plans.first().cloned()
    });
    assert_eq!(proposed.by.address.as_ref(), Some(&first));
    world.approve(&proposed);
    world.wait_ready("label");

    world.kill_hub();
    world.start_hub();
    world.wait("the same manager after a restart", |w| {
        (w.state.project_manager()?.address == first).then_some(())
    });
    let rules = ask(&mut world, &first, "my_work");
    assert!(
        rules.contains("Keep each order separate.") && rules.contains("The work"),
        "{rules}"
    );

    let second = own_chat(&mut world, "two", "opencode");
    let waiting = ask(&mut world, &second, "lead_project");
    assert!(waiting.contains("do not lead yet"), "{waiting}");
    let id = world.wait_need("change the manager", |need| match need {
        Need::Permission(asked) if asked.tool == "lead_project" => Some(asked.id),
        _ => None,
    });
    assert_eq!(world.state.project_manager().unwrap().address, first);
    world.answer_permission(id, true);
    world.wait("the new manager takes the plan", |w| {
        (w.state.project_manager()?.address == second
            && w.state.plans.first()?.by.address.as_ref() == Some(&second))
        .then_some(())
    });
    assert!(ask(&mut world, &second, "my_work").contains("Keep each order separate."));
    world.merge(&proposed, "label");
    world.say(&first, "> read label");
    world.wait("the original chat still answers", |w| {
        journal(&w.core, &first)
            .iter()
            .any(|entry| entry["did"] == "read label" && entry["answer"] == "green\n")
            .then_some(())
    });
    assert_eq!(
        journal(&world.core, &first)
            .iter()
            .filter(|entry| entry.get("started").is_some())
            .count(),
        1
    );
}

#[test]
#[ignore = "needs hc"]
fn a_chat_outside_herdr_gets_directions_without_taking_a_seat() {
    let world = World::new();
    let mut client = McpClient::start(world.core.program(&world.project));
    let (reply, failed) = client.call_tool("lead_project", json!({}));
    assert!(
        !failed && reply.contains("resume this conversation"),
        "{reply}"
    );
    assert!(world.state.project_manager().is_none());
}

fn in_chat(
    client: &mut McpClient,
    session: &str,
    name: &str,
    arguments: serde_json::Value,
) -> String {
    let id = client.send_request(
        "tools/call",
        json!({
            "name": name, "arguments": arguments, "_meta": {"ai.opencode/sessionID":session}
        }),
    );
    let (text, failed) = client.tool_result(id);
    assert!(!failed, "{text}");
    text
}

#[test]
#[ignore = "needs hc"]
fn a_background_service_leads_only_in_the_confirmed_chat_even_after_an_update() {
    use crate::mcp_client::{PROGRAM, program_at};

    let mut world = World::new();
    let bin = world.core.folder("bin");
    // The display and the tools run separately, as with OpenCode's service.
    let display = bin.join("opencode");
    std::fs::copy(bin.join("claude"), &display).unwrap();
    let started = world.core.rpc_call(
        "terminal.run",
        json!({
            "argv":[display], "cwd":world.project, "name":"cases", "no_notify":true
        }),
    );
    let address = started["address"].as_str().unwrap().to_owned();
    world.wait("the terminal shows the chat", |w| {
        let terminal = w.state.agent(&address)?;
        (terminal.status == AgentStatus::Idle && terminal.cli.as_deref() == Some("opencode"))
            .then_some(())
    });
    let file = bin.join("service-tools");
    let install = |days: u64| {
        let next = bin.join("next");
        std::fs::copy(PROGRAM, &next).unwrap();
        let built = std::time::UNIX_EPOCH + std::time::Duration::from_secs(days * 86400);
        std::fs::File::options()
            .append(true)
            .open(&next)
            .unwrap()
            .set_modified(built)
            .unwrap();
        std::fs::rename(next, &file).unwrap();
    };
    install(20_000);
    let connect = || {
        let mut command = world.core.in_project(program_at(&file), &world.project);
        command.env("HC_TERMINAL_ID", &address);
        McpClient::start_named(command, "OpenCode")
    };
    let mut client = connect();
    check_list(&mut client, "one", false);
    let waiting = in_chat(&mut client, "one", "lead_project", json!({}));
    assert!(
        waiting.contains("confirm in Intendo"),
        "{waiting} {started}"
    );
    let id = world.wait_need("the request to lead", |need| match need {
        Need::Permission(asked) if asked.tool == "lead_project" => Some(asked.id),
        _ => None,
    });
    assert!(world.state.project_manager().is_none());
    client.notifications.clear();
    world.answer_permission(id, true);
    world.wait("the user gave the chat the lead", |w| {
        (w.state.project_manager()?.address == address).then_some(())
    });
    client.wait_notification("notifications/tools/list_changed");
    check_list(&mut client, "one", true);
    check_list(&mut client, "two", false);
    let rules = in_chat(&mut client, "one", "my_work", json!({}));
    assert!(rules.contains("You are the project manager"), "{rules}");
    let other = in_chat(&mut client, "two", "my_work", json!({}));
    assert!(!other.contains("You are the project manager"), "{other}");

    client.notifications.clear();
    install(20_001);
    client.call("ping", json!({}));
    client.wait_notification("notifications/tools/list_changed");
    check_list(&mut client, "one", true);
    check_list(&mut client, "two", false);
    let proposal = plan(&[branch(
        "label",
        &[write_file("put", "Label", "label", "green")],
    )]);
    in_chat(&mut client, "one", "propose_plan", proposal.clone());
    let proposed = world.wait("the manager proposes", |w| w.state.plans.first().cloned());
    assert_eq!(proposed.by.address.as_ref(), Some(&address));

    // Ordinary assistants may propose their own plans, never replace the manager's.
    let mut another = proposal;
    another["title"] = json!("Other work");
    in_chat(&mut client, "two", "propose_plan", another);
    let other = world.wait("the second proposal", |w| {
        w.state
            .plans
            .iter()
            .find(|p| p.title == "Other work")
            .cloned()
    });
    assert!(other.by.address.is_none());
    world.approve(&proposed);
    world.wait_ready("label");

    let mut restarted = McpClient::start_named(world.core.program(&world.project), "OpenCode");
    let again = in_chat(&mut restarted, "one", "lead_project", json!({}));
    assert!(again.contains("confirm in Intendo"), "{again}");
}

#[test]
#[ignore = "needs hc"]
fn chats_from_another_folder_work_together_on_a_project() {
    let mut world = World::new();
    let outside = world.core.folder("home/projects");
    let first = chat_in(&mut world, &outside, "one", "claude");
    let second = chat_in(&mut world, &outside, "two", "opencode");
    let project = world.project.display().to_string();

    let lead = format!("lead_project {}", json!({ "folder": project }));
    let waiting = ask(&mut world, &first, &lead);
    assert!(waiting.contains("do not lead yet"), "{waiting}");
    allow(&mut world, "lead_project");
    world.wait("it leads", |w| {
        (w.state.project_manager()?.address == first).then_some(())
    });
    let part = json!({"agent": second, "name": "bug fixer", "part": "Fixes what others find"});
    let waiting = ask(&mut world, &first, &format!("name_agent {part}"));
    assert!(waiting.contains("is in another project"), "{waiting}");
    allow(&mut world, "name_agent");
    world.wait("it joined", |w| {
        (w.state.agent(&second)?.name == "bug fixer").then_some(())
    });

    let reply = json!({"id": 1, "text": "It was the clock."});
    let task = json!({"agent": "bug fixer", "task": format!("Find it.\n> call reply {reply}")});
    ask(&mut world, &first, &format!("ask_agent {task}"));
    world.wait("the answer came", |w| {
        let request = w.state.requests.first()?;
        (!request.outcome.is_open()).then_some(())
    });
    let answer = ask(&mut world, &first, "check_request {\"id\":1}");
    assert!(answer.contains("It was the clock."), "{answer}");
    let decision = json!({"fact": "Prices are in cents.", "users_words": "none"});
    ask(&mut world, &first, &format!("remember {decision}"));

    world.kill_hub();
    world.start_hub();
    world.wait("both are still there", |w| {
        (w.state.project_manager()?.address == first && w.state.agent(&second)?.has_tools)
            .then_some(())
    });
    let work = ask(&mut world, &second, "my_work");
    assert!(
        work.contains("You are called bug fixer here.")
            && work.contains("though you run in")
            && work.contains("home/projects. Its history")
            && work.contains("Prices are in cents."),
        "{work}"
    );
    let third = own_chat(&mut world, "three", "claude");
    assert!(ask(&mut world, &third, "my_work").contains("Prices are in cents."));
}

fn allow(world: &mut World, tool: &str) {
    let id = world.wait_need("the user is asked", |need| match need {
        Need::Permission(asked) if asked.tool == tool => Some(asked.id),
        _ => None,
    });
    world.answer_permission(id, true);
}
