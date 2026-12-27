use agent_hub_client::{AgentProgram, AgentStatus, Need, StartAgent};
use serde_json::json;

use crate::mcp_client::McpClient;
use crate::orders::{branch, plan, write_file};
use crate::stand_in::journal;
use crate::world::World;

fn connect(world: &World, address: &str) -> McpClient {
    let mut program = world.core.program(&world.project);
    program.env("HC_TERMINAL_ID", address);
    McpClient::start(program)
}

fn own_chat(world: &mut World, name: &str) -> (String, McpClient) {
    let started = world
        .call(StartAgent {
            directory: Some(world.project.clone()),
            name: Some(name.into()),
            program: AgentProgram::Cli {
                id: "claude".into(),
                model: None,
                effort: None,
            },
            ..StartAgent::default()
        })
        .unwrap();
    let address = started.address;
    world.wait("the user's chat is open", |w| {
        let agent = w.state.agent(&address)?;
        (agent.has_tools && agent.status == AgentStatus::Idle).then_some(())
    });
    let mut client = connect(world, &address);
    check_list(&mut client, false);
    (address, client)
}

fn check_list(client: &mut McpClient, leads: bool) {
    let listed = client.call("tools/list", json!({}));
    let has = |name: &str| {
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == name)
    };
    assert_eq!(has("lead_project"), !leads);
    assert_eq!(has("my_work"), leads);
    assert_eq!(has("try_out"), leads);
    assert!(has("reply"));
}

#[test]
#[ignore = "needs hc"]
fn an_existing_chat_leads_plans_hands_over_and_still_answers() {
    let mut world = World::new();
    let folder = world.core.folder("home/projects/shop");
    std::fs::write(folder.join("manager.md"), "Keep each order separate.").unwrap();
    let (first, mut original) = own_chat(&mut world, "one");
    let (reply, failed) = original.call_tool("lead_project", json!({}));
    assert!(
        !failed
            && reply.contains("You are the project manager")
            && reply.contains("Keep each order separate."),
        "{reply}"
    );
    original.wait_notification("notifications/tools/list_changed");
    check_list(&mut original, true);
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
    let mut resumed = connect(&world, &first);
    check_list(&mut resumed, true);
    let (rules, failed) = resumed.call_tool("my_work", json!({}));
    assert!(
        !failed && rules.contains("Keep each order separate.") && rules.contains("The work"),
        "{rules}"
    );

    let (second, mut next) = own_chat(&mut world, "two");
    let (waiting, failed) = next.call_tool("lead_project", json!({}));
    assert!(!failed && waiting.contains("do not lead yet"), "{waiting}");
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
    next.wait_notification("notifications/tools/list_changed");
    resumed.wait_notification("notifications/tools/list_changed");
    check_list(&mut next, true);
    check_list(&mut resumed, false);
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
