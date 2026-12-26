//! The user gives work that has begun to somebody else.

use agent_hub_client::Need;
use serde_json::json;

use crate::orders::{branch, finish, plan, write, write_file};
use crate::world::World;

#[test]
#[ignore = "needs hc"]
fn the_next_one_goes_on_in_the_same_folder() {
    let mut world = World::new();
    let taken_over = "when \"Somebody began this before you\":";
    let step = write(
        "a",
        "Add both halves",
        &[
            "write first.txt: the first half".into(),
            "run true".into(),
            format!("{taken_over} read first.txt"),
            format!("{taken_over} write second.txt: the second half"),
            format!("{taken_over} {}", finish("Both are there")),
        ],
    );
    let proposed = world.propose(plan(&[branch("b", &[step])]));
    world.approve(&proposed);
    world.wait_need("it asks whether it may", |need| {
        matches!(need, Need::Permission(_)).then_some(())
    });
    world.hand_over(&proposed, "b", "a", "looker");
    world.wait_ready("b");
    assert_eq!(world.told("writer").len(), 2, "each was told once");
    world.merge(&proposed, "b");
    assert_eq!(world.file("first.txt").as_deref(), Some("the first half\n"));
    assert_eq!(
        world.file("second.txt").as_deref(),
        Some("the second half\n")
    );
    world.assert_cleaned_up();
}

#[test]
#[ignore = "needs hc"]
fn whoever_hangs_at_the_first_question_of_its_cli_is_replaced() {
    let mut world = World::new();
    let mut step = write_file("a", "Add a", "a.txt", "a");
    step["agent"] = json!({ "name": "writer", "model": "asks-first" });
    let proposed = world.propose(plan(&[branch("b", &[step])]));
    world.approve(&proposed);
    world.wait_need("it hangs", |need| {
        matches!(need, Need::Screen | Need::Start).then_some(())
    });
    world.hand_over(&proposed, "b", "a", "looker");
    world.wait_ready("b");
    world.merge(&proposed, "b");
    assert_eq!(world.file("a.txt").as_deref(), Some("a\n"));
    world.assert_cleaned_up();
}
