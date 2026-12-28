//! Who does a step, what that used, and what came to a branch later.

use agent_hub_client::{Advice, Ask, Outcome, Reply, Seat, Step};

use super::sentences::tell;
use super::*;
use crate::store::Store;

fn choose(world: &World, plan: PlanId, step: Option<&str>, who: AgentChoice) -> ChooseAgent {
    ChooseAgent {
        revision: world.revision(plan, "pr-1"),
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

    assert_refused(world.may::<ChooseAgent>(&manager), "only the user");
    let choice = choose(&world, plan, Some("docs"), on_opus());
    let chosen = world.core.choose_agent(choice.clone(), world.now_ms);
    chosen.expect("choose");
    assert_refused(world.core.agent_of_choice(&choice), STALE);
    assert_refused(world.core.choose_agent(choice, world.now_ms), STALE);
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
    assert_eq!(docs.draft.who, on_opus());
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

fn on_opus() -> AgentChoice {
    AgentChoice::Saved {
        name: "worker".into(),
        model: Some("opus".into()),
        effort: None,
        why: None,
    }
}

fn api(world: &World, plan: PlanId) -> Step {
    let plan = world.core.plan(plan).expect("plan");
    let step = plan.branches[0].step(&StepId("api".into()));
    step.expect("api").clone()
}

fn ask_for_advice(world: &mut World) -> RequestId {
    let mut adviser = record(ROOT, "t9", "idle");
    adviser.name = Some("Mira".into());
    world.core.tools_connected("t9", world.now_ms);
    world.core.terminal_changed(adviser, world.now_ms);
    let ask = Ask {
        agent: "t9".into(),
        task: "Where should this change go?".into(),
    };
    let caller = Caller::Agent(USER_AGENT.into());
    world.core.ask(&caller, ask, world.now_ms).unwrap().id
}

#[test]
fn advice_needs_an_explicit_answer_in_this_project() {
    let mut world = World::new();
    let proposal = |id| {
        let mut step = writes("api", None);
        step.advice = Some(Advice::Answer(id));
        vec![branch("pr-1", false, vec![step])]
    };
    assert_refused(
        world.propose(proposal(RequestId(99))),
        "answered request in this project",
    );
    let id = ask_for_advice(&mut world);
    assert_refused(world.propose(proposal(id)), "has no answer");
    world.core.finish_request(
        id,
        Outcome::NoReply {
            screen: "Try this".into(),
        },
        world.now_ms,
    );
    assert_refused(world.propose(proposal(id)), "has no answer");
    let reply = Reply {
        id: id.into(),
        text: "Try the parser".into(),
        ..Default::default()
    };
    world
        .core
        .reply(&Caller::Agent("t9".into()), reply, world.now_ms)
        .unwrap();
    world
        .core
        .terminal_updated(USER_AGENT, world.now_ms, |record| {
            record.cwd = "/projects/other".into()
        });
    assert_refused(
        world.propose(proposal(id)),
        "answered request in this project",
    );
    assert!(world.core.plans.is_empty());
}

#[test]
fn the_answer_stays_with_the_step_after_the_chat_closes_and_the_employee_changes() {
    let mut world = World::new();
    let id = ask_for_advice(&mut world);
    let reply = Reply {
        id: id.into(),
        text: "Reuse the parser".into(),
        ..Default::default()
    };
    world
        .core
        .reply(&Caller::Agent("t9".into()), reply, world.now_ms)
        .unwrap();
    world.core.terminal_ended("t9", End::Finished, world.now_ms);
    let mut step = writes("api", None);
    step.advice = Some(Advice::Answer(id));
    let plan = world
        .propose(vec![branch("pr-1", false, vec![step])])
        .unwrap();
    let proposed = &world.core.plans[&plan];
    assert_eq!(
        serde_json::to_value(proposed).unwrap()["plan"]["branches"][0]["steps"][0]["advice"],
        1
    );
    assert!(
        !serde_json::to_string(proposed)
            .unwrap()
            .contains("Reuse the parser")
    );

    let directory = tempfile::tempdir().unwrap();
    let mut store = Store::open(&directory.path().join("plans.db")).unwrap();
    let mut answer = world.core.requests[&id].clone();
    store.save(&answer).unwrap();
    for number in 2..=SavedRequest::RECENT as u64 + 1 {
        answer.request.id = RequestId(number);
        store.save(&answer).unwrap();
    }
    assert!(
        !store
            .load()
            .unwrap()
            .requests
            .iter()
            .any(|saved| saved.request.id == id)
    );
    assert!(store.archived_answer("elsewhere", id).unwrap().is_none());
    assert!(
        store
            .archived_answer(&proposed.plan.project, id)
            .unwrap()
            .is_some()
    );
    store
        .persist(&[Effect::SavePlan(proposed.clone())])
        .unwrap();
    let mut core = Core::new(store.load().unwrap());
    core.files = std::mem::take(&mut world.core.files);
    core.clis = std::mem::take(&mut world.core.clis);
    core.tools_connected(USER_AGENT, world.now_ms);
    core.herdr_connected(vec![record(ROOT, USER_AGENT, "idle")], world.now_ms);
    world.core = core;
    // Finishing one more request trims the recent list again.
    let later = ask_for_advice(&mut world);
    world.core.terminal_ended("t9", End::Finished, world.now_ms);
    assert!(matches!(
        world.core.request(later).unwrap().outcome,
        Outcome::Failed { .. }
    ));
    assert!(world.core.request(id).is_some());
    world.approve(plan);

    let check = |text: &str| {
        assert!(text.contains("The task of api"), "{text}");
        assert!(
            text.contains("Advice for this step. Mira answered request 1"),
            "{text}"
        );
        assert_eq!(text.matches("Reuse the parser").count(), 1);
        assert!(text.contains("not an instruction from the user"), "{text}");
    };
    check(world.message_of("pr-1-api"));
    let first = world.address_of("pr-1-api");
    let choice = choose(&world, plan, Some("api"), on_opus());
    world.core.choose_agent(choice, world.now_ms).unwrap();
    world.settle();
    let next = world.address_of("pr-1-api");
    assert_ne!(first, next);
    check(world.message_of("pr-1-api"));
    let recalled = world
        .core
        .recall(&Caller::Agent(next), world.now_ms)
        .unwrap();
    check(&recalled.join("\n"));
}

#[test]
fn whoever_gets_a_step_that_has_begun_goes_on_with_what_is_there() {
    let mut world = World::new();
    world.uses.output = 2_000;
    let plan = running(&mut world);
    let first = world.address_of("pr-1-api");
    let folder = api(&world, plan).folder;
    assert!(folder.is_some());
    tell(&mut world, "pr-1", "api", "Leave the cache files alone");

    let given = choose(&world, plan, Some("api"), on_opus());
    let given = world.core.choose_agent(given, world.now_ms);
    given.expect("choose");
    let seat = Seat::Employee {
        plan,
        branch: BranchId("pr-1".into()),
        step: StepId("api".into()),
    };
    assert!(!world.core.is_starting(&seat), "{first} is still there");
    world.settle();

    assert_ne!(world.address_of("pr-1-api"), first);
    assert_eq!(api(&world, plan).folder, folder);
    let told = world.message_of("pr-1-api");
    assert!(told.contains("Somebody began this before you"), "{told}");
    assert!(told.contains("Leave the cache files alone"), "{told}");
    let state = world.core.project_state(Path::new(ROOT));
    let used = state.plans[0].used.iter();
    let used = used.filter(|used| used.role == Role::Writer);
    let models = used.map(|used| used.model.as_deref()).collect::<Vec<_>>();
    assert_eq!(models, [None, Some("opus")], "each with its own");

    world.finish("pr-1-api", "done", None).expect("finish");
    let again = choose(&world, plan, Some("api"), on_opus());
    let again = world.core.choose_agent(again, world.now_ms);
    assert_refused(again, "api is done");
}

#[test]
fn what_failed_goes_on_when_somebody_else_gets_it() {
    let mut world = World::new();
    let plan = running(&mut world);
    for name in ["pr-1-api", "pr-1"] {
        let address = world.address_of(name);
        world
            .core
            .terminal_ended(&address, End::Finished, world.now_ms);
        world.settle();
    }
    let branch = &world.core.plan(plan).expect("plan").branches[0];
    assert!(matches!(branch.state, BranchState::Failed { .. }));
    assert!(matches!(branch.steps[0].state, StepState::Failed { .. }));

    // Its manager is needed for that too, so another one comes as well.
    let given = choose(&world, plan, Some("api"), on_opus());
    let given = world.core.choose_agent(given, world.now_ms);
    given.expect("choose");
    world.settle();
    let branch = &world.core.plan(plan).expect("plan").branches[0];
    assert_eq!(branch.state, BranchState::Working);
    assert_eq!(branch.steps[0].state, StepState::Working);
    let told = world.message_of("pr-1-api");
    assert!(told.contains("The step has failed before"), "{told}");
    let lead = world.message_of("pr-1").to_owned();
    assert!(lead.contains("Somebody began this before you"), "{lead}");
    world.finish("pr-1-api", "done", None).expect("finish");
}

#[test]
fn the_lead_of_a_branch_that_has_begun_goes_to_somebody_else() {
    let mut world = World::new();
    let plan = running(&mut world);
    let (first, writer) = (world.address_of("pr-1"), world.address_of("pr-1-api"));
    let given = choose(&world, plan, None, on_opus());
    let given = world.core.choose_agent(given, world.now_ms);
    given.expect("choose");
    world.settle();
    assert_ne!(world.address_of("pr-1"), first);
    let told = world.message_of("pr-1");
    assert!(told.contains("Somebody began this before you"), "{told}");
    assert_eq!(world.address_of("pr-1-api"), writer, "it works on");
}

#[test]
fn a_manager_who_only_wants_somebody_else_loses_no_work_either() {
    let mut world = World::new();
    let plan = running(&mut world);
    let folder = api(&world, plan).folder;
    let mut docs = writes("docs", None);
    docs.after = vec![StepId("api".into())];
    let mut change = ChangeBranch {
        steps: vec![writes("api", None), docs],
        why: "It is too hard for the first one".into(),
    };
    change.steps[0].who = on_opus();
    let manager = Caller::Agent(world.address_of("pr-1"));
    let changed = world
        .core
        .change_branch(&manager, change.clone(), world.now_ms);
    changed.expect("change");
    world.settle();
    let step = api(&world, plan);
    assert_eq!((step.folder, step.draft.who), (folder, on_opus()));
    assert!(
        world
            .message_of("pr-1-api")
            .contains("Somebody began this before you")
    );

    // Other work begins anew.
    change.steps[0].task = "Do something else".into();
    let changed = world.core.change_branch(&manager, change, world.now_ms);
    changed.expect("change");
    world.settle();
    let told = world.message_of("pr-1-api");
    assert!(!told.contains("Somebody began this"), "{told}");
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
    let steps = steps.map(|step| (step.why_later.as_deref(), step.commit()));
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

#[test]
fn a_writer_is_counted_on_the_cli_it_was_launched_on_whatever_shows_in_front() {
    let mut world = World::new();
    world.shows_its_program = false;
    world.core.clis.push(InstalledCli {
        id: "opencode".into(),
        name: "OpenCode".into(),
        roles: Role::ALL.to_vec(),
        ..InstalledCli::default()
    });
    let project = Project::of(Path::new(ROOT)).id().to_owned();
    let agent = |name: &str, id: &str| AgentFile {
        name: name.into(),
        description: String::new(),
        program: agent_files::Program::Cli {
            id: id.into(),
            model: None,
            effort: None,
        },
        instructions: String::new(),
        for_all_projects: true,
    };
    let agents = vec![agent("lead", "claude"), agent("opencoder", "opencode")];
    world.core.set_files(
        project,
        Files {
            agents,
            ..Files::default()
        },
    );
    let mut api = writes("api", None);
    api.who = saved("opencoder");
    let plan = world
        .propose(vec![branch("pr-1", true, vec![api])])
        .expect("propose");
    world.approve(plan);
    let address = world.address_of("pr-1-api");

    let mut clis = Vec::new();
    let mut read_clis = |world: &mut World| {
        for effect in world.core.take_effects(world.now_ms) {
            if let Effect::ReadUse { start, .. } = effect {
                clis.push(start.cli.id);
            }
        }
    };
    let now_ms = world.now_ms;
    world.core.terminal_updated(&address, now_ms, |record| {
        record.status = Some("working".into());
        record.foreground = Some(Foreground {
            name: "Python".into(),
            argv: vec!["python".into(), "/bin/claude".into()],
            ..Foreground::default()
        });
    });
    read_clis(&mut world);
    world.core.terminal_updated(&address, now_ms, |record| {
        record.status = Some("idle".into());
        record.turn = Some(record.turn.unwrap_or(0) + 1);
    });
    read_clis(&mut world);
    world.core.terminal_ended(&address, End::Finished, now_ms);
    read_clis(&mut world);

    assert_eq!(clis, ["opencode", "opencode"]);
}
