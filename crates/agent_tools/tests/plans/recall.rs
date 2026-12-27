//! The same conversation before and after a change to what it remembers.

use agent_hub_client::{AgentChoice, AgentProgram, Role, StartAgent};
use serde_json::json;

use crate::mcp_client::McpClient;
use crate::orders::{branch, led_branch, plan, write};
use crate::world::World;

#[test]
#[ignore = "needs hc"]
fn a_writer_recalls_current_facts() {
    recall(Role::Writer, "writer");
}

#[test]
#[ignore = "needs hc"]
fn a_branch_manager_recalls_current_facts() {
    recall(Role::BranchManager, "lead");
}

#[test]
#[ignore = "needs hc"]
fn a_saved_agent_outside_a_plan_recalls_current_facts() {
    recall(Role::Solo, "looker");
}

#[test]
#[ignore = "needs hc"]
fn the_project_manager_keeps_its_planning_rules_and_recalls_current_facts() {
    recall(Role::ProjectManager, "manager");
}

fn recall(role: Role, name: &str) {
    let mut world = World::new();
    let project = world.core.folder("home/projects/shop");
    let private = world
        .core
        .folder(&format!("home/projects/shop/agents/{name}"));
    std::fs::write(project.join("memory.md"), "- Use green\n- Keep this\n").unwrap();
    std::fs::write(private.join("memory.md"), "- Try Tuesday\n").unwrap();
    let first = "call my_work";
    if role == Role::ProjectManager {
        std::fs::write(project.join("manager.md"), "Always plan in pairs").unwrap();
        let manager = world.start_manager();
        world.say(&manager, &format!("> {first}"));
    } else if role == Role::Solo {
        world
            .call(StartAgent {
                directory: Some(world.project.clone()),
                program: AgentProgram::Agent(AgentChoice::saved(name)),
                message: Some(format!("> {first}")),
                ..Default::default()
            })
            .unwrap();
    } else {
        let work = if role == Role::BranchManager {
            led_branch("lighting", &[first.into()])
        } else {
            branch("lighting", &[write("sign", "The sign", &[first.into()])])
        };
        let proposed = world.propose(plan(&[work]));
        world.approve(&proposed);
    }
    let (address, before) = world.wait("the first recall", |world| {
        let answer = world.answers(role.id(), first).into_iter().next()?;
        let (address, _) = world.journals().into_iter().find(|(_, entries)| {
            entries
                .first()
                .is_some_and(|entry| entry["role"] == role.id())
        })?;
        Some((address, answer))
    });
    let sessions = world.core.hub().directory().join("sessions");
    let launch = std::fs::read_dir(sessions)
        .unwrap()
        .map(|entry| {
            let folder = entry.unwrap().path();
            std::fs::read_to_string(folder.join("instructions.md")).unwrap()
        })
        .find(|text| text.contains("Try Tuesday"))
        .expect("this agent's instructions");
    assert!(before.contains(&launch), "{before}");
    for fact in ["Use green", "Try Tuesday", "Keep this"] {
        assert_eq!(before.matches(fact).count(), 1, "{before}");
    }
    world.say(&address, concat!(
        "> call remember {\"fact\":\"\",\"instead_of\":\"Try Tuesday\",\"about\":\"yourself\"}\n",
        "> call remember {\"fact\":\"Use blue\",\"instead_of\":\"Use green\",\"about\":\"project\"}\n",
        "> call my_work",
    ));
    let after = world.wait("the second recall", |world| {
        world.answers(role.id(), first).into_iter().nth(1)
    });
    let changes = world.answers(role.id(), "call remember");
    assert_eq!(changes.len(), 2);
    assert!(
        changes.iter().any(|reply| reply.contains("Nobody")),
        "{changes:?}"
    );
    assert!(after.contains("Use blue"), "{changes:?}\n{after}");
    assert!(
        !after.contains("Use green") && !after.contains("Try Tuesday"),
        "{changes:?}\n{after}"
    );
    for fact in ["Use blue", "Keep this"] {
        assert_eq!(after.matches(fact).count(), 1, "{after}");
    }
    assert!(after.contains(role.instructions().trim()), "{after}");
    if role == Role::ProjectManager {
        assert!(after.contains("Always plan in pairs"), "{after}");
    }
    if role == Role::BranchManager {
        assert!(
            after.contains("The folder of a step is beside yours"),
            "{after}"
        );
    }
}

#[test]
#[ignore = "needs hc"]
fn an_outside_chat_has_no_access_to_saved_agents_facts() {
    let world = World::new();
    let mut outside = McpClient::start(world.core.program(&world.project));
    let listed = outside.call("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["name"] == "list_agents"));
    for name in ["my_work", "remember"] {
        assert!(!tools.iter().any(|tool| tool["name"] == name));
        let reply = outside.call("tools/call", json!({"name": name, "arguments": {}}));
        assert!(
            reply.get("error").is_some() || reply["result"]["isError"] == true,
            "{reply}"
        );
    }
}
