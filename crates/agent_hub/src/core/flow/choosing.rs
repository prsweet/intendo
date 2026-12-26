//! Who does a step, what that used, and what came to a branch later.

use super::*;

fn choose(plan: PlanId, step: Option<&str>, who: AgentChoice) -> ChooseAgent {
    ChooseAgent {
        plan,
        chosen: ChosenAgent {
            branch: BranchId("pr-1".into()),
            step: step.map(|step| StepId(step.into())),
            who,
        },
    }
}

/// `api` runs, and `docs` waits for it.
fn running(world: &mut World) -> PlanId {
    let mut docs = writes("docs", None);
    docs.after = vec![StepId("api".into())];
    let steps = vec![writes("api", None), docs];
    let plan = world
        .propose(vec![branch("pr-1", true, steps)])
        .expect("propose");
    world.approve(plan);
    plan
}

#[test]
fn the_user_gives_a_step_that_waits_to_somebody_else() {
    let mut world = World::new();
    let plan = running(&mut world);
    let manager = Caller::Agent(world.address_of("pr-1"));
    let on_opus = AgentChoice::Saved {
        name: "worker".into(),
        model: Some("opus".into()),
        effort: None,
    };

    let mut choice = |caller: &Caller, step| {
        let choice = choose(plan, step, on_opus.clone());
        world.core.choose_agent(caller, choice, world.now_ms)
    };
    assert_refused(choice(&manager, Some("docs")), "only the user");
    assert_refused(choice(&Caller::Editor, Some("api")), "works on it already");
    assert_refused(choice(&Caller::Editor, None), "works on it already");
    choice(&Caller::Editor, Some("docs")).expect("choose");
    world.settle();

    // The manager may change what is done, and not by whom.
    let mut docs = writes("docs", None);
    docs.after = vec![StepId("api".into())];
    docs.task = "Write less".into();
    let change = ChangeBranch {
        steps: vec![writes("api", None), docs],
        why: "Less is enough".into(),
    };
    let plan_now = world.core.change_branch(&manager, change, world.now_ms);
    let plan_now = plan_now.expect("change");
    let docs = plan_now.branches[0].step(&StepId("docs".into()));
    let docs = docs.expect("docs");
    assert_eq!(docs.draft.who, on_opus);
    assert!(docs.is_users_choice);
    assert_eq!(docs.why_later.as_deref(), Some("Less is enough"));

    world.settle();
    let told = world.typed_to(&world.address_of("pr-1"));
    assert!(told.contains("The user gave step `docs`"), "{told}");
    world.finish("pr-1-api", "done", None).expect("finish");
    let (_, docs) = world.launches.last().expect("docs started");
    assert_eq!(docs.name.as_deref(), Some("pr-1-docs"));
    assert!(matches!(
        &docs.program,
        Program::Agent { model: Some(model), .. } if model == "opus"
    ));
}

#[test]
fn a_step_that_comes_later_says_why_and_a_done_one_where_its_work_is() {
    let mut world = World::new();
    let plan = running(&mut world);
    world.finish("pr-1-api", "done", None).expect("finish");
    let manager = Caller::Agent(world.address_of("pr-1"));
    let mut docs = writes("docs", None);
    docs.after = vec![StepId("api".into())];
    let mut change = ChangeBranch {
        steps: vec![writes("api", None), docs, writes("fix", None)],
        why: " ".into(),
    };
    assert_refused(
        world
            .core
            .change_branch(&manager, change.clone(), world.now_ms),
        "say in `why`",
    );
    change.why = "The review found a bug".into();
    world
        .core
        .change_branch(&manager, change, world.now_ms)
        .expect("change");
    world.settle();

    let plan = world.core.plan(plan).expect("plan");
    let steps = plan.branches[0].steps.iter();
    let steps = steps.map(|step| (step.why_later.as_deref(), step.commit.as_deref()));
    assert_eq!(
        steps.collect::<Vec<_>>(),
        [
            (None, Some("cab")),
            (None, None),
            (Some("The review found a bug"), None)
        ]
    );
}

#[test]
fn what_agents_used_is_kept_for_each_start_and_teaches_the_next_estimate() {
    let mut world = World::new();
    world.uses.output = 2_000;
    let plan = running(&mut world);
    world.finish("pr-1-api", "done", None).expect("finish");
    world.finish("pr-1-docs", "done", None).expect("finish");
    world.finish("pr-1", "all done", None).expect("finish");
    world.merge(plan, "pr-1").expect("merge");

    let state = world.core.project_state(Path::new(ROOT));
    let used = &state.plans[0].used;
    let count = |role| used.iter().filter(|used| used.role == role).count();
    assert_eq!(count(Role::Writer), 2, "{used:?}");
    assert_eq!(count(Role::BranchManager), 1, "{used:?}");
    let writers = state.typical.iter().find(|it| it.role == Role::Writer);
    let writers = writers.expect("known by now");
    assert_eq!((writers.tokens, writers.seats), (10_000, 2));
    let elsewhere = world.core.project_state(Path::new("/another"));
    assert_eq!(elsewhere.typical, state.typical, "there is nothing better");

    // It is saved with the plan, so another hub knows it too.
    world.replace_hub();
    let after = world.core.project_state(Path::new(ROOT));
    assert_eq!(after.typical, state.typical);
}
