//! From a sentence to the merge.

use agent_hub_client::PlanState;

use crate::orders::{branch, finish, led_branch, plan, plan_branch, review, verdict, write_file};
use crate::world::{World, is_running};

#[test]
#[ignore = "needs hc"]
fn a_plan_goes_from_a_sentence_to_one_commit_per_step_in_main() {
    let mut world = World::new();
    let mut total = write_file("total", "Add the total", "total.py", "total = 0");
    total["after"] = serde_json::json!(["cart"]);
    let mut cart = write_file("cart", "Add the cart", "cart.py", "items = []");
    cart["check"] = serde_json::json!("test -f cart.py");
    let steps = [
        cart,
        review("look", "cart", &[verdict("good", "Fine")]),
        total,
    ];
    let led = led_branch(
        "cart",
        &[
            plan_branch(&steps),
            format!("when \"total.py is there\": {}", finish("The cart is done")),
        ],
    );
    let small = branch(
        "docs",
        &[write_file("docs", "Write the docs", "docs.md", "A cart")],
    );
    let proposed = world.propose(plan(&[led, small]));

    world.approve(&proposed);
    world.wait_plan("it runs", |plan| is_running(plan).then_some(()));
    world.wait_ready("cart");
    world.wait_ready("docs");
    let commits_before = world.commits();
    assert_eq!(commits_before, ["Begin"], "nothing before the user merges");

    world.merge(&proposed, "cart");
    world.merge(&proposed, "docs");
    world.wait_plan("it is done", |plan| {
        (plan.state == PlanState::Done).then_some(())
    });
    let commits = world.commits();
    let of_cart = commits
        .iter()
        .filter(|title| title.starts_with("Add the"))
        .collect::<Vec<_>>();
    assert_eq!(of_cart, ["Add the cart", "Add the total"], "{commits:?}");
    assert_eq!(commits.len(), 4, "{commits:?}");
    for file in ["cart.py", "total.py", "docs.md"] {
        assert!(world.file(file).is_some(), "{file} is not in main");
    }
    world.assert_cleaned_up();
}

#[test]
#[ignore = "needs hc"]
fn a_small_job_needs_no_branch_manager() {
    let mut world = World::new();
    let job = branch(
        "typo",
        &[write_file("fix", "Fix the typo", "README.md", "A shop.")],
    );
    let proposed = world.propose(plan(&[job]));
    world.approve(&proposed);
    world.wait_ready("typo");
    assert!(world.told("branch-manager").is_empty());
    world.merge(&proposed, "typo");
    assert_eq!(world.commits(), ["Begin", "Fix the typo"]);
    assert_eq!(world.file("README.md").as_deref(), Some("A shop.\n"));
    world.assert_cleaned_up();
}
