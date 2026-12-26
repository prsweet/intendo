//! Something dies at a bad moment, and everything is right at the end all the same.

use std::os::unix::fs::PermissionsExt as _;

use agent_hub_client::{BranchDecision, DecideBranch, StepDecision, StepState};
use serde_json::json;

use crate::orders::{branch, finish, plan, write, write_file};
use crate::world::World;

/// A shell line that says it has begun and then waits to be released.
fn held(world: &World, begun: &str, go: &str) -> String {
    format!(
        "touch '{}'; while [ ! -e '{}' ]; do sleep 0.05; done",
        world.flag(begun).display(),
        world.flag(go).display()
    )
}

fn wait_for_file(world: &mut World, name: &str) {
    let flag = world.flag(name);
    world.wait(name, |_| flag.exists().then_some(()));
}

#[test]
#[ignore = "needs hc"]
fn the_hub_dies_while_a_check_runs() {
    let mut world = World::new();
    let mut step = write_file("a", "Add a", "a.txt", "a");
    step["check"] = json!(held(&world, "checking", "go"));
    let proposed = world.propose(plan(&[branch("b", &[step])]));
    world.approve(&proposed);
    wait_for_file(&mut world, "checking");

    world.kill_hub();
    world.release("go");
    world.start_hub();
    world.wait_ready("b");
    world.merge(&proposed, "b");
    assert_eq!(world.commits(), ["Begin", "Add a"]);
    world.assert_cleaned_up();
}

#[test]
#[ignore = "needs hc"]
fn the_hub_dies_while_it_merges() {
    let mut world = World::new();
    let hook = world.project.join(".git/hooks/pre-merge-commit");
    let script = format!("#!/bin/sh\n{}\n", held(&world, "merging", "go"));
    std::fs::write(&hook, script).expect("write the hook");
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).expect("make it run");
    let proposed = world.propose(plan(&[branch(
        "b",
        &[write_file("a", "Add a", "a.txt", "a")],
    )]));
    world.approve(&proposed);
    world.wait_ready("b");

    let merge = DecideBranch {
        plan: proposed.id,
        branch: agent_hub_client::BranchId("b".into()),
        decision: BranchDecision::Merge,
    };
    // The answer never comes, as whoever owes it dies.
    world.call_and_leave(merge);
    wait_for_file(&mut world, "merging");
    world.kill_hub();
    world.release("go");
    // Git writes the commit before it forgets that it was merging, and until then
    // the project is in the middle of a merge for the next hub.
    let unfinished = world.project.join(".git/MERGE_HEAD");
    world.wait("git has merged", |world| {
        let merges = world.git(&["log", "--merges", "--format=%h", "main"]);
        (!merges.is_empty() && !unfinished.exists()).then_some(())
    });
    world.start_hub();
    world.wait_branch("b", "merged", |state| {
        matches!(state, agent_hub_client::BranchState::Merged { .. })
    });
    assert_eq!(world.commits(), ["Begin", "Add a"]);
    world.assert_cleaned_up();
}

#[test]
#[ignore = "needs hc"]
fn herdr_goes_down_with_everybody_in_it() {
    let mut world = World::new();
    let flag = world.flag("go");
    let step = write(
        "a",
        "Add a",
        &[
            "write a.txt: a".into(),
            format!("wait for {}", flag.display()),
            finish("done"),
        ],
    );
    let proposed = world.propose(plan(&[branch("b", &[step])]));
    world.approve(&proposed);
    world.wait("the writer is at it", |world| {
        (!world.told("writer").is_empty()).then_some(())
    });

    assert!(world.core.run_hc(&["server", "stop"]).status.success());
    assert!(world.core.run_hc(&["server", "start"]).status.success());
    world.release("go");

    world.wait_ready("b");
    assert!(world.told("writer").len() >= 2, "another one took over");
    world.merge(&proposed, "b");
    assert_eq!(world.commits(), ["Begin", "Add a"]);
}

#[test]
#[ignore = "needs hc"]
fn an_agent_whose_program_ends_fails_its_step_until_it_is_sent_back() {
    let mut world = World::new();
    let flag = world.flag("go");
    let step = write(
        "a",
        "Add a",
        &[
            "write a.txt: a".into(),
            format!("wait for {}", flag.display()),
            finish("done"),
        ],
    );
    let proposed = world.propose(plan(&[branch("b", &[step])]));
    world.approve(&proposed);
    let writer = world.works_on("b", "a");
    world.wait("the writer is at it", |world| {
        (!world.told("writer").is_empty()).then_some(())
    });
    world
        .core
        .rpc_call("terminal.kill", json!({ "terminal": writer }));
    world.wait_step("b", "a", "failed", |step| {
        matches!(step.state, StepState::Failed { .. })
    });

    world.release("go");
    world.decide_step(
        &proposed,
        "b",
        "a",
        StepDecision::SendBack {
            note: "Please try again".into(),
        },
    );
    world.wait_ready("b");
    world.merge(&proposed, "b");
    assert_eq!(world.commits(), ["Begin", "Add a"]);
    world.assert_cleaned_up();
}
