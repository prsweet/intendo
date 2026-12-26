//! What meets in a branch, and what meets the user's own project.

use agent_hub_client::{BranchDecision, BranchState};
use serde_json::json;

use crate::orders::{branch, finish, plan, write, write_file};
use crate::world::World;

#[test]
#[ignore = "needs hc"]
fn the_second_of_two_writers_of_the_same_lines_sorts_it_out() {
    let mut world = World::new();
    world.commit(
        "check.sh",
        "grep -q one cart.txt && grep -q two cart.txt\n",
        "Add the check",
    );
    let first = write_file("one", "Add one", "cart.txt", "one");
    let flag = world.flag("one-is-in");
    let mut second = write(
        "two",
        "Add two",
        &[
            "write cart.txt: two".into(),
            format!("wait for {}", flag.display()),
            finish("two is in"),
            "when \"cart.txt\": write cart.txt: one two".into(),
            format!("when \"cart.txt\": {}", finish("both are in")),
        ],
    );
    second["check"] = json!("sh check.sh");
    let proposed = world.propose(plan(&[branch("b", &[first, second])]));
    world.approve(&proposed);
    world.wait_step("b", "one", "done", |step| step.state.answer().is_some());
    world.release("one-is-in");

    world.wait_ready("b");
    world.merge(&proposed, "b");
    assert_eq!(world.file("cart.txt").as_deref(), Some("one two\n"));
    world.assert_cleaned_up();
}

/// A plan that is ready to be merged, which adds `mine` in `a.txt`.
fn ready(world: &mut World) -> agent_hub_client::Plan {
    let step = write(
        "a",
        "Add mine",
        &[
            "write a.txt: mine".into(),
            finish("mine"),
            "when \"sort it out\": write a.txt: mine and theirs".into(),
            format!("when \"sort it out\": {}", finish("both")),
        ],
    );
    let proposed = world.propose(plan(&[branch("b", &[step])]));
    world.approve(&proposed);
    world.wait_ready("b");
    proposed
}

#[test]
#[ignore = "needs hc"]
fn a_project_that_changed_elsewhere_is_merged_without_more_ado() {
    let mut world = World::new();
    let proposed = ready(&mut world);
    world.commit("other.txt", "theirs\n", "Add theirs");
    world.merge(&proposed, "b");
    assert_eq!(world.file("a.txt").as_deref(), Some("mine\n"));
    assert_eq!(world.file("other.txt").as_deref(), Some("theirs\n"));
    world.assert_cleaned_up();
}

#[test]
#[ignore = "needs hc"]
fn a_conflict_changes_nothing_and_is_sorted_out_after_it_is_sent_back() {
    let mut world = World::new();
    let proposed = ready(&mut world);
    world.commit("a.txt", "theirs\n", "Add theirs");
    let head = world.git(&["rev-parse", "HEAD"]);

    let refused = world.refused(&proposed, "b");
    assert!(refused.reason.contains("a.txt"), "{refused:?}");
    assert_eq!(world.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(world.git(&["status", "--porcelain"]), "");

    world.decide_branch(
        &proposed,
        "b",
        BranchDecision::SendBack {
            note: "Please sort it out".into(),
        },
    );
    world.wait_branch("b", "working again", |state| *state == BranchState::Working);
    world.wait_ready("b");
    world.merge(&proposed, "b");
    assert_eq!(world.file("a.txt").as_deref(), Some("mine and theirs\n"));
    world.assert_cleaned_up();
}

#[test]
#[ignore = "needs hc"]
fn unsaved_changes_in_the_way_are_left_as_they_are() {
    let mut world = World::new();
    world.commit("a.txt", "old\n", "Add a");
    let proposed = ready(&mut world);
    std::fs::write(world.project.join("a.txt"), "not saved\n").expect("write a file");

    let refused = world.refused(&proposed, "b");
    assert!(refused.reason.contains("a.txt"), "{refused:?}");
    assert_eq!(world.file("a.txt").as_deref(), Some("not saved\n"));

    world.git(&["checkout", "--quiet", "a.txt"]);
    world.merge(&proposed, "b");
    assert_eq!(world.file("a.txt").as_deref(), Some("mine\n"));
    world.assert_cleaned_up();
}

#[test]
#[ignore = "needs hc"]
fn what_only_breaks_in_the_project_is_found_before_it_gets_there() {
    let mut world = World::new();
    world.commit(
        "check.sh",
        "if [ -f other.txt ]; then grep both a.txt || { echo not both; exit 1; }; fi\n",
        "Add the check",
    );
    let mut step = write(
        "a",
        "Add mine",
        &[
            "write a.txt: mine".into(),
            finish("mine"),
            "when \"not both\": write a.txt: both".into(),
            format!("when \"not both\": {}", finish("both")),
        ],
    );
    step["check"] = json!("sh check.sh");
    let proposed = world.propose(plan(&[branch("b", &[step])]));
    world.approve(&proposed);
    world.wait_ready("b");
    world.commit("other.txt", "theirs\n", "Add theirs");
    let head = world.git(&["rev-parse", "HEAD"]);

    let refused = world.refused(&proposed, "b");
    let printed = refused.printed.unwrap_or_default();
    assert!(printed.contains("not both"), "{printed}");
    assert_eq!(world.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(world.git(&["status", "--porcelain"]), "");

    let note = "Sort it out".into();
    world.decide_branch(&proposed, "b", BranchDecision::SendBack { note });
    world.wait_branch("b", "working again", |state| *state == BranchState::Working);
    world.wait_ready("b");
    world.merge(&proposed, "b");
    assert_eq!(world.file("a.txt").as_deref(), Some("both\n"));
    assert_eq!(world.file("other.txt").as_deref(), Some("theirs\n"));
    world.assert_cleaned_up();
}
