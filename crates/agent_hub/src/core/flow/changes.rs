//! What the user and the agents change while it runs.

use agent_hub_client::Proposed;

use super::*;

fn proposal() -> Vec<BranchDraft> {
    vec![branch("pr-1", false, vec![writes("api", None)])]
}

fn stale(world: &mut World, click: DecidePlan) {
    let before = world.core.plan(click.id).unwrap().clone();
    assert_refused(world.core.agents_to_save(&click), STALE);
    assert_refused(world.core.decide_plan(click, world.now_ms), STALE);
    assert_eq!(world.core.plan(before.id).unwrap(), &before);
}

#[test]
fn two_windows_can_decide_only_once_about_each_proposal() {
    for decision in [
        Decision::Approve {
            choices: vec![],
            limits: Default::default(),
        },
        Decision::AskForChanges {
            note: "Smaller steps".into(),
        },
        Decision::Cancel,
    ] {
        for about in [Proposed::Plan, Proposed::Change { number: 1 }] {
            let mut world = World::new();
            let id = world.propose(proposal()).unwrap();
            if about != Proposed::Plan {
                world.approve(id);
                world.change(id, proposal());
            }
            let click = DecidePlan {
                id,
                about,
                decision: decision.clone(),
            };
            world.core.decide_plan(click.clone(), world.now_ms).unwrap();
            stale(&mut world, click);
            if about != Proposed::Plan {
                assert_eq!(world.core.plan(id).unwrap().state, PlanState::Running);
            }
        }
    }
}

#[test]
fn proposing_again_leaves_the_first_buttons_without_effect() {
    let mut world = World::new();
    let id = world.propose(proposal()).unwrap();
    let next = world.propose(proposal()).unwrap();
    stale(
        &mut world,
        DecidePlan {
            id,
            about: Proposed::Plan,
            decision: Decision::Cancel,
        },
    );
    assert_eq!(world.core.plan(next).unwrap().state, PlanState::Proposed);
}

#[test]
fn a_change_from_an_older_plan_has_number_zero() {
    let mut world = World::new();
    let id = world.propose(proposal()).unwrap();
    world.approve(id);
    world.change(id, proposal());
    let mut old = serde_json::to_value(&world.core.plans[&id]).unwrap();
    old.as_object_mut().unwrap().remove("last_change");
    old.as_object_mut().unwrap().remove("last_revision");
    old["plan"]["change"]
        .as_object_mut()
        .unwrap()
        .remove("number");
    old["plan"]["branches"][0]
        .as_object_mut()
        .unwrap()
        .remove("revision");
    old["branches"]["pr-1"]
        .as_object_mut()
        .unwrap()
        .remove("folder");
    old["branches"]["pr-1"]["folder_name"] = "pr-1".into();
    let saved: SavedPlan = serde_json::from_value(old).unwrap();
    assert_eq!(saved.plan.proposed(), Proposed::Change { number: 0 });
    let place = saved.plan.branches[0].place.clone();
    world.core.plans.insert(id, saved);
    world.replace_hub();
    assert_eq!(world.core.plan(id).unwrap().branches[0].place, place);
    world.change(id, proposal());
    assert_eq!(
        world.core.plan(id).unwrap().proposed(),
        Proposed::Change { number: 1 }
    );
}

#[test]
fn changes_in_one_millisecond_stay_apart_even_after_dismissal_and_restart() {
    let mut world = World::new();
    let id = world.propose(proposal()).unwrap();
    world.approve(id);
    let caller = Caller::Agent(USER_AGENT.into());
    let change = ChangePlan {
        id,
        asked: String::new(),
        why: "Less work".into(),
        branches: proposal(),
    };
    let time = world.now_ms;
    let first = world
        .core
        .change_plan(&caller, change.clone(), time)
        .unwrap();
    let second = world.core.change_plan(&caller, change, time).unwrap();
    assert_eq!(
        first.change.as_ref().unwrap().proposed_ms,
        second.change.as_ref().unwrap().proposed_ms
    );
    stale(
        &mut world,
        DecidePlan {
            id,
            about: first.proposed(),
            decision: Decision::Approve {
                choices: vec![],
                limits: Default::default(),
            },
        },
    );
    let keep = DecidePlan {
        id,
        about: second.proposed(),
        decision: Decision::Cancel,
    };
    world.core.decide_plan(keep.clone(), time).unwrap();
    world.settle();
    world.replace_hub();
    world.change(id, proposal());
    assert_eq!(
        world.core.plan(id).unwrap().proposed(),
        Proposed::Change { number: 3 }
    );
    stale(&mut world, keep);
}

#[test]
fn an_old_step_or_branch_button_cannot_decide_about_new_work() {
    let mut world = World::new();
    let plan = world.propose(proposal()).unwrap();
    world.approve(plan);
    let revision = world.revision(plan, "pr-1");
    world.finish("pr-1-api", "done", None).unwrap();
    let branch = BranchId("pr-1".into());
    let step = DecideStep {
        plan,
        revision,
        branch: branch.clone(),
        step: StepId("api".into()),
        decision: StepDecision::SendBack {
            note: "Again".into(),
        },
    };
    let drop = DecideBranch {
        plan,
        revision,
        branch,
        decision: BranchDecision::Drop,
    };
    assert_refused(
        world.core.decide_step(&Caller::Editor, step, world.now_ms),
        STALE,
    );
    assert_refused(
        world
            .core
            .decide_branch(&Caller::Editor, drop, world.now_ms),
        STALE,
    );
}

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
        about: Proposed::Plan,
        id: plan,
        decision: Decision::Stop,
    };
    world
        .core
        .decide_plan(decide, world.now_ms)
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
