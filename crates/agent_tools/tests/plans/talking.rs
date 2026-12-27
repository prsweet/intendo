//! The user and the managers talk to each other in Intendo, without anybody reading a terminal.

use agent_hub_client::{
    Change, ChatMessage, ClientKind, HubClient, HubEvent, MessageState, Seat, Speaker,
    WatchProject, WriteToManager,
};
use futures::executor::block_on;
use futures::{FutureExt as _, StreamExt as _};
use serde_json::json;

use crate::orders::{finish, led_branch, plan, plan_branch, write_file};
use crate::world::World;

fn write(world: &World, with: &Seat, text: &str) -> ChatMessage {
    let write = WriteToManager {
        directory: world.project.clone(),
        with: with.clone(),
        text: text.into(),
        id: text.into(),
    };
    world.call(write).expect("write to the manager")
}

fn answer(text: &str) -> String {
    format!("call tell_user {}", json!({ "message": text }))
}

fn wait_answer(world: &mut World, to: &ChatMessage, text: &str) {
    world.wait("the manager answers", |world| {
        let mut chat = world.state.chat_with(&to.with);
        let asked = chat.find(|it| it.id == to.id)?;
        let answered = chat.next()?;
        let is_answered = asked.from
            == Speaker::User {
                state: MessageState::Answered,
            };
        (is_answered && answered.text == text).then_some(())
    });
}

#[test]
#[ignore = "needs hc"]
fn both_managers_answer_the_user_and_the_chat_outlives_the_hub() {
    let mut world = World::new();
    world.start_manager();
    let project = Seat::ProjectManager;
    let asked = write(
        &world,
        &project,
        &format!("What is there?\n> {}", answer("A **shop**.")),
    );
    wait_answer(&mut world, &asked, "A **shop**.");

    let led = led_branch(
        "b",
        &[
            format!("when \"How far\": {}", answer("One step is left.")),
            format!(
                "when \"Go on\": {}",
                plan_branch(&[write_file("put", "Label", "label", "green")])
            ),
            format!("when \"label is there\": {}", finish("Done")),
        ],
    );
    let proposal = plan(&[led]);
    write(
        &world,
        &project,
        &format!("Make a label\n> call propose_plan {proposal}"),
    );
    let proposed = world.wait("a plan is proposed", |world| {
        world.state.plans.first().cloned()
    });
    world.approve(&proposed);
    let branch = Seat::BranchManager {
        plan: proposed.id,
        branch: proposed.branches[0].id.clone(),
    };
    let asked = write(&world, &branch, "How far are you?");
    wait_answer(&mut world, &asked, "One step is left.");

    world.kill_hub();
    world.start_hub();
    let kept = world.state.chat_with(&branch).count();
    assert_eq!(kept, 2, "{}", world.report());
    write(&world, &branch, "Go on");
    world.wait_ready("b");
    world.merge(&proposed, "b");
    assert_eq!(world.file("label").as_deref(), Some("green\n"));

    for role in ["project-manager", "branch-manager"] {
        let told = world.told(role).join("\n");
        let written = told.matches("The user writes to you in Intendo:").count();
        assert_eq!(written, 2, "{role} was told:\n{told}");
        assert!(!told.contains("The user has no answer yet"), "{told}");
    }
}

#[test]
#[ignore = "needs hc"]
fn the_user_is_told_when_no_answer_comes() {
    let mut world = World::new();
    world.start_manager();
    write(&world, &Seat::ProjectManager, "Hello?");
    world.wait("no answer came", |world| {
        let asked = world.state.chat.first()?;
        let state = MessageState::NoAnswer;
        (asked.from == Speaker::User { state }).then_some(())
    });
    let told = world.told("project-manager").join("\n");
    assert_eq!(
        told.matches("The user has no answer yet").count(),
        1,
        "{told}"
    );
}

#[test]
#[ignore = "needs hc"]
fn nobody_else_is_told_what_the_user_says_to_a_manager() {
    let mut world = World::new();
    world.start_manager();
    let watch = || WatchProject {
        directory: Some(world.project.clone()),
    };
    let other = ClientKind::Assistant {
        name: "Other".into(),
        directory: world.project.clone(),
    };
    let socket = world.core.hub().socket();
    let (client, mut events) = HubClient::connect(&socket, &other).expect("connect");
    block_on(client.call(watch())).expect("watch");
    let asked = write(
        &world,
        &Seat::ProjectManager,
        &format!("Between us\n> {}", answer("Of course")),
    );
    wait_answer(&mut world, &asked, "Of course");
    let state = block_on(client.call(WatchProject {
        directory: Some(world.project.clone()),
    }));
    let state = state.expect("watch again");
    assert!(!state.agents.is_empty() && state.chat.is_empty());
    while let Some(Some(event)) = events.next().now_or_never() {
        if let HubEvent::ProjectChanged(change) = event {
            assert!(!matches!(change.change, Change::Chat { .. }), "{change:?}");
        }
    }
}
