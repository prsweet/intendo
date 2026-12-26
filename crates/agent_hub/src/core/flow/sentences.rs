//! One test for each thing that `docs/intendo/architecture.md` says about how a plan
//! runs and what agents are told, where no other test says it.

use agent_hub_client::{AskManager, DecideStep, NewAgent, StepDecision, Tell};

use super::*;

fn ask(world: &mut World, from: &str, question: &str) {
    let ask = AskManager {
        question: question.into(),
    };
    let caller = Caller::Agent(world.address_of(from));
    world
        .core
        .ask_manager(&caller, ask, world.now_ms)
        .expect("ask");
    world.settle();
}

fn tell(world: &mut World, from: &str, to: &str, message: &str) {
    let tell = Tell {
        to: to.into(),
        message: message.into(),
    };
    let caller = Caller::Agent(world.address_of(from));
    world.core.tell(&caller, tell, world.now_ms).expect("tell");
    world.settle();
}

/// One approved branch.
fn approved(manager: bool, steps: Vec<StepDraft>) -> (World, PlanId) {
    let mut world = World::new();
    let plan = world
        .propose(vec![branch("pr-1", manager, steps)])
        .expect("propose");
    world.approve(plan);
    (world, plan)
}

#[test]
fn a_newer_proposal_of_the_same_agent_replaces_the_older_one() {
    let mut world = World::new();
    let steps = || vec![branch("pr-1", false, vec![writes("api", None)])];
    let older = world.propose(steps()).expect("propose");
    let newer = world.propose(steps()).expect("propose");
    assert_eq!(
        world.core.plan(older).expect("plan").state,
        PlanState::Cancelled
    );
    assert_eq!(
        world.core.plan(newer).expect("plan").state,
        PlanState::Proposed
    );
}

#[test]
fn an_approval_names_the_new_agents_that_are_to_be_saved() {
    let mut world = World::new();
    let expert = |effort: Option<&str>| {
        AgentChoice::New(NewAgent {
            name: "cart-expert".into(),
            cli: "claude".into(),
            model: None,
            effort: effort.map(Into::into),
            instructions: "Know the cart".into(),
            why: "Nobody knows it".into(),
        })
    };
    let (mut step, mut docs) = (writes("api", None), writes("docs", None));
    step.who = expert(None);
    docs.who = expert(Some("low"));
    let plan = world
        .propose(vec![branch("pr-1", false, vec![step, docs])])
        .expect("propose");
    let decide = DecidePlan {
        id: plan,
        decision: Decision::Approve {
            choices: vec![],
            limits: Default::default(),
        },
    };
    let new = world.core.agents_to_save(&decide).expect("agents");
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].name, "cart-expert");
    assert_eq!(new[0].instructions, "Know the cart");
    world.approve(plan);
    let heard = world.core.hear_user(&Caller::Agent(USER_AGENT.into()));
    assert_eq!(heard.expect("heard"), Vec::<String>::new());
    let steps = world.core.plan(plan).expect("plan").branches[0]
        .steps
        .clone();
    assert_eq!(steps[0].draft.who, saved("cart-expert"));
    let with_less_effort = AgentChoice::Saved {
        name: "cart-expert".into(),
        model: None,
        effort: Some("low".into()),
    };
    assert_eq!(steps[1].draft.who, with_less_effort);
}

#[test]
fn a_branch_starts_when_those_it_builds_on_are_ready() {
    let mut world = World::new();
    let mut second = branch("pr-2", false, vec![writes("docs", None)]);
    second.after = vec![BranchId("pr-1".into())];
    let plan = world
        .propose(vec![
            branch("pr-1", false, vec![writes("api", None)]),
            second,
        ])
        .expect("propose");
    world.approve(plan);
    assert_eq!(world.state(plan, "pr-2"), BranchState::Waiting);
    world.finish("pr-1-api", "done", None).expect("finish");
    assert_eq!(world.state(plan, "pr-2"), BranchState::Working);
    let builds_on = world.jobs.iter().find_map(|job| match job {
        Job::StartBranch {
            name, builds_on, ..
        } if name == "pr-2" => Some(builds_on.len()),
        _ => None,
    });
    assert_eq!(builds_on, Some(1));
}

#[test]
fn no_more_employees_than_the_limit_work_at_once() {
    let mut world = World::new();
    let mut limited = branch("pr-1", false, vec![writes("a", None), writes("b", None)]);
    limited.limit = 1;
    let plan = world.propose(vec![limited]).expect("propose");
    world.approve(plan);
    assert_eq!(world.started(), ["pr-1-a"]);
    world.finish("pr-1-a", "done", None).expect("finish");
    assert_eq!(world.started(), ["pr-1-a", "pr-1-b"]);
}

#[test]
fn a_reviewer_works_where_the_writer_does_and_a_reader_in_the_branch() {
    let steps = vec![
        step("look-around", StepKind::Read, &[]),
        writes("api", None),
        reviews("look", "api"),
    ];
    let (mut world, _) = approved(false, steps);
    world.finish("pr-1-api", "done", None).expect("finish");
    let directory = |name: &str| {
        let launches = world.launches.iter();
        let mut launches = launches.filter(|(_, it)| it.name.as_deref() == Some(name));
        launches.next().and_then(|(_, it)| it.directory.clone())
    };
    assert_eq!(directory("pr-1-look"), directory("pr-1-api"));
    assert_eq!(
        directory("pr-1-look-around"),
        Some("/worktrees/pr-1/branch".into())
    );
}

#[test]
fn a_branch_that_moved_during_the_review_is_brought_in_and_checked_again() {
    let steps = vec![writes("api", Some("true")), reviews("look", "api")];
    let (mut world, plan) = approved(false, steps);
    world.finish("pr-1-api", "done", None).expect("finish");
    world.moves = 1;
    world
        .finish("pr-1-look", "fine", Some(Verdict::Good))
        .expect("finish");
    let jobs = world.jobs.iter();
    let checks = jobs.filter(|job| matches!(job, Job::Check { .. }));
    assert_eq!(checks.count(), 2);
    assert!(matches!(
        world.step_state(plan, "pr-1", "api"),
        StepState::Done { .. }
    ));
}

#[test]
fn everything_that_reviews_found_comes_back_at_once_and_the_same_reviewers_look_again() {
    let steps = vec![
        writes("api", None),
        reviews("look", "api"),
        reviews("test", "api"),
    ];
    let (mut world, plan) = approved(false, steps);
    world.finish("pr-1-api", "done", None).expect("finish");
    let needs_changes = Some(Verdict::NeedsChanges);
    world
        .finish("pr-1-look", "no empty cart", needs_changes)
        .expect("finish");
    world
        .finish("pr-1-test", "no test", needs_changes)
        .expect("finish");
    let writer = world.address_of("pr-1-api");
    let found = world.typed_to(&writer);
    assert!(
        found.contains("no empty cart") && found.contains("no test"),
        "{found}"
    );
    let step = world.core.plan(plan).expect("plan").branches[0].steps[0].clone();
    assert_eq!(step.returned, 1);
    let started = world.started().len();
    world.finish("pr-1-api", "fixed", None).expect("finish");
    assert_eq!(world.started().len(), started, "nobody new");
    let reviewer = world.address_of("pr-1-look");
    assert!(world.typed_to(&reviewer).contains("Look at it again"));
}

#[test]
fn a_manager_stays_until_the_branch_is_merged() {
    let (mut world, plan) = approved(true, vec![writes("api", None)]);
    world.finish("pr-1-api", "done", None).expect("finish");
    world.finish("pr-1", "all there", None).expect("finish");
    let manager = world.address_of("pr-1");
    assert!(world.core.terminals.contains_key(&manager));
    world.merge(plan, "pr-1").expect("merge");
    assert!(!world.core.terminals.contains_key(&manager));
    assert_eq!(world.core.plan(plan).expect("plan").state, PlanState::Done);
}

#[test]
fn a_change_that_leaves_out_a_managers_steps_keeps_them_and_a_new_goal_makes_it_work_again() {
    let (mut world, plan) = approved(true, vec![writes("api", None)]);
    world.finish("pr-1-api", "done", None).expect("finish");
    world.finish("pr-1", "all there", None).expect("finish");
    let mut other = branch("pr-1", true, vec![]);
    other.goal = "Make it fast too".into();
    world.change(plan, vec![other]);
    world.approve(plan);
    assert_eq!(world.state(plan, "pr-1"), BranchState::Working);
    let branch = world.core.plan(plan).expect("plan").branches[0].clone();
    assert_eq!(branch.steps.len(), 1);
    let manager = world.address_of("pr-1");
    assert!(world.typed_to(&manager).contains("Make it fast too"));
}

#[test]
fn after_a_conflict_the_next_writer_gets_both_versions() {
    let (mut world, plan) = approved(true, vec![writes("api", None)]);
    world.finish("pr-1-api", "done", None).expect("finish");
    world.finish("pr-1", "all there", None).expect("finish");
    world.merge = Merge::Conflict(vec!["cart.rs".into()]);
    assert!(world.merge(plan, "pr-1").is_err());
    let send_back = DecideBranch {
        plan,
        branch: BranchId("pr-1".into()),
        decision: BranchDecision::SendBack {
            note: "Please sort it out".into(),
        },
    };
    world
        .core
        .decide_branch(&Caller::Editor, send_back, world.now_ms)
        .expect("send back");
    world.settle();
    let manager = world.address_of("pr-1");
    let told = world.typed_to(&manager);
    assert!(
        told.contains("Please sort it out") && told.contains("cart.rs"),
        "{told}"
    );
    let steps = ChangeBranch {
        steps: vec![writes("api", None), writes("join", None)],
        why: "Both changed cart.rs".into(),
    };
    let caller = Caller::Agent(manager);
    world
        .core
        .change_branch(&caller, steps, world.now_ms)
        .expect("plan");
    world.settle();
    let brought_in = world.jobs.iter().rev().find_map(|job| match job {
        Job::StartStep { id, bring_in, .. } if id == "join" => bring_in.clone(),
        _ => None,
    });
    assert_eq!(brought_in.as_deref(), Some("main"));
}

#[test]
fn whoever_proposed_hears_what_the_user_wants_changed_and_what_is_ready_or_failed() {
    let mut world = World::new();
    let branches = || {
        vec![
            branch("pr-1", false, vec![writes("api", None)]),
            branch("pr-2", false, vec![writes("docs", Some("false"))]),
        ]
    };
    let plan = world.propose(branches()).expect("propose");
    let changes = DecidePlan {
        id: plan,
        decision: Decision::AskForChanges {
            note: "Add tests".into(),
        },
    };
    world
        .core
        .decide_plan(&Caller::Editor, changes, world.now_ms)
        .expect("ask for changes");
    world.settle();
    assert!(world.typed_to(USER_AGENT).contains("Add tests"));

    let plan = world.propose(branches()).expect("propose");
    world.approve(plan);
    world.finish("pr-1-api", "done", None).expect("finish");
    world.checks = std::iter::repeat_n(Err("broken".to_owned()), 4).collect();
    for _ in 0..4 {
        world.finish("pr-2-docs", "done", None).expect("finish");
    }
    let told = world.typed_to(USER_AGENT);
    assert!(
        told.contains("`pr-1` of plan 2 is ready for the user"),
        "{told}"
    );
    assert!(told.contains("`docs` of `pr-2`"), "{told}");
}

#[test]
fn a_question_goes_up_and_its_answer_comes_back() {
    let (mut world, _) = approved(true, vec![writes("api", None)]);
    ask(&mut world, "pr-1-api", "Which currency?");
    let manager = world.address_of("pr-1");
    assert!(world.typed_to(&manager).contains("Which currency?"));
    assert_eq!(world.need_of("pr-1-api"), None);

    ask(&mut world, "pr-1", "Which one does the user want?");
    assert!(world.typed_to(USER_AGENT).contains("the user want?"));
    tell(&mut world, "pr-1", "api", "Euro");
    let writer = world.address_of("pr-1-api");
    assert!(world.typed_to(&writer).contains("Euro"));
}

#[test]
fn a_question_with_nobody_above_is_the_users() {
    let (mut world, _) = approved(false, vec![writes("api", None)]);
    let own = Caller::Agent(USER_AGENT.into());
    world
        .core
        .terminal_ended(USER_AGENT, End::Finished, world.now_ms);
    ask(&mut world, "pr-1-api", "Which currency?");
    assert!(matches!(
        world.need_of("pr-1-api"),
        Some(Need::Answer { .. })
    ));
    assert!(world.core.party_of(&own).is_err());
}

#[test]
fn an_agent_that_stops_without_finish_is_reminded_once_and_then_needs_the_user() {
    let (mut world, plan) = approved(false, vec![writes("api", None)]);
    let writer = world.address_of("pr-1-api");
    let reminders = world
        .typed_to(&writer)
        .matches("without calling `finish`")
        .count();
    assert_eq!(reminders, 1);
    assert_eq!(world.need_of("pr-1-api"), Some(Need::Unfinished));
    assert_eq!(world.step_state(plan, "pr-1", "api"), StepState::Working);
}

#[test]
fn an_agent_that_does_not_get_ready_needs_the_user() {
    let (mut world, _) = approved(false, vec![writes("api", None)]);
    let writer = world.address_of("pr-1-api");
    let now_ms = world.now_ms;
    world.core.terminal_updated(&writer, now_ms, |record| {
        record.status = None;
    });
    if let Some(terminal) = world.core.terminals.get_mut(&writer) {
        terminal.startup = Some(super::super::terminals::Startup {
            introduction: None,
            ready_when_quiet: false,
            since_ms: now_ms,
            on_the_line: None,
        });
    }
    world.now_ms += 15_000;
    world.settle();
    assert_eq!(world.need_of("pr-1-api"), Some(Need::Start));
}

#[test]
fn a_program_that_ends_fails_its_step() {
    let (mut world, plan) = approved(false, vec![writes("api", None)]);
    let writer = world.address_of("pr-1-api");
    world
        .core
        .terminal_ended(&writer, End::Finished, world.now_ms);
    world.settle();
    assert!(matches!(
        world.step_state(plan, "pr-1", "api"),
        StepState::Failed { .. }
    ));
}

#[test]
fn the_hub_looks_again_by_itself_once_an_agent_has_stopped_for_good() {
    let (mut world, _) = approved(false, vec![writes("api", None)]);
    let writer = world.address_of("pr-1-api");
    // Nothing else happens in this world, so only the hub's own waking finds it.
    world.now_ms += 100_000;
    world.ends_its_turn(&writer);
    assert_eq!(world.need_of("pr-1-api"), None);
    let wake_ms = world.core.wake_ms().expect("a time to look again");
    world.core.advance(wake_ms);
    assert_eq!(world.need_of("pr-1-api"), Some(Need::Unfinished));
}

#[test]
fn the_goal_is_told_to_everybody_and_who_does_the_work_only_to_the_manager() {
    let mut world = World::new();
    let mut draft = branch("pr-1", true, vec![writes("api", None)]);
    draft.staffing = Some("a haiku writer".into());
    let plan = world.propose(vec![draft]).expect("propose");
    world.approve(plan);
    let manager = world.message_of("pr-1");
    assert!(manager.contains("Make it work") && manager.contains("a haiku writer"));
    let writer = world.message_of("pr-1-api");
    assert!(writer.contains("Make it work") && !writer.contains("haiku"));
}

#[test]
fn a_reviewer_hears_what_the_manager_told_the_writer() {
    let steps = vec![writes("api", None), reviews("look", "api")];
    let (mut world, _) = approved(true, steps);
    tell(&mut world, "pr-1", "api", "Leave the cache files alone");
    world.finish("pr-1-api", "done", None).expect("finish");
    assert!(
        world
            .message_of("pr-1-look")
            .contains("Leave the cache files alone")
    );

    world
        .finish(
            "pr-1-look",
            "a case is missing",
            Some(Verdict::NeedsChanges),
        )
        .expect("review");
    tell(&mut world, "pr-1", "api", "That case can wait");
    world.finish("pr-1-api", "done", None).expect("finish");
    let reviewer = world.address_of("pr-1-look");
    assert!(world.typed_to(&reviewer).contains("That case can wait"));
}

#[test]
fn an_agent_whose_cli_reports_an_error_is_not_reminded_and_its_manager_hears_why() {
    let mut world = World::new();
    world.broken = Some("pr-1-api");
    let plan = world
        .propose(vec![branch("pr-1", true, vec![writes("api", None)])])
        .expect("propose");
    world.approve(plan);
    let writer = world.address_of("pr-1-api");
    assert!(!world.typed_to(&writer).contains("without calling `finish`"));
    let manager = world.address_of("pr-1");
    let heard = world.typed_to(&manager);
    assert_eq!(heard.matches("not supported with your account").count(), 1);
    assert_eq!(world.need_of("pr-1-api"), None);
    let state = world.core.project_state(Path::new(&world.root));
    let agent = state.agents.iter().find(|agent| agent.address == writer);
    assert_eq!(agent.expect("the writer").status, AgentStatus::Error);
}

#[test]
fn a_check_that_fails_the_same_way_twice_is_brought_to_the_manager() {
    let (mut world, _) = approved(true, vec![writes("api", Some("run-it"))]);
    let manager = world.address_of("pr-1");
    for (run, seconds) in ["0.01", "0.02"].into_iter().enumerate() {
        world
            .checks
            .push_back(Err(format!("no tests found in {seconds}s")));
        world.finish("pr-1-api", "done", None).expect("finish");
        let is_told = world
            .typed_to(&manager)
            .contains("The check itself may be wrong");
        assert_eq!(is_told, run == 1);
    }
    let writer = world.address_of("pr-1-api");
    assert!(world.typed_to(&writer).contains("as Intendo committed it"));
}

#[test]
fn the_project_manager_hears_what_the_user_approved_differently() {
    let mut world = World::new();
    let steps = vec![writes("api", None), writes("docs", None)];
    let plan = world
        .propose(vec![branch("pr-1", false, steps)])
        .expect("propose");
    let branch = BranchId("pr-1".into());
    let decision = Decision::Approve {
        choices: vec![ChosenAgent {
            branch: branch.clone(),
            step: Some(StepId("docs".into())),
            who: AgentChoice::Saved {
                name: "worker".into(),
                model: Some("haiku".into()),
                effort: Some("low".into()),
            },
        }],
        limits: [(branch, 5)].into_iter().collect(),
    };
    let decide = DecidePlan { id: plan, decision };
    world
        .core
        .decide_plan(&Caller::Editor, decide, world.now_ms)
        .expect("approved");
    let heard = world.core.hear_user(&Caller::Agent(USER_AGENT.into()));
    assert_eq!(
        heard.expect("heard"),
        [
            "The user approved plan 1 with changes: step `docs` of `pr-1` goes to `worker` on \
             haiku with low effort, `pr-1` has up to 5 agents at once."
        ]
    );
}

#[test]
fn the_project_manager_hears_once_what_the_user_did() {
    let (mut world, plan) = approved(true, vec![writes("api", None)]);
    let writer = world.address_of("pr-1-api");
    world.core.stop(&Caller::Editor, &writer).expect("stopped");
    let manager = Caller::Agent(USER_AGENT.into());
    let heard = world.core.hear_user(&manager).expect("heard");
    assert!(
        heard.iter().any(|it| it.contains("stopped pr-1-api")),
        "{heard:?}"
    );
    assert_eq!(
        world.core.hear_user(&manager).expect("heard"),
        Vec::<String>::new()
    );
    assert!(world.core.plan(plan).is_ok());
}

#[test]
fn a_message_to_the_project_manager_begins_with_what_the_user_did() {
    let (mut world, plan) = approved(false, vec![writes("api", None)]);
    world
        .core
        .decide_step(
            &Caller::Editor,
            DecideStep {
                plan,
                branch: agent_hub_client::BranchId("pr-1".into()),
                step: agent_hub_client::StepId("api".into()),
                decision: StepDecision::Accept,
            },
            world.now_ms,
        )
        .expect("accepted");
    world.settle();
    let above = world.typed_to(USER_AGENT);
    assert!(
        above.contains("Since you last heard: The user accepted step `api`"),
        "{above}"
    );
}
