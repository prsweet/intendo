use agent_hub_client::{AnswerPermission, Need, Seat, Tool};

use super::*;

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
            .lead_project(caller, world.now_ms)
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
            .lead_project(&first, world.now_ms)
            .unwrap()
            .is_none()
    );
    world.replace_hub();
    assert_eq!(world.core.seat_of(USER_AGENT), Some(Seat::ProjectManager));
    let id = request(&mut world, &second);
    assert_eq!(request(&mut world, &second), id);
    assert_eq!(world.core.seat_of("second"), None);
    let yes = AnswerPermission { id, allow: true };
    assert!(
        world
            .core
            .answer_permission(&second, yes, world.now_ms)
            .is_err()
    );
    world
        .core
        .answer_permission(&Caller::Editor, yes, world.now_ms)
        .unwrap();
    world.settle();
    world.replace_hub();
    assert_eq!(world.core.seat_of("second"), Some(Seat::ProjectManager));
    assert_eq!(world.core.seat_of(USER_AGENT), None);
    assert!(world.core.terminals.contains_key(USER_AGENT));
    assert!(world.core.allow(&first, Tool::LeadProject).is_ok());
    assert!(world.core.allow(&first, Tool::Tell).is_err());
}

#[test]
fn a_refusal_expiry_or_a_different_manager_leaves_the_chat_alone() {
    let mut world = World::new();
    let first = Caller::Agent(USER_AGENT.into());
    world.core.lead_project(&first, world.now_ms).unwrap();
    let second = chat(&mut world, "second");
    let third = chat(&mut world, "third");
    let id = request(&mut world, &second);
    let no = AnswerPermission { id, allow: false };
    world
        .core
        .answer_permission(&Caller::Editor, no, world.now_ms)
        .unwrap();
    assert_eq!(world.core.seat_of(USER_AGENT), Some(Seat::ProjectManager));
    let stale = request(&mut world, &second);
    let yes = |id| AnswerPermission { id, allow: true };
    let id = request(&mut world, &third);
    world
        .core
        .answer_permission(&Caller::Editor, yes(id), world.now_ms)
        .unwrap();
    assert!(
        world
            .core
            .answer_permission(&Caller::Editor, yes(stale), world.now_ms)
            .is_err()
    );
    let id = request(&mut world, &second);
    world.now_ms += 600_000;
    assert!(
        world
            .core
            .answer_permission(&Caller::Editor, yes(id), world.now_ms)
            .is_err()
    );
    assert_eq!(world.core.seat_of("third"), Some(Seat::ProjectManager));
}

#[test]
fn neither_a_writer_nor_a_chat_at_a_reused_address_gets_the_seat() {
    let (mut world, _) = super::sentences::approved(false, vec![writes("api", None)]);
    let writer = Caller::Agent(world.address_of("pr-1-api"));
    assert!(world.core.lead_project(&writer, world.now_ms).is_err());
    let first = Caller::Agent(USER_AGENT.into());
    world.core.lead_project(&first, world.now_ms).unwrap();
    world
        .core
        .terminal_updated(USER_AGENT, world.now_ms, |r| r.created_ms += 1);
    assert_eq!(world.core.seat_of(USER_AGENT), None);
}

#[test]
fn a_cli_known_only_through_mcp_can_ask_without_being_typed_into() {
    let mut world = World::new();
    let first = Caller::Agent(USER_AGENT.into());
    world.core.lead_project(&first, world.now_ms).unwrap();
    let second = chat(&mut world, "unknown");
    world
        .core
        .terminal_updated("unknown", world.now_ms, |r| r.status = None);
    let id = request(&mut world, &second);
    world
        .core
        .answer_permission(
            &Caller::Editor,
            AnswerPermission { id, allow: true },
            world.now_ms,
        )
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
    world.core.lead_project(&first, world.now_ms).unwrap();
    let name = world.core.terminals[USER_AGENT].party().name;
    assert!(world.core.stop(&second, &name).is_err());
    assert!(!world.core.terminals[USER_AGENT].is_ending);
    world.core.effects.clear();
    world.core.stop(&Caller::Editor, USER_AGENT).unwrap();
    let ends = |effect: &Effect| matches!(effect, Effect::End(address) if address == USER_AGENT);
    assert!(world.core.effects.iter().any(ends));
}
