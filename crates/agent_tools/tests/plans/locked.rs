//! Agents of a CLI that does not hold them itself. The lock is one of macOS.
#![cfg(target_os = "macos")]

use agent_hub_client::Role;
use serde_json::{Value, json};

use crate::orders::{finish, led_branch, plan, plan_branch, review, verdict, write};
use crate::world::World;

fn by_opencode(mut step: Value) -> Value {
    step["agent"] = json!({ "name": "locked" });
    step
}

#[test]
#[ignore = "needs hc"]
fn whoever_its_cli_does_not_hold_is_held_by_the_lock() {
    let mut world = World::new();
    let project = world.project.join("outside.txt");
    let into_project = format!("write {}: 1", project.display());
    let writes = [
        into_project.clone(),
        "write cart.py: items = []".into(),
        finish("cart.py is there"),
    ];
    let reads = [
        into_project.clone(),
        "write cart.py: items = None".into(),
        verdict("good", "Fine"),
    ];
    let steps = [
        by_opencode(write("cart", "Add the cart", &writes)),
        by_opencode(review("look", "cart", &reads)),
    ];
    let mut led = led_branch(
        "cart",
        &[
            "write cart.py: items = {}".into(),
            plan_branch(&steps),
            format!("when \"Fine\": {}", finish("The cart is done")),
        ],
    );
    led["manager"] = json!({ "name": "locked" });
    let proposed = world.propose(plan(&[led]));
    world.approve(&proposed);
    world.wait_ready("cart");

    let assert_refused = |role: &str, order: &str| {
        let answers = world.answers(role, order);
        assert_eq!(answers.len(), 1, "{role}: {answers:?}");
        assert!(
            answers[0].contains("Operation not permitted"),
            "{role}: {answers:?}"
        );
    };
    assert_refused("branch-manager", "write cart.py");
    assert_refused("writer", &into_project);
    assert_refused("reviewer", &into_project);
    // It has a copy of its own, and nobody gets what it does there.
    assert_eq!(world.answers("reviewer", "write cart.py"), [""]);

    let used = world.wait_plan("it says what was used", |plan| {
        let of_writer = plan.used.iter().find(|used| used.role == Role::Writer);
        of_writer.map(|used| used.spent.input)
    });
    assert_eq!(used, 100);

    world.merge(&proposed, "cart");
    assert_eq!(world.commits(), ["Begin", "Add the cart"]);
    assert_eq!(world.file("cart.py").as_deref(), Some("items = []\n"));
    assert_eq!(world.file("outside.txt"), None);
    world.assert_cleaned_up();
}
