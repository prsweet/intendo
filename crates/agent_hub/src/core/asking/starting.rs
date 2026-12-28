//! Agents that are started for a request, and what they are told first.

use super::*;

#[test]
fn a_queued_introduction_does_not_keep_the_hub_alive_while_herdr_is_gone() {
    let mut world = World::new(&[("t1", "orc")]);
    world.save_agent("reviewer", "You review.");
    world.ask("t1", "reviewer", "Review a").unwrap();
    world.launch("t2");
    assert!(!world.core.is_all_saved());
    assert!(world.core.is_needed());
    let records = world
        .core
        .terminals
        .values()
        .map(|terminal| terminal.record.clone())
        .collect();
    world.core.herdr_disconnected();
    assert!(!world.core.is_needed());
    world.core.herdr_connected(records, world.now_ms);
    assert!(world.core.is_needed());
    world.core.tools_connected("t2", world.now_ms);
    world.stops("t2");
    assert!(world.typed_text().starts_with("You review.\n\nReview a"));
}

#[test]
fn a_saved_agent_is_started_once_and_gets_its_role_first() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "other")]);
    world.save_agent("reviewer", "You review.");
    let first = world.ask("t1", "Reviewer", "Review a").unwrap();
    world.ask("t2", "reviewer", "Review b").unwrap();
    let launch = world.launch("t3");
    assert_eq!(launch.program, Program::Command("claude".into()));
    assert_eq!(launch.parent.as_deref(), Some("t1"));
    assert_eq!(launch.directory.as_deref(), Some(Path::new(PROJECT)));
    let to = &world.core.request(first).unwrap().to;
    assert_eq!(to.address.as_deref(), Some("t3"));

    // It may be asking whether to trust the folder.
    world.pass(600_000);
    assert_eq!(world.typed(), []);

    // Ready for input, but its tools are not there yet.
    let now_ms = world.now_ms;
    world.update("t3", |record| {
        record.status = Some("idle".into());
        record.status_ms = Some(now_ms);
    });
    world.pass(1_000);
    assert_eq!(world.typed(), []);
    world.core.tools_connected("t3", world.now_ms);
    let text = world.typed_text();
    assert!(text.starts_with("You review.\n\nReview a"), "{text}");

    world.works("t3");
    world.reply("t3", first, "Fine").unwrap();
    world.stops("t3");
    assert!(world.typed_text().starts_with("Review b"));
}

#[test]
fn an_agent_without_our_tools_starts_after_a_moment() {
    let mut world = World::new(&[("t1", "orc")]);
    world.save_agent("reviewer", "");
    world.ask("t1", "reviewer", "Review a").unwrap();
    world.launch("t3");
    let now_ms = world.now_ms;
    world.update("t3", |record| {
        record.status = Some("idle".into());
        record.status_ms = Some(now_ms);
    });
    assert_eq!(world.core.wake_ms(), Some(now_ms + 5_000));
    world.pass(5_000);
    assert!(world.typed_text().starts_with("Review a"));
}

#[test]
fn a_failed_start_ends_every_request_for_it() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "other")]);
    world.save_agent("reviewer", "");
    let ids = ["t1", "t2"].map(|from| world.ask(from, "reviewer", "Review").unwrap());
    let (id, _) = world.launches().remove(0);
    world.core.launched(
        id,
        Err(NotLaunched::Refused("no such folder".into())),
        world.now_ms,
    );
    for id in ids {
        assert!(matches!(world.outcome(id), Outcome::Failed { .. }));
    }
    assert!(!world.core.is_needed());
}

fn start_after_builder() -> World {
    let mut world = World::new(&[("t1", "builder")]);
    world.works("t1");
    let start = StartAgent {
        directory: Some(PROJECT.into()),
        program: AgentProgram::Command("claude".into()),
        message: Some("Test what was built".into()),
        after: Some("t1".into()),
        ..Default::default()
    };
    world
        .core
        .start(&Caller::Editor, start, world.now_ms)
        .unwrap();
    world
}

#[test]
fn a_late_launch_reply_cannot_give_a_first_message_to_another_terminal() {
    let mut world = start_after_builder();
    let (ticket, _) = world.launches().remove(0);
    let mut original = claude("t2", "tester");
    original.created_ms = world.now_ms;
    world.pass(1);
    let mut other = claude("t2", "other");
    other.created_ms = world.now_ms;
    world.core.terminal_changed(other, world.now_ms);
    let launched = Launched {
        record: original,
        has_message: false,
        resumed: false,
    };
    world.core.launched(ticket, Ok(launched), world.now_ms);
    assert!(world.core.take_effects(world.now_ms).iter().any(|effect| {
        matches!(effect, Effect::Answer(id, Err(reason)) if *id == ticket && reason.contains("list_agents"))
    }));
    world.stops("t1");
    world.pass(60_000);
    assert_eq!(world.typed(), []);
}

#[test]
fn a_first_message_does_not_follow_a_reused_address() {
    let mut world = start_after_builder();
    world.launch("t2");
    world.core.tools_connected("t2", world.now_ms);
    world.stops("t2");
    world.core.herdr_disconnected();
    world.pass(1);
    let builder = world.core.terminals["t1"].record.clone();
    let mut other = claude("t2", "other");
    other.created_ms = world.now_ms;
    world
        .core
        .herdr_connected(vec![builder, other], world.now_ms);
    world.stops("t1");
    world.pass(60_000);
    assert_eq!(world.typed(), []);
    let project = world.core.project_state(Path::new(PROJECT));
    assert_eq!(project.agent("t2").unwrap().waits_for, None);
}

#[test]
fn a_first_message_waits_for_the_agent_before_it() {
    let mut world = start_after_builder();
    world.launch("t2");
    world.core.tools_connected("t2", world.now_ms);
    world.works("t2");
    world.stops("t2");
    world.pass(60_000);
    assert_eq!(world.typed(), []);
    let waits_for = |world: &mut World| {
        let agents = world.core.project_state(Path::new(PROJECT)).agents;
        let started = agents.into_iter().find(|agent| agent.address == "t2");
        started.unwrap().waits_for
    };
    assert_eq!(waits_for(&mut world).as_deref(), Some("t1"));
    world.stops("t1");
    assert_eq!(world.typed_text(), "Test what was built");
    assert_eq!(waits_for(&mut world), None);
}

#[test]
fn a_program_that_nobody_knows_gets_its_message_once_it_had_time_to_start() {
    let mut world = World::new(&[]);
    let start = StartAgent {
        directory: Some(PROJECT.into()),
        program: AgentProgram::Command("ollama run llama3".into()),
        message: Some("Say hi".into()),
        ..Default::default()
    };
    world
        .core
        .start(&Caller::Editor, start, world.now_ms)
        .unwrap();
    let launch = world.launch("t1");
    assert_eq!(launch.program, Program::Command("ollama run llama3".into()));
    world.update("t1", |record| {
        record.foreground = Some(Foreground {
            name: "ollama".into(),
            ..Default::default()
        });
    });
    assert_eq!(world.typed(), []);
    world.pass(5_000);
    assert_eq!(world.typed_text(), "Say hi");
}

#[test]
fn a_cli_that_reports_nothing_gets_its_message_with_its_start() {
    let mut world = World::new(&[]);
    let start = StartAgent {
        directory: Some(PROJECT.into()),
        program: AgentProgram::Cli {
            id: "pi".into(),
            model: None,
            effort: None,
        },
        message: Some("Say hi".into()),
        ..Default::default()
    };
    world
        .core
        .start(&Caller::Editor, start, world.now_ms)
        .unwrap();
    let launch = world.launch("t1");
    assert_eq!(launch.message.as_deref(), Some("Say hi"));
    world.update("t1", |record| {
        record.foreground = Some(Foreground {
            name: "pi".into(),
            argv: vec!["pi".into()],
            ..Default::default()
        });
    });
    world.pass(60_000);
    assert_eq!(world.typed(), []);
}
