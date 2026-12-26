//! What a CLI would stop and ask for comes to the user.

use agent_hub_client::{Need, Permission};

use crate::orders::{branch, finish, plan, write};
use crate::world::World;

/// A writer that runs one command and hands in, and the card that the user gets for it.
fn asked() -> (World, Permission) {
    let mut world = World::new();
    let step = write(
        "a",
        "Add a",
        &["run touch made.txt".into(), finish("tried")],
    );
    let proposed = world.propose(plan(&[branch("b", &[step])]));
    world.approve(&proposed);
    let permission = world.wait_need("the writer wants to be allowed", |need| match need {
        Need::Permission(permission) => Some(permission.clone()),
        _ => None,
    });
    assert!(
        permission.detail.contains("touch made.txt"),
        "{permission:?}"
    );
    (world, permission)
}

#[test]
#[ignore = "needs hc"]
fn what_the_user_allows_is_done() {
    let (mut world, permission) = asked();
    world.answer_permission(permission.id, true);
    world.wait_ready("b");
    assert_eq!(world.answers("writer", "run touch"), [""]);
}

#[test]
#[ignore = "needs hc"]
fn what_the_user_denies_is_not_done() {
    let (mut world, permission) = asked();
    world.answer_permission(permission.id, false);
    world.wait_ready("b");
    assert_eq!(world.answers("writer", "run touch"), ["Bash was denied"]);
}

#[test]
#[ignore = "needs hc"]
fn as_long_as_the_user_does_nothing_nothing_is_done() {
    let (mut world, _) = asked();
    world.wait_step("b", "a", "still at work", |step| step.agent.is_some());
    assert!(world.answers("writer", "run touch").is_empty());
}
