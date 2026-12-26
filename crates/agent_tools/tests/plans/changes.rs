//! The plan changes while it runs, by each of those who may change it.

use agent_hub_client::{BranchDecision, BranchState};
use serde_json::json;

use crate::orders::{branch, finish, led_branch, plan, plan_branch, write, write_file};
use crate::world::{World, find_branch, is_running};

#[test]
#[ignore = "needs hc"]
fn the_project_manager_the_branch_manager_and_the_user_change_a_running_plan() {
    let mut world = World::new();
    let never = world.flag("never");
    let endless = write(
        "slow",
        "Take forever",
        &[format!("wait for {}", never.display())],
    );
    let instead = [write_file("quick", "Add quickly", "quick.txt", "quick")];
    let led = led_branch(
        "led",
        &[
            plan_branch(std::slice::from_ref(&endless)),
            format!(
                "when \"do it quickly\": call plan_branch {}",
                json!({ "steps": instead, "drop": ["slow"], "why": "It was slow" })
            ),
            format!("when \"quick.txt is there\": {}", finish("Done")),
        ],
    );
    let extra = branch("extra", std::slice::from_ref(&endless));
    let proposed = world.propose(plan(&[led, extra]));
    world.approve(&proposed);
    world.wait_plan("it runs", |plan| is_running(plan).then_some(()));
    let slow = world.works_on("led", "slow");
    world.works_on("extra", "slow");

    let manager = world
        .state
        .project_manager()
        .expect("a manager")
        .address
        .clone();
    let change = json!({
        "plan": proposed.id.0,
        "why": "One more",
        "branches": [branch("more", &[write_file("m", "Add more", "more.txt", "more")])],
    });
    world.say(&manager, &format!("And more.\n> call change_plan {change}"));
    let changed = world.wait_plan("a change waits", |plan| {
        plan.change.is_some().then(|| plan.clone())
    });
    assert!(
        find_branch(&changed, "more").is_none(),
        "not before the user says so"
    );
    world.approve(&changed);
    world.wait_ready("more");

    let lead = world
        .wait("the branch manager is there", |world| {
            world
                .state
                .branch_manager(proposed.id, &agent_hub_client::BranchId("led".into()))
                .cloned()
        })
        .address;
    world.say(&lead, "Please do it quickly.");
    world.wait_ready("led");
    world.wait("who is not needed is gone", |world| {
        world.state.agent(&slow).is_none().then_some(())
    });

    world.decide_branch(&proposed, "extra", BranchDecision::Drop);
    world.wait_branch("extra", "dropped", |state| *state == BranchState::Dropped);
    world.merge(&proposed, "led");
    world.merge(&proposed, "more");
    assert_eq!(world.file("quick.txt").as_deref(), Some("quick\n"));
    assert_eq!(world.file("more.txt").as_deref(), Some("more\n"));
}
