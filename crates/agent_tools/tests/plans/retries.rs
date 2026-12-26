//! Work that is not right goes back to whoever made it.

use agent_hub_client::StepState;
use serde_json::json;

use crate::orders::{branch, finish, plan, review, test, verdict, write};
use crate::world::World;

/// A script, as the writer is told the command and must not read in it what the
/// check will print.
const CHECK: &str = "sh check.sh";

fn world() -> World {
    let world = World::new();
    let script = "grep -q right a.txt || { echo 'not right yet'; false; }\n";
    world.commit("check.sh", script, "Add the check");
    world
}

#[test]
#[ignore = "needs hc"]
fn a_failing_check_and_a_review_send_the_work_back_until_it_is_right() {
    let mut world = world();
    let mut step = write(
        "a",
        "Add a",
        &[
            "write a.txt: wrong".into(),
            finish("first"),
            "when \"not right yet\": write a.txt: right".into(),
            format!("when \"not right yet\": {}", finish("second")),
            "when \"say more\": write a.txt: right\\nand more".into(),
            format!("when \"say more\": {}", finish("third")),
        ],
    );
    step["check"] = json!(CHECK);
    let reviewer = review(
        "look",
        "a",
        &[
            verdict("needs_changes", "Please say more"),
            format!("when \"The work was changed\": {}", verdict("good", "Fine")),
        ],
    );
    let proposed = world.propose(plan(&[branch("b", &[step, reviewer])]));
    world.approve(&proposed);

    world.wait_ready("b");
    world.wait_step("b", "a", "back twice", |step| step.returned == 2);
    world.merge(&proposed, "b");
    assert_eq!(world.file("a.txt").as_deref(), Some("right\nand more\n"));
    assert_eq!(world.commits(), ["Begin", "Add the check", "Add a"]);
    world.assert_cleaned_up();
}

#[test]
#[ignore = "needs hc"]
fn the_fourth_time_the_step_has_failed_and_whoever_leads_is_told() {
    let mut world = world();
    let mut step = write(
        "a",
        "Add a",
        &[
            "write a.txt: wrong".into(),
            finish("done"),
            format!("when \"not right yet\": {}", finish("done")),
        ],
    );
    step["check"] = json!(CHECK);
    let proposed = world.propose(plan(&[branch("b", &[step])]));
    world.approve(&proposed);

    world.wait_step("b", "a", "failed", |step| {
        matches!(step.state, StepState::Failed { .. })
    });
    assert_eq!(world.answers("writer", "call finish").len(), 4);
    world.wait("the project manager hears of it", |world| {
        let told = world.told("project-manager");
        told.iter()
            .skip(1)
            .any(|message| message.contains("failed"))
            .then_some(())
    });
    assert_eq!(world.commits(), ["Begin", "Add the check"]);
}

#[test]
#[ignore = "needs hc"]
fn whoever_judges_may_do_anything_in_a_copy_and_a_test_sends_the_branch_back() {
    let mut world = World::new();
    let step = write(
        "a",
        "Add a",
        &[
            "write a.txt: closed".into(),
            finish("first"),
            "when \"A test of the branch\": write a.txt: open".into(),
            format!("when \"A test of the branch\": {}", finish("second")),
        ],
    );
    let reviewer = review(
        "look",
        "a",
        &[
            "write a.txt: scribbled on".into(),
            "write notes.txt: mine".into(),
            verdict("good", "Fine"),
            "when \"The work was changed\": write a.txt: scribbled on".into(),
            format!(
                "when \"The work was changed\": {}",
                verdict("good", "Still fine")
            ),
        ],
    );
    let tester = test(
        "try",
        &["a"],
        &[
            "read a.txt".into(),
            "write tried.txt: once".into(),
            verdict("needs_changes", "It does not open"),
            "when \"The work was changed\": read a.txt".into(),
            "when \"The work was changed\": read tried.txt".into(),
            format!(
                "when \"The work was changed\": {}",
                verdict("good", "It opens")
            ),
        ],
    );
    let proposed = world.propose(plan(&[branch("b", &[step, reviewer, tester])]));
    world.approve(&proposed);

    world.wait_ready("b");
    let seen = world.answers("tester", "read a.txt");
    assert_eq!(seen, ["closed\n", "open\n"]);
    let left = world.answers("tester", "read tried.txt").join("");
    assert!(left.contains("No such file"), "{left}");
    world.merge(&proposed, "b");
    assert_eq!(world.file("a.txt").as_deref(), Some("open\n"));
    assert_eq!(world.file("notes.txt"), None);
    assert_eq!(world.file("tried.txt"), None);
    world.assert_cleaned_up();
}
