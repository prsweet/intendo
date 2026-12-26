//! What the user and the agents change while it runs.

use super::*;

#[test]
fn a_change_waits_for_the_user_and_starts_only_what_differs_again() {
    let mut world = World::new();
    let steps = vec![writes("api", None), writes("docs", None)];
    let plan = world
        .propose(vec![
            branch("pr-1", false, steps),
            branch("pr-2", false, vec![writes("other", None)]),
        ])
        .expect("propose");
    world.approve(plan);
    let before = world.started().len();
    let mut other = writes("docs", None);
    other.task = "Write them for the new users".into();
    world.change(
        plan,
        vec![branch("pr-1", false, vec![writes("api", None), other])],
    );
    assert_eq!(world.started().len(), before, "nothing before the approval");

    world.approve(plan);
    assert_eq!(world.started()[before..], ["pr-1-docs"]);
    assert!(world.message_of("pr-1-docs").contains("new users"));
    assert_eq!(world.state(plan, "pr-2"), BranchState::Dropped);
    let running = world.core.terminals.len();
    assert_eq!(running, 3, "the user's agent, api and the new docs");
}

#[test]
fn the_user_accepts_a_step_as_it_is_and_sends_a_done_one_back() {
    let mut world = World::new();
    let steps = vec![writes("api", Some("false")), reviews("look", "api")];
    let plan = world
        .propose(vec![branch("pr-1", false, steps)])
        .expect("propose");
    world.approve(plan);
    world.checks = [Err("broken".to_owned())].into();
    world.finish("pr-1-api", "done", None).expect("finish");
    assert_eq!(world.step_state(plan, "pr-1", "api"), StepState::Working);

    world
        .decide_step(plan, "api", StepDecision::Accept)
        .expect("accept");
    assert!(matches!(
        world.state(plan, "pr-1"),
        BranchState::Ready { .. }
    ));

    let back = StepDecision::SendBack {
        note: "Handle empty carts".into(),
    };
    world.decide_step(plan, "api", back).expect("send back");
    assert_eq!(world.state(plan, "pr-1"), BranchState::Working);
    assert!(world.message_of("pr-1-api").contains("Handle empty carts"));
}

#[test]
fn cancelling_stops_a_check_that_runs() {
    let mut world = World::new();
    let plan = world
        .propose(vec![branch(
            "pr-1",
            false,
            vec![writes("api", Some("sleep"))],
        )])
        .expect("propose");
    world.approve(plan);
    world.holds = |job| matches!(job, Job::Check { .. });
    world.finish("pr-1-api", "done", None).expect("finish");
    assert_eq!(world.held.len(), 1);
    let decide = DecidePlan {
        id: plan,
        decision: Decision::Cancel,
    };
    world
        .core
        .decide_plan(&Caller::Editor, decide, world.now_ms)
        .expect("cancel");
    world.settle();
    assert_eq!(world.stopped, world.held);
    let folders_gone = |world: &World| {
        let jobs = world.jobs.iter();
        jobs.filter(|job| matches!(job, Job::RemoveStep { .. } | Job::RemoveBranch { .. }))
            .count()
    };
    assert_eq!(folders_gone(&world), 0, "not while the check is in them");
    let stopped = Err("the check was stopped".to_owned());
    world.core.done(world.held[0], stopped, world.now_ms);
    world.settle();
    assert_eq!(folders_gone(&world), 2);
}
