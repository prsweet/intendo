//! The same conversation before and after a change to what it remembers.

use agent_hub_client::{AgentChoice, AgentProgram, Role, StartAgent};
use serde_json::json;

use crate::mcp_client::McpClient;
use crate::orders::{branch, led_branch, plan, write, write_file};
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
    if role == Role::ProjectManager {
        let work = plan(&[branch(
            "lighting",
            &[write("sign", "The sign", &[first.into()])],
        )]);
        world.say(&address, &format!("> call propose_plan {work}"));
        world.wait("a plan is proposed", |world| {
            world.state.plans.first().map(|_| ())
        });
    }
    world.say(&address, concat!(
        "> call remember {\"fact\":\"\",\"instead_of\":\"Try Tuesday\",\"about\":\"yourself\",\"users_words\":\"none\"}\n",
        "> call remember {\"fact\":\"Use blue\",\"instead_of\":\"Use green\",\"about\":\"project\",\"users_words\":\"blue\"}\n",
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
        assert!(
            !before.contains("The work") && after.contains("The work"),
            "{after}"
        );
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
fn an_outside_chat_shares_what_is_known_and_nothing_of_a_saved_agents_own() {
    let world = World::new();
    let project = world.core.folder("home/projects/shop");
    let private = world.core.folder("home/projects/shop/agents/writer");
    let decided = "- Use green (decided by the user, 2026-12-27: \"green\")\n";
    std::fs::write(project.join("memory.md"), decided).unwrap();
    std::fs::write(private.join("memory.md"), "- Try Tuesday\n").unwrap();
    let mut outside = McpClient::start(world.core.program(&world.project));
    let (known, is_error) = outside.call_tool("my_work", json!({}));
    assert!(!is_error, "{known}");
    assert!(known.contains(decided.trim()), "{known}");
    assert!(!known.contains("Tuesday"), "{known}");

    let fact =
        json!({ "fact": "Use blue", "instead_of": "Use green", "users_words": "blue, please" });
    let (answer, is_error) = outside.call_tool("remember", fact);
    assert!(!is_error, "{answer}");
    let kept = std::fs::read_to_string(project.join("memory.md")).unwrap();
    assert!(
        kept.starts_with("- Use blue (decided by the user, "),
        "{kept}"
    );
    assert_eq!(kept.lines().count(), 1, "{kept}");

    let private = json!({ "fact": "Mine", "about": "yourself", "users_words": "none" });
    let (answer, is_error) = outside.call_tool("remember", private);
    assert!(is_error, "{answer}");
}

#[test]
#[ignore = "needs hc"]
fn a_fact_is_told_with_what_is_not_in_the_code_any_more() {
    let mut world = World::new();
    let project = world.core.folder("home/projects/shop");
    let facts = "- The icon is [►], see icons.txt\n- Mail is off\n";
    std::fs::write(project.join("memory.md"), facts).unwrap();
    world.commit("icons.txt", "[►]\n", "Draw an icon");
    let mut outside = McpClient::start(world.core.program(&world.project));
    let mut known = || {
        let (known, is_error) = outside.call_tool("my_work", json!({}));
        assert!(!is_error, "{known}");
        known
    };
    assert!(known().contains(facts.trim()));

    let step = write_file("icon", "Draw another icon", "icons.txt", "[>]");
    let proposed = world.propose(plan(&[branch("icons", &[step])]));
    world.approve(&proposed);
    world.wait_ready("icons");
    world.merge(&proposed, "icons");
    let told = |known: &str| known.contains("Not in the code any more: `[►]` since ");
    let has_told = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        told(&known())
    });
    assert!(has_told, "{}\n{}", known(), world.report());

    // Whoever starts from here on is told it without asking.
    world
        .call(StartAgent {
            directory: Some(world.project.clone()),
            program: AgentProgram::Agent(AgentChoice::saved("looker")),
            message: Some("> call my_work".into()),
            ..Default::default()
        })
        .unwrap();
    world.wait("somebody new starts", |world| {
        world.answers(Role::Solo.id(), "call my_work").pop()
    });
    let sessions = world.core.hub().directory().join("sessions");
    let is_told_at_start = std::fs::read_dir(sessions).unwrap().any(|entry| {
        let instructions = entry.unwrap().path().join("instructions.md");
        std::fs::read_to_string(instructions).is_ok_and(|text| told(&text))
    });
    assert!(is_told_at_start);

    let taken_back = json!({
        "fact": "The icon is [>], see icons.txt",
        "instead_of": "The icon is [►], see icons.txt",
        "users_words": "none",
    });
    let (answer, is_error) = outside.call_tool("remember", taken_back);
    assert!(!is_error, "{answer}");
    let (known, _) = outside.call_tool("my_work", json!({}));
    assert!(known.contains("[>]") && !told(&known), "{known}");
}
