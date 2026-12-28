//! One test for each thing that `docs/intendo/architecture.md` says about how a plan
//! runs and what agents are told, where no other test says it.

use agent_hub_client::{
    About, AskManager, DecideStep, NewAgent, Remember, Seat, StepDecision, Tell,
};

use super::*;
use crate::core::seats::{HUB_LABEL, SEAT_LABEL};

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

pub(super) fn tell(world: &mut World, from: &str, to: &str, message: &str) {
    let tell = Tell {
        to: to.into(),
        message: message.into(),
    };
    let caller = Caller::Agent(world.address_of(from));
    world.core.tell(&caller, tell, world.now_ms).expect("tell");
    world.settle();
}

/// One approved branch.
pub(super) fn approved(manager: bool, steps: Vec<StepDraft>) -> (World, PlanId) {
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
        about: agent_hub_client::Proposed::Plan,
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
        why: None,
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
            owner, builds_on, ..
        } if owner.branch.0 == "pr-2" => Some(builds_on.len()),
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
    assert_eq!(world.step_state(plan, "pr-1", "look"), StepState::Working);
    world
        .finish("pr-1-look", "still fine", Some(Verdict::Good))
        .expect("second review");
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
    assert!(world.typed_to(&reviewer).contains("The work was changed"));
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
fn after_a_conflict_whoever_wrote_last_gets_both_versions() {
    let (mut world, plan) = approved(true, vec![writes("api", None)]);
    world.finish("pr-1-api", "done", None).expect("finish");
    world.finish("pr-1", "all there", None).expect("finish");
    world.merges = [Merge::Conflict(vec!["cart.rs".into()])].into();
    assert!(world.merge(plan, "pr-1").is_err());
    let note = "Please sort it out".into();
    world
        .decide_branch(plan, "pr-1", BranchDecision::SendBack { note })
        .expect("send back");
    let told = world.message_of("pr-1-api");
    assert!(
        told.contains("Please sort it out") && told.contains("cart.rs"),
        "{told}"
    );
    let brought_in = world.jobs.iter().rev().find_map(|job| match job {
        Job::StartStep { bring_in, .. } => bring_in.clone(),
        _ => None,
    });
    assert_eq!(brought_in.as_deref(), Some("main"));
}

#[test]
fn a_branch_that_was_not_refused_goes_back_to_its_manager() {
    let (mut world, plan) = approved(true, vec![writes("api", None)]);
    world.finish("pr-1-api", "done", None).expect("finish");
    world.finish("pr-1", "all there", None).expect("finish");
    let started = world.started().len();
    let note = "Handle empty carts".into();
    world
        .decide_branch(plan, "pr-1", BranchDecision::SendBack { note })
        .expect("send back");
    let manager = world.address_of("pr-1");
    assert!(world.typed_to(&manager).contains("Handle empty carts"));
    assert_eq!(
        world.started().len(),
        started,
        "it plans what has to be done"
    );
}

#[test]
fn a_manager_is_shown_each_change_once_and_whoever_proposed_the_whole_branch() {
    let (mut world, plan) = approved(true, vec![writes("api", None)]);
    world.finish("pr-1-api", "done", None).expect("finish");
    let manager = world.address_of("pr-1");
    let shown = "// Do api";
    assert!(
        world.typed_to(&manager).contains(shown),
        "{}",
        world.typed_to(&manager)
    );
    let whole = "What the branch changes, as it is now:\n\n```diff\nwhole branch.rs";
    assert!(!world.typed_to(USER_AGENT).contains(whole));
    world.finish("pr-1", "all there", None).expect("finish");
    assert!(world.typed_to(USER_AGENT).contains(whole));

    let more = ChangeBranch {
        steps: vec![writes("api", None), writes("docs", None)],
        why: "It has to be explained".into(),
    };
    let caller = Caller::Agent(manager.clone());
    world
        .core
        .change_branch(&caller, more, world.now_ms)
        .expect("plan");
    world.settle();
    world.finish("pr-1-docs", "done", None).expect("finish");
    world.finish("pr-1", "all there", None).expect("finish");
    assert!(matches!(
        world.state(plan, "pr-1"),
        BranchState::Ready { .. }
    ));
    let told = world.typed_to(&manager);
    assert_eq!(told.matches(shown).count(), 1, "{told}");
    assert_eq!(told.matches("// Do docs").count(), 1, "{told}");
    let told = world.typed_to(USER_AGENT);
    assert_eq!(told.matches(whole).count(), 2, "{told}");
    assert!(!told.contains(shown), "{told}");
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
        about: agent_hub_client::Proposed::Plan,
        id: plan,
        decision: Decision::AskForChanges {
            note: "Add tests".into(),
        },
    };
    world
        .core
        .decide_plan(changes, world.now_ms)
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

fn remember(world: &mut World, who: &str, fact: &str) {
    remember_instead(world, who, fact, None);
}

fn remember_instead(world: &mut World, who: &str, fact: &str, former: Option<&str>) {
    let remember = Remember {
        fact: fact.into(),
        instead_of: former.map(str::to_owned),
        about: About::Branch,
        users_words: String::new(),
    };
    let caller = Caller::Agent(world.address_of(who));
    let kept = world.core.remember(&caller, &remember, world.now_ms);
    kept.expect("a note");
    world.settle();
}

pub(super) fn recall(world: &World, address: &str) -> String {
    let caller = Caller::Agent(address.into());
    world
        .core
        .recall(&caller, world.now_ms)
        .expect("recall")
        .join("\n\n")
}

#[test]
fn a_writer_and_a_chat_do_not_get_file_warnings_about_each_other() {
    let (mut world, _) = approved(false, vec![writes("api", None)]);
    let writer = world.address_of("pr-1-api");
    let workers = world.core.workers();
    let mut edits = Edits::default();
    for worker in &workers {
        edits
            .by_chat
            .entry(worker.author().unwrap())
            .or_default()
            .insert("private.rs".into());
    }
    assert_eq!(edits.by_chat.len(), 2);
    world.core.set_edits(workers[0].project.clone(), edits);
    for address in [USER_AGENT, &writer] {
        assert!(!recall(&world, address).contains("private.rs"));
    }
}

#[test]
fn whoever_starts_on_a_branch_is_told_its_notes() {
    let steps = vec![writes("api", None), reviews("look", "api")];
    let (mut world, plan) = approved(true, steps);
    let before = world.message_of("pr-1-api");
    assert!(!before.contains("What holds on this branch"), "{before}");

    remember(&mut world, "pr-1", "The user wants no new packages");
    remember(&mut world, "pr-1-api", "The old parser can't be reused");
    world.finish("pr-1-api", "done", None).expect("finish");
    let reviewer = world.message_of("pr-1-look");
    assert!(
        reviewer.contains("\n- The user wants no new packages\n- The old parser can't be reused"),
        "{reviewer}"
    );

    // A change of the plan is about something else.
    world.change(plan, vec![branch("pr-1", true, vec![])]);
    let notes = |world: &World| {
        let plan = world.core.plan(plan).expect("plan");
        plan.branches[0].notes.clone()
    };
    assert_eq!(notes(&world).len(), 2);

    let former = Some("The user wants no new packages");
    remember_instead(&mut world, "pr-1", "The user allows new packages", former);
    remember_instead(&mut world, "pr-1", "", Some("old parser"));
    assert_eq!(notes(&world), ["The user allows new packages"]);
}

/// The one who leads the branch may sum it up wrongly.
#[test]
fn whoever_proposed_hears_who_tried_a_branch() {
    let steps = vec![writes("api", None), tests("try", &["api"])];
    let (mut world, _) = approved(true, steps);
    world.finish("pr-1-api", "written", None).expect("finish");
    world
        .finish("pr-1-try", "it opens", Some(Verdict::Good))
        .expect("test");
    world
        .finish("pr-1", "nobody tried it", None)
        .expect("finish");
    let above = world.typed_to(USER_AGENT);
    let needed = "`worker` used it as a user would in step `try`, which came out good.";
    assert!(above.contains(needed), "{above}");
}

#[test]
fn whoever_proposed_hears_what_was_decided_on_a_branch_and_what_intendo_did_with_it() {
    let (mut world, _) = approved(true, vec![writes("api", Some("run-it"))]);
    remember(&mut world, "pr-1", "The user wants prices in cents");
    world.finish("pr-1-api", "done", None).expect("finish");
    let done = "Intendo has committed all of this into the branch. It ran `run-it` on it";
    let manager = world.typed_to(&world.address_of("pr-1"));
    assert!(manager.contains(done), "{manager}");

    world.finish("pr-1", "all there", None).expect("finish");
    let manager = recall(&world, &world.address_of("pr-1"));
    assert!(manager.contains(done), "{manager}");
    let above = world.typed_to(USER_AGENT);
    let notes =
        "and is kept there. If two of these differ, the later one counts:\n- The user wants";
    for needed in [done, notes, "/worktrees/pr-1/"] {
        assert!(above.contains(needed), "{needed} is not in: {above}");
    }
}

/// An agent finds out that its task is gone by looking for the words that it began with.
#[test]
fn the_rules_name_the_words_that_a_task_begins_with() {
    let (world, _) = approved(true, vec![writes("api", None)]);
    let employees = [Role::Writer, Role::Reviewer, Role::Tester, Role::Reader];
    for (name, begins, roles) in [
        ("pr-1-api", "Your step:", &employees[..]),
        ("pr-1", "You manage branch", &[Role::BranchManager]),
    ] {
        let task = recall(&world, &world.address_of(name));
        assert!(task.starts_with(begins), "{task}");
        for role in roles {
            let named = format!("begins with \"{begins}\"");
            assert!(role.instructions().contains(&named), "{role:?}");
        }
    }
}

/// Makes the agent that proposes the plans the manager of the project.
fn appoint_the_proposer(world: &mut World) {
    let project = Project::of(Path::new(ROOT)).id().to_owned();
    let hub = world.core.hub.id.clone();
    world.core.hub.managers.insert(project, USER_AGENT.into());
    let seat = serde_json::to_string(&Seat::ProjectManager).expect("a label");
    let terminal = world.core.terminals.get_mut(USER_AGENT);
    let labels = &mut terminal.expect("the proposer").record.labels;
    labels.insert(HUB_LABEL.into(), hub);
    labels.insert(SEAT_LABEL.into(), seat);
}

#[test]
fn whoever_gets_work_back_is_told_who_wants_that() {
    let (mut world, plan) = approved(true, vec![writes("api", None)]);
    appoint_the_proposer(&mut world);
    world.finish("pr-1-api", "done", None).expect("finish");
    let back = DecideStep {
        revision: world.revision(plan, "pr-1"),
        plan,
        branch: BranchId("pr-1".into()),
        step: StepId("api".into()),
        decision: StepDecision::SendBack {
            note: "Shorter".into(),
        },
    };
    let manager = world.address_of("pr-1");
    let caller = Caller::Agent(manager.clone());
    let decided = world.core.decide_step(&caller, back, world.now_ms);
    decided.expect("send back");
    world.settle();
    let writer = world.message_of("pr-1-api");
    let by_manager = "Your step is sent back by pr-1, not by the user:\nShorter";
    assert!(writer.contains(by_manager), "{writer}");

    world.finish("pr-1-api", "done", None).expect("finish");
    world.finish("pr-1", "all there", None).expect("finish");
    let back = |world: &World, note: &str| DecideBranch {
        revision: world.revision(plan, "pr-1"),
        plan,
        branch: BranchId("pr-1".into()),
        decision: BranchDecision::SendBack { note: note.into() },
    };
    let above = Caller::Agent(USER_AGENT.into());
    for (caller, note) in [(above, "Faster"), (Caller::Editor, "Slower")] {
        let decided = world
            .core
            .decide_branch(&caller, back(&world, note), world.now_ms);
        decided.expect("send back");
        world.settle();
    }
    let told = world.typed_to(&manager);
    assert!(told.contains(", not by the user:\nFaster"), "{told}");
    assert!(
        told.contains("sent back to you by the user:\nSlower"),
        "{told}"
    );
}

#[test]
fn an_agent_whose_conversation_was_shortened_is_told_everything_again() {
    let steps = vec![writes("api", Some("run-it")), reviews("look", "api")];
    let (mut world, plan) = approved(true, steps);
    tell(&mut world, "pr-1", "api", "Leave the cache files alone");
    world.checks.push_back(Err("no tests found".into()));
    world.finish("pr-1-api", "done", None).expect("finish");
    remember(&mut world, "pr-1", "The user wants no new packages");

    let writer = world.address_of("pr-1-api");
    let typed_before = world.typed.len();
    let told = recall(&world, &writer);
    for needed in [
        "The task of api",
        "Make it work",
        "Leave the cache files alone",
        "no tests found",
        "The user wants no new packages",
    ] {
        assert!(told.contains(needed), "{needed} is not in: {told}");
    }
    assert!(!told.contains("You have handed in"), "{told}");
    world.settle();
    assert_eq!(world.typed.len(), typed_before, "it only looks");

    world.finish("pr-1-api", "done", None).expect("finish");
    let told = recall(&world, &writer);
    assert!(told.contains("You have handed in your work"), "{told}");

    let manager = recall(&world, &world.address_of("pr-1"));
    assert!(manager.contains("You manage branch `pr-1`"), "{manager}");
    assert!(manager.contains("`check_branch`"), "{manager}");

    let above = recall(&world, USER_AGENT);
    assert!(
        above.contains(&format!("You proposed plan {plan}, \"Orders\"")),
        "{above}"
    );
}

#[test]
fn whoever_takes_over_is_told_what_the_one_before_was() {
    let (mut world, _) = approved(true, vec![writes("api", None)]);
    tell(&mut world, "pr-1", "api", "Leave the cache files alone");
    let first = world.address_of("pr-1-api");
    world.core.terminal_ended(&first, End::Lost, world.now_ms);
    world.settle();
    assert_ne!(world.address_of("pr-1-api"), first);
    let told = world.message_of("pr-1-api");
    assert!(told.contains("Somebody began this before you"), "{told}");
    assert!(told.contains("Leave the cache files alone"), "{told}");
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
                why: None,
            },
        }],
        limits: [(branch, 5)].into_iter().collect(),
    };
    let decide = DecidePlan {
        about: agent_hub_client::Proposed::Plan,
        id: plan,
        decision,
    };
    world
        .core
        .decide_plan(decide, world.now_ms)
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
                revision: world.revision(plan, "pr-1"),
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
