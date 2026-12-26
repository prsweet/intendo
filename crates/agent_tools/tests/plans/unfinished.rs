//! Somebody stops without handing in.

use agent_hub_client::{Need, StepState};

use crate::orders::{branch, led_branch, plan, write};
use crate::world::World;

#[test]
#[ignore = "needs hc"]
fn an_employee_that_stops_is_reminded_once_and_then_needs_the_user() {
    let mut world = World::new();
    let step = write("a", "Add a", &["write a.txt: half".into()]);
    let proposed = world.propose(plan(&[branch("b", &[step])]));
    world.approve(&proposed);

    world.wait_need("the writer is stuck", |need| {
        (*need == Need::Unfinished).then_some(())
    });
    assert_eq!(world.told("writer").len(), 2, "its task and one reminder");
    world.wait_step("b", "a", "not failed", |step| {
        step.state == StepState::Working
    });
}

#[test]
#[ignore = "needs hc"]
fn a_branch_manager_that_stops_in_its_turn_needs_the_user() {
    let mut world = World::new();
    let proposed = world.propose(plan(&[led_branch("b", &[])]));
    world.approve(&proposed);

    world.wait_need("the branch manager is stuck", |need| {
        (*need == Need::Unfinished).then_some(())
    });
    assert_eq!(world.told("branch-manager").len(), 2);
}
