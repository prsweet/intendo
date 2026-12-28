use agent_hub_client::{AnswerPermission, LeadProject, Need, Seat, Tell};

use super::*;
use crate::core::chats::Link;
use crate::core::directory::Starter;
use crate::core::seats::SESSION_LABEL;

fn chat(world: &mut World, address: &str) -> Caller {
    world.core.tools_connected(address, world.now_ms);
    world
        .core
        .terminal_changed(record(&world.root, address, "idle"), world.now_ms);
    Caller::Agent(address.into())
}

fn request(world: &mut World, caller: &Caller) -> u64 {
    assert!(
        world
            .core
            .lead_project(caller, &LeadProject::default(), world.now_ms)
            .unwrap()
            .is_some()
    );
    let project = world.core.project_state(Path::new(&world.root));
    let Caller::Agent(address) = caller else {
        panic!("a chat")
    };
    let AgentStatus::NeedsUser(Need::Permission(permission)) =
        &project.agent(address).unwrap().status
    else {
        panic!("a permission")
    };
    permission.id
}

#[test]
fn a_chat_keeps_its_seat_on_restart_and_its_terminal_after_giving_it_up() {
    let mut world = World::new();
    let first = Caller::Agent(USER_AGENT.into());
    let second = chat(&mut world, "second");
    assert!(
        world
            .core
            .lead_project(&first, &LeadProject::default(), world.now_ms)
            .unwrap()
            .is_none()
    );
    world.replace_hub();
    assert_eq!(world.core.seat_of(USER_AGENT), Some(Seat::ProjectManager));
    // It was connected again, and asks as it did before.
    assert!(world.may::<LeadProject>(&first).is_ok());
    let again = world
        .core
        .lead_project(&first, &LeadProject::default(), world.now_ms);
    assert_eq!(again.unwrap(), None);
    let id = request(&mut world, &second);
    assert_eq!(request(&mut world, &second), id);
    assert_eq!(world.core.seat_of("second"), None);
    let yes = AnswerPermission { id, allow: true };
    assert_refused(world.may::<AnswerPermission>(&second), "only the user");
    world.core.answer_permission(yes, world.now_ms).unwrap();
    world.settle();
    world.replace_hub();
    assert_eq!(world.core.seat_of("second"), Some(Seat::ProjectManager));
    assert_eq!(world.core.seat_of(USER_AGENT), None);
    assert!(world.core.terminals.contains_key(USER_AGENT));
    assert!(world.may::<LeadProject>(&first).is_ok());
    assert!(world.may::<Tell>(&first).is_err());
}

#[test]
fn a_refusal_expiry_or_a_different_manager_leaves_the_chat_alone() {
    let mut world = World::new();
    let first = Caller::Agent(USER_AGENT.into());
    world
        .core
        .lead_project(&first, &LeadProject::default(), world.now_ms)
        .unwrap();
    let second = chat(&mut world, "second");
    let third = chat(&mut world, "third");
    let id = request(&mut world, &second);
    let no = AnswerPermission { id, allow: false };
    world.core.answer_permission(no, world.now_ms).unwrap();
    assert_eq!(world.core.seat_of(USER_AGENT), Some(Seat::ProjectManager));
    let stale = request(&mut world, &second);
    let yes = |id| AnswerPermission { id, allow: true };
    let id = request(&mut world, &third);
    world.core.answer_permission(yes(id), world.now_ms).unwrap();
    assert!(
        world
            .core
            .answer_permission(yes(stale), world.now_ms)
            .is_err()
    );
    let id = request(&mut world, &second);
    world.now_ms += 600_000;
    assert!(world.core.answer_permission(yes(id), world.now_ms).is_err());
    assert_eq!(world.core.seat_of("third"), Some(Seat::ProjectManager));
}

#[test]
fn neither_a_writer_nor_a_chat_at_a_reused_address_gets_the_seat() {
    let (mut world, _) = super::sentences::approved(false, vec![writes("api", None)]);
    let writer = Caller::Agent(world.address_of("pr-1-api"));
    assert!(
        world
            .core
            .lead_project(&writer, &LeadProject::default(), world.now_ms)
            .is_err()
    );
    let first = Caller::Agent(USER_AGENT.into());
    world
        .core
        .lead_project(&first, &LeadProject::default(), world.now_ms)
        .unwrap();
    world
        .core
        .terminal_updated(USER_AGENT, world.now_ms, |r| r.created_ms += 1);
    assert_eq!(world.core.seat_of(USER_AGENT), None);
}

#[test]
fn only_who_leads_takes_the_news_about_the_user() {
    let mut world = World::new();
    let other = chat(&mut world, "other");
    let leader = Caller::Agent(USER_AGENT.into());
    world
        .core
        .lead_project(&leader, &LeadProject::default(), world.now_ms)
        .unwrap();
    let project = world.core.project_state(Path::new(&world.root)).project;
    world.core.user_did(&project, "The user merged it.".into());
    let mut hears = |caller| world.core.hear_user(caller).unwrap();
    assert!(hears(&other).is_empty());
    assert_eq!(hears(&leader), ["The user merged it."]);
    assert!(hears(&leader).is_empty());
}

#[test]
fn a_cli_known_only_through_mcp_can_ask_without_being_typed_into() {
    let mut world = World::new();
    let first = Caller::Agent(USER_AGENT.into());
    world
        .core
        .lead_project(&first, &LeadProject::default(), world.now_ms)
        .unwrap();
    let second = chat(&mut world, "unknown");
    world
        .core
        .terminal_updated("unknown", world.now_ms, |r| r.status = None);
    let id = request(&mut world, &second);
    world
        .core
        .answer_permission(AnswerPermission { id, allow: true }, world.now_ms)
        .unwrap();
    world.settle();
    let project = world.core.project_state(Path::new(&world.root));
    assert_eq!(project.project_manager().unwrap().address, "unknown");
    assert!(world.typed_to("unknown").is_empty());
}

#[test]
fn only_the_user_ends_a_chat_that_has_led() {
    let mut world = World::new();
    let first = Caller::Agent(USER_AGENT.into());
    let second = chat(&mut world, "second");
    world.core.terminal_updated(USER_AGENT, world.now_ms, |r| {
        r.parent = Some("second".into())
    });
    world
        .core
        .lead_project(&first, &LeadProject::default(), world.now_ms)
        .unwrap();
    let name = world.core.terminals[USER_AGENT].party().name;
    assert!(world.core.stop(&second, &name).is_err());
    assert!(!world.core.terminals[USER_AGENT].is_ending);
    world.core.effects.clear();
    world.core.stop(&Caller::Editor, USER_AGENT).unwrap();
    let ends = |effect: &Effect| matches!(effect, Effect::End(address) if address == USER_AGENT);
    assert!(world.core.effects.iter().any(ends));
}

fn display(world: &mut World, address: &str, title: &str) {
    let mut terminal = record(&world.root, address, "idle");
    terminal.title = title.into();
    terminal.foreground = Some(Foreground {
        name: "opencode".into(),
        ..Foreground::default()
    });
    world.core.terminal_changed(terminal, world.now_ms);
}

fn service() -> Caller {
    outside("OpenCode", None)
}

fn from_chat(name: &str) -> Caller {
    outside("OpenCode", Some(name))
}

fn outside(cli: &str, chat: Option<&str>) -> Caller {
    Caller::Assistant {
        name: cli.into(),
        directory: ROOT.into(),
        chat: chat.map(conversation),
    }
}

fn conversation(name: &str) -> agent_hub_client::Chat {
    agent_hub_client::Chat {
        program: "first".into(),
        conversation: Some(name.into()),
    }
}

fn lead(world: &mut World, choice: Option<&str>) -> String {
    world
        .core
        .lead_project(
            &from_chat("one"),
            &LeadProject {
                terminal: choice.map(str::to_owned),
                folder: None,
            },
            world.now_ms,
        )
        .unwrap()
        .unwrap()
}

fn card(world: &mut World, address: &str) -> agent_hub_client::Permission {
    let project = world.core.project_state(Path::new(ROOT));
    match &project.agent(address).unwrap().status {
        AgentStatus::NeedsUser(Need::Permission(permission)) => permission.clone(),
        status => panic!("wanted the permission card, got {status:?}"),
    }
}

#[test]
fn a_service_may_only_choose_a_live_free_display_of_its_cli_in_its_project() {
    let mut world = World::new();
    for (address, title) in [
        ("other", "Other CLI"),
        ("owned", "Another agent's"),
        ("gone", "Finished"),
        ("away", "Elsewhere"),
    ] {
        display(&mut world, address, title);
    }
    world.core.terminal_updated("other", world.now_ms, |r| {
        r.foreground.as_mut().unwrap().name = "codex".into()
    });
    world.core.terminal_updated("owned", world.now_ms, |r| {
        r.parent = Some("t1".into());
        r.labels.extend([Starter::Agent("t1".into()).label()]);
    });
    world
        .core
        .terminal_updated("gone", world.now_ms, |r| r.state = "finished".into());
    world
        .core
        .terminal_updated("away", world.now_ms, |r| r.cwd = "/elsewhere".into());
    assert!(lead(&mut world, None).contains("resume this conversation"));
    display(&mut world, "t2", "Cases");
    display(&mut world, "t3", "Buttons");
    // The user chose a CLI in the app, left it and started another chat there.
    world.core.terminal_updated("t3", world.now_ms, |r| {
        r.labels.extend([Starter::User.label()]);
        r.labels.insert(SESSION_LABEL.into(), "7".into());
    });
    for choice in [None, Some("owned"), Some("t9")] {
        let choices = lead(&mut world, choice);
        assert!(
            choices.contains("t2  Cases") && choices.contains("t3  Buttons"),
            "{choices}"
        );
        assert_eq!(choices.lines().count(), 3);
        assert!(world.core.permissions.is_empty());
    }
    assert!(lead(&mut world, Some("t2")).contains("confirm in Intendo"));
    let permission = card(&mut world, "t2");
    assert!(permission.detail.contains("Cases"));
    assert_eq!(world.core.seat_of("t2"), None);
    let no = AnswerPermission {
        id: permission.id,
        allow: false,
    };
    world.core.answer_permission(no, world.now_ms).unwrap();
    assert!(world.core.chat_terminals(&service(), "first").is_empty());
    assert_eq!(world.core.seat_of("t2"), None);
}

#[test]
fn a_single_display_still_needs_a_yes_and_belongs_to_that_chat_alone() {
    let mut world = World::new();
    display(&mut world, "t2", "New chat");
    assert!(lead(&mut world, None).contains("confirm in Intendo"));
    assert!(card(&mut world, "t2").detail.contains("“New chat”"));
    // CLIs name a new chat after its first message, which can be this one.
    world
        .core
        .title_changed("t2", "Lead the project".into(), world.now_ms);
    assert!(card(&mut world, "t2").detail.contains("“Lead the project”"));
    assert_eq!(world.core.seat_of("t2"), None);
    allow(&mut world, "t2");
    world.replace_hub();
    assert_eq!(identity(&mut world, "one"), Caller::Agent("t2".into()));
    assert_eq!(identity(&mut world, "two"), from_chat("two"));
    assert_eq!(world.core.caller_of_chat(service(), None), service());
    world
        .core
        .terminal_updated("t2", world.now_ms, |r| r.created_ms += 1);
    assert_eq!(identity(&mut world, "one"), from_chat("one"));
}

#[test]
fn whoever_led_before_an_update_still_does() {
    let mut world = World::new();
    display(&mut world, "t2", "Cases");
    world
        .core
        .terminal_updated("t2", world.now_ms, |r| r.created_ms = 7);
    lead(&mut world, None);
    allow(&mut world, "t2");
    // As it was written down before other chats than those that lead were known.
    let mut saved = serde_json::to_value(&world.core.hub).unwrap();
    let link = saved["chats"]["t2"].as_object_mut().unwrap();
    assert!(link.remove("created_ms").is_some());
    world.core.hub = serde_json::from_value(saved).unwrap();
    world.replace_hub();
    let caller = identity(&mut world, "one");
    assert_eq!(caller, Caller::Agent("t2".into()));
    assert!(world.core.adopted_manager(&caller));
}

fn identity(world: &mut World, name: &str) -> Caller {
    world
        .core
        .caller_of_chat(service(), Some(conversation(name)))
}

#[test]
fn a_chat_replaces_and_changes_only_what_it_proposed_itself() {
    let mut world = World::new();
    let propose = |world: &mut World, name: &str| {
        let proposal = ProposePlan {
            title: name.into(),
            asked: String::new(),
            why_team: String::new(),
            branches: vec![branch("pr-1", false, vec![writes("api", None)])],
        };
        let plan = world.core.propose(&from_chat(name), proposal, world.now_ms);
        plan.unwrap().id
    };
    let first = propose(&mut world, "one");
    let other = propose(&mut world, "two");
    let state = |world: &World, id| world.core.plan(id).unwrap().state.clone();
    assert_eq!(state(&world, first), PlanState::Proposed);
    let again = propose(&mut world, "one");
    assert_eq!(state(&world, first), PlanState::Cancelled);
    assert_eq!(state(&world, other), PlanState::Proposed);

    world.approve(again);
    let change = |world: &mut World, name: &str| {
        let change = ChangePlan {
            id: again,
            asked: String::new(),
            why: "It is not needed".into(),
            branches: vec![branch("pr-1", false, vec![writes("web", None)])],
        };
        world
            .core
            .change_plan(&from_chat(name), change, world.now_ms)
            .is_ok()
    };
    assert!(!change(&mut world, "two"));
    assert!(change(&mut world, "one"));

    // The plan is still its own once it is known in which terminal it is.
    display(&mut world, "t2", "Cases");
    let link = Link {
        chat: conversation("one"),
        project: Project::of(Path::new(ROOT)).id().into(),
        cli: "OpenCode".into(),
        created_ms: world.core.terminals["t2"].record.created_ms,
    };
    world.core.link("t2", link);
    let caller = identity(&mut world, "one");
    assert_eq!(caller, Caller::Agent("t2".into()));
    let known = world.core.recall(&caller, world.now_ms).unwrap().join("\n");
    assert!(known.contains(&format!("plan {again}")), "{known}");
    let change = ChangePlan {
        id: again,
        asked: String::new(),
        why: "One more".into(),
        branches: vec![branch("pr-2", false, vec![writes("docs", None)])],
    };
    let changed = world.core.change_plan(&caller, change, world.now_ms);
    assert!(changed.is_ok(), "{changed:?}");
}

fn allow(world: &mut World, address: &str) {
    let yes = AnswerPermission {
        id: card(world, address).id,
        allow: true,
    };
    world.core.answer_permission(yes, world.now_ms).unwrap();
}

#[test]
fn a_terminal_with_tools_of_its_own_speaks_for_itself() {
    let mut world = World::new();
    display(&mut world, "t2", "Cases");
    lead(&mut world, None);
    allow(&mut world, "t2");
    assert_eq!(identity(&mut world, "one"), Caller::Agent("t2".into()));

    world.core.speaks_for_itself("t2");
    world.core.tools_connected("t2", world.now_ms);
    assert_eq!(identity(&mut world, "one"), from_chat("one"));
    assert!(world.core.adopted_manager(&Caller::Agent("t2".into())));
    assert!(lead(&mut world, None).contains("resume this conversation"));
    assert!(lead(&mut world, Some("t2")).contains("resume this conversation"));
}

#[test]
fn an_expired_service_cannot_take_the_lead_on_a_late_yes() {
    let mut world = World::new();
    display(&mut world, "t2", "Cases");
    world.core.terminal_updated("t2", world.now_ms, |r| {
        r.foreground.as_mut().unwrap().name = "codex".into()
    });
    let caller = outside("codex-mcp-client", Some("thread"));
    world
        .core
        .lead_project(&caller, &LeadProject::default(), world.now_ms)
        .unwrap();
    let id = card(&mut world, "t2").id;
    world.core.service_left("first", world.now_ms);
    let yes = AnswerPermission { id, allow: true };
    assert!(world.core.answer_permission(yes, world.now_ms).is_err());
    assert_eq!(world.core.seat_of("t2"), None);
}
