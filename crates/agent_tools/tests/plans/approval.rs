//! Nothing happens that the user did not say yes to.

use agent_hub_client::{Decision, PlanState};

use crate::orders::{branch, led_branch, plan, plan_branch, write_file};
use crate::world::World;

fn nothing_has_started(world: &mut World) {
    assert_eq!(world.state.agents.len(), 1, "only the project manager");
    assert_eq!(
        world.git(&["for-each-ref", "--format=%(refname:short)", "refs/heads"]),
        "main"
    );
    assert_eq!(world.git(&["worktree", "list"]).lines().count(), 1);
    assert!(world.told("writer").is_empty() && world.told("branch-manager").is_empty());
}

#[test]
#[ignore = "needs hc"]
fn nothing_starts_before_the_user_approves_and_nothing_once_they_cancel() {
    let mut world = World::new();
    let steps = [write_file("a", "Add a", "a.txt", "a")];
    let proposed = world.propose(plan(&[
        led_branch("led", &[plan_branch(&steps)]),
        branch("small", &steps),
    ]));
    assert_eq!(proposed.state, PlanState::Proposed);
    let manager = world
        .state
        .project_manager()
        .expect("a manager")
        .address
        .clone();
    // Its turn has to end, so that whatever the hub does about it is done.
    world.wait("the manager has finished its turn", |world| {
        let record = world
            .core
            .rpc_call("terminal.get", serde_json::json!({ "terminal": manager }));
        (record["status"]["state"] == "done").then_some(())
    });
    nothing_has_started(&mut world);

    world.decide(&proposed, Decision::Cancel);
    world.wait_plan("it is cancelled", |plan| {
        (plan.state == PlanState::Cancelled).then_some(())
    });
    nothing_has_started(&mut world);
    let again = world.call(agent_hub_client::DecidePlan {
        about: proposed.proposed(),
        id: proposed.id,
        decision: Decision::Approve {
            choices: Vec::new(),
            limits: Default::default(),
        },
    });
    assert!(again.is_err(), "a cancelled plan can't be approved");
}
