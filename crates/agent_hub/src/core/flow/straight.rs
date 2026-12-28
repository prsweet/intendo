//! A plan from its proposal to the merge.

use super::*;

#[test]
fn a_plan_goes_from_proposal_to_merged() {
    let mut world = World::new();
    let steps = vec![writes("api", Some("cargo test")), reviews("look", "api")];
    let plan = world
        .propose(vec![
            branch("pr-1", true, steps),
            branch("pr-2", false, vec![writes("docs", None)]),
        ])
        .expect("propose");
    assert!(world.launches.is_empty() && world.jobs.is_empty());

    world.approve(plan);
    let mut started = world.started();
    started.sort();
    assert_eq!(started, ["pr-1", "pr-1-api", "pr-2-docs"]);
    assert!(world.message_of("pr-1-api").contains("The task of api"));
    assert!(world.message_of("pr-1-api").contains("cargo test"));

    world
        .finish("pr-1-api", "Added the endpoint", None)
        .expect("finish");
    assert!(matches!(
        world.step_state(plan, "pr-1", "api"),
        StepState::InReview { .. }
    ));
    assert!(world.message_of("pr-1-look").contains("Added the endpoint"));
    world
        .finish("pr-1-look", "Fine", Some(Verdict::Good))
        .expect("finish");
    assert!(matches!(
        world.step_state(plan, "pr-1", "api"),
        StepState::Done { .. }
    ));

    let told = world
        .typed
        .iter()
        .any(|(_, text)| text.contains("All steps are done"));
    assert!(told, "{:?}", world.typed);
    world
        .finish("pr-1", "The endpoint is there", None)
        .expect("finish");
    world
        .finish("pr-2-docs", "Wrote them", None)
        .expect("finish");
    assert!(matches!(
        world.state(plan, "pr-2"),
        BranchState::Ready { .. }
    ));
    let above = world
        .typed
        .iter()
        .filter(|(address, _)| address == USER_AGENT)
        .map(|(_, text)| text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(above.contains("pr-1") && above.contains("pr-2"), "{above}");

    world.merge(plan, "pr-1").expect("merged");
    world.merge(plan, "pr-2").expect("merged");
    assert!(matches!(
        world.state(plan, "pr-2"),
        BranchState::Merged { summary, .. } if summary.contains("Wrote them")
    ));
    assert_eq!(world.core.plan(plan).expect("plan").state, PlanState::Done);
    let count = |wanted: fn(&Job) -> bool| world.jobs.iter().filter(|job| wanted(job)).count();
    assert_eq!(count(|job| matches!(job, Job::RemoveStep { .. })), 2);
    assert_eq!(count(|job| matches!(job, Job::RemoveBranch { .. })), 2);
    assert_eq!(
        world.core.terminals.len(),
        1,
        "only the user's agent is left"
    );
}

#[test]
fn a_failing_check_sends_the_work_back_and_the_fourth_time_it_has_failed() {
    let mut world = World::new();
    let steps = vec![writes("api", Some("false"))];
    let plan = world
        .propose(vec![branch("pr-1", false, steps)])
        .expect("propose");
    world.approve(plan);
    world.checks = (0..4).map(|_| Err("two tests failed".to_owned())).collect();
    for attempt in 1..=4 {
        world.finish("pr-1-api", "done", None).expect("finish");
        let state = world.step_state(plan, "pr-1", "api");
        match attempt {
            4 => assert!(matches!(state, StepState::Failed { .. }), "{state:?}"),
            _ => assert_eq!(state, StepState::Working),
        }
    }
    assert_eq!(world.started(), ["pr-1-api"]);
    assert!(
        world
            .typed
            .iter()
            .any(|(_, text)| text.contains("two tests failed"))
    );
    assert!(
        !world
            .jobs
            .iter()
            .any(|job| matches!(job, Job::Accept { .. }))
    );
}

#[test]
fn a_merge_that_conflicts_names_the_files_and_changes_nothing() {
    let mut world = World::new();
    let plan = world
        .propose(vec![branch("pr-1", false, vec![writes("api", None)])])
        .expect("propose");
    world.approve(plan);
    world.finish("pr-1-api", "done", None).expect("finish");
    world.merges = [Merge::Conflict(vec!["src/cart.rs".into()])].into();

    let error = world.merge(plan, "pr-1").expect_err("conflict");
    assert!(error.contains("src/cart.rs"), "{error}");
    assert!(matches!(
        world.state(plan, "pr-1"),
        BranchState::Ready { .. }
    ));

    world.merge(plan, "pr-1").expect("merged");
}

#[test]
fn every_mistake_in_a_proposal_is_named_at_once() {
    let mut world = World::new();
    let mut bad = branch(
        "pr-1",
        false,
        vec![writes("branch", None), reviews("look", "gone")],
    );
    bad.limit = 0;
    let error = world.propose(vec![bad]).expect_err("refused").to_string();
    for part in ["limit of 0", "pr-1/branch", "reviews gone"] {
        assert!(error.contains(part), "{error}");
    }
}

#[test]
fn a_manager_plans_the_steps_and_a_branch_that_is_sent_back_works_again() {
    let mut world = World::new();
    let branches = vec![
        branch("pr-1", true, vec![]),
        branch("pr-2", false, vec![writes("docs", None)]),
    ];
    let plan = world.propose(branches).expect("propose");
    world.approve(plan);
    assert!(world.message_of("pr-1").contains("plan_branch"));
    let manager = world.address_of("pr-1");
    let change = ChangeBranch {
        steps: vec![writes("api", None)],
        why: String::new(),
    };
    world
        .core
        .change_branch(&Caller::Agent(manager), change, world.now_ms)
        .expect("plan the branch");
    world.settle();
    world.finish("pr-1-api", "done", None).expect("finish");
    world.finish("pr-2-docs", "written", None).expect("finish");

    let decide = DecideBranch {
        revision: world.revision(plan, "pr-2"),
        plan,
        branch: BranchId("pr-2".into()),
        decision: BranchDecision::SendBack {
            note: "Say more about errors".into(),
        },
    };
    world
        .core
        .decide_branch(&Caller::Editor, decide, world.now_ms)
        .expect("send back");
    world.settle();
    assert_eq!(world.step_state(plan, "pr-2", "docs"), StepState::Working);
    let message = world.message_of("pr-2-docs");
    assert!(message.contains("Say more about errors"), "{message}");
    assert!(message.contains("written"), "{message}");
}

#[test]
fn the_turn_an_agent_warms_up_with_is_not_one_that_it_stopped_in() {
    let mut world = World::new();
    world.warms_up = true;
    let plan = world
        .propose(vec![branch("pr-1", false, vec![writes("api", None)])])
        .expect("propose");
    world.approve(plan);
    let agent = world.address_of("pr-1-api");
    let typed = world.typed.iter();
    let mut typed = typed.filter(|(address, _)| *address == agent);
    let first = typed.next().map(|(_, text)| text.as_str());
    assert!(
        first.is_some_and(|text| text.contains("The task of api")),
        "{:?}",
        world.typed
    );
}

#[test]
fn a_step_goes_on_in_a_folder_that_nobody_needs_any_more() {
    let mut world = World::new();
    let after = |id: &str, after: &str| StepDraft {
        after: vec![StepId(after.into())],
        ..writes(id, None)
    };
    let steps = vec![
        writes("api", None),
        after("docs", "api"),
        after("page", "api"),
    ];
    let plan = world
        .propose(vec![branch("pr-1", false, steps)])
        .expect("propose");
    world.approve(plan);
    world.finish("pr-1-api", "done", None).expect("finish");
    for step in ["docs", "page"] {
        assert_eq!(world.step_state(plan, "pr-1", step), StepState::Working);
    }

    let place = |id: &str| StepPlace {
        folder: format!("/worktrees/{id}").into(),
        git_branch: format!("intendo/{id}"),
    };
    let jobs = world.jobs.iter().filter_map(|job| match job {
        Job::StartStep { id, goes_on_in, .. } => Some((id.clone(), goes_on_in.clone())),
        Job::RemoveStep { step, .. } => Some(("removed".into(), Some(step.clone()))),
        _ => None,
    });
    assert_eq!(
        jobs.collect::<Vec<_>>(),
        [
            ("api".into(), None),
            ("docs".into(), Some(place("api"))),
            // There is only one, and only one can have it.
            ("page".into(), None),
            ("removed".into(), Some(place("api"))),
        ]
    );
}
