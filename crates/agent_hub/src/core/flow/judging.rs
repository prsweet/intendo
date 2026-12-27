//! Reviews and tests, each in a copy of the work.

use super::sentences::approved;
use super::*;

const GOOD: Option<Verdict> = Some(Verdict::Good);
const NEEDS_CHANGES: Option<Verdict> = Some(Verdict::NeedsChanges);

fn copies(world: &World) -> Vec<(PathBuf, bool)> {
    let copies = world.jobs.iter().filter_map(|job| match job {
        Job::Copy { work, before, .. } => Some((work.clone(), before.is_some())),
        _ => None,
    });
    copies.collect()
}

fn count(world: &World, wanted: fn(&Job) -> bool) -> usize {
    world.jobs.iter().filter(|job| wanted(job)).count()
}

fn is_waiting_to_look(world: &World, plan: PlanId, step: &str) -> bool {
    world.step_state(plan, "pr-1", step) == StepState::Waiting
}

#[test]
fn whoever_judges_works_in_a_copy_and_a_reader_in_the_branch() {
    let steps = vec![
        step("look-around", StepKind::Read, &[]),
        writes("api", Some("cargo test")),
        reviews("look", "api"),
        tests("try", &["api"]),
    ];
    let (mut world, plan) = approved(false, steps);
    world.finish("pr-1-api", "Added it", None).expect("finish");
    let directory = |world: &World, name: &str| {
        let launches = world.launches.iter();
        let mut launches = launches.filter(|(_, it)| it.name.as_deref() == Some(name));
        launches.next().and_then(|(_, it)| it.directory.clone())
    };
    assert_eq!(
        directory(&world, "pr-1-look-around"),
        Some("/worktrees/pr-1/branch".into())
    );
    assert_eq!(
        directory(&world, "pr-1-look"),
        Some("/worktrees/look_copy".into())
    );
    assert_eq!(copies(&world), [("/worktrees/api".into(), false)]);
    let review = world.message_of("pr-1-look");
    for told in [
        "You review step `api`. Its task was:\nThe task of api",
        "Its answer:\nAdded it",
        "`cargo test` has succeeded on what is in your folder.",
        "What was changed:\n\n```diff\nall.rs\n+// all\n```",
        "the verdict `good` or `needs_changes`",
    ] {
        assert!(review.contains(told), "{told} is not in: {review}");
    }

    assert!(is_waiting_to_look(&world, plan, "try"));
    world.finish("pr-1-look", "fine", GOOD).expect("finish");
    assert_eq!(
        count(&world, |job| matches!(job, Job::RemoveCopy { .. })),
        1
    );
    assert_eq!(copies(&world)[1], ("/worktrees/pr-1/branch".into(), false));
    assert_eq!(
        directory(&world, "pr-1-try"),
        Some("/worktrees/try_copy".into())
    );
    let test = world.message_of("pr-1-try");
    for told in [
        "Done before you, `api`: Added it",
        "`cargo test` has succeeded on what is in your folder.",
        "+// all",
        "the verdict `good` or `needs_changes`",
    ] {
        assert!(test.contains(told), "{told} is not in: {test}");
    }
    // Their files are no edits that could collide with anything.
    let workers = world.core.workers();
    let workers = workers.iter().map(|worker| &worker.directory);
    assert_eq!(workers.collect::<Vec<_>>(), [Path::new(ROOT)]);
}

#[test]
fn a_reviewer_looks_again_once_its_copy_has_what_is_new() {
    let steps = vec![writes("api", None), reviews("look", "api")];
    let (mut world, _) = approved(false, steps);
    world.finish("pr-1-api", "done", None).expect("finish");
    world
        .finish("pr-1-look", "no empty cart", NEEDS_CHANGES)
        .expect("finish");
    world.holds = |job| matches!(job, Job::Copy { .. });
    let reviewer = world.address_of("pr-1-look");
    let before = world.typed_to(&reviewer);
    world
        .finish("pr-1-api", "fixed the empty cart", None)
        .expect("finish");
    let its_folder_is_old = world.typed_to(&reviewer);
    assert_eq!(its_folder_is_old, before);

    // The hub is replaced before it hears of the copy, so that is asked for again.
    world.replace_hub();
    let told = world.typed_to(&reviewer);
    for words in [
        "The work was changed. Your folder has it as it is now",
        "What is new since then:\n\n```diff\nnew.rs\n+// new\n```",
        "Its answer:\ndone\n\nfixed the empty cart",
        "the verdict `good` or `needs_changes`",
    ] {
        assert!(told.contains(words), "{words} is not in: {told}");
    }
    let renewed = copies(&world);
    assert!(renewed.iter().skip(1).all(|(_, is_renewed)| *is_renewed));
}

#[test]
fn what_a_test_finds_goes_back_to_whoever_wrote_last_if_nobody_manages_the_branch() {
    let steps = vec![
        writes("api", None),
        reviews("look", "api"),
        tests("try", &["api"]),
    ];
    let (mut world, plan) = approved(false, steps);
    for round in 1..=3 {
        world.finish("pr-1-api", "written", None).expect("finish");
        world.finish("pr-1-look", "fine", GOOD).expect("review");
        world
            .finish("pr-1-try", "it can't be opened", NEEDS_CHANGES)
            .expect("test");
        assert_eq!(world.step_state(plan, "pr-1", "api"), StepState::Working);
        assert!(is_waiting_to_look(&world, plan, "look"), "round {round}");
        let writer = world.message_of("pr-1-api");
        for told in [
            "A test of the branch found that something has to change.\n\nDo try:\nit can't be",
            "a step whose work is in the branch already",
            "What was said last time:\nwritten",
        ] {
            assert!(writer.contains(told), "{told} is not in: {writer}");
        }
    }
    // The one who tried it before tries it again.
    let testers = world
        .started()
        .iter()
        .filter(|it| **it == "pr-1-try")
        .count();
    assert_eq!(testers, 1);

    // After that it is for the user to decide.
    world.finish("pr-1-api", "written", None).expect("finish");
    world.finish("pr-1-look", "fine", GOOD).expect("review");
    world
        .finish("pr-1-try", "still not", NEEDS_CHANGES)
        .expect("test");
    let BranchState::Ready { summary, .. } = world.state(plan, "pr-1") else {
        panic!("it is not ready");
    };
    assert!(
        summary.contains("Do try found that something has to change: still not"),
        "{summary}"
    );
    world.merge(plan, "pr-1").expect("merge");
    assert_eq!(world.core.plan(plan).expect("plan").state, PlanState::Done);
}

#[test]
fn a_manager_decides_what_to_do_about_what_a_test_found_and_the_test_is_done_again() {
    let steps = vec![writes("api", None), tests("try", &["api"])];
    let (mut world, plan) = approved(true, steps);
    world.finish("pr-1-api", "written", None).expect("finish");
    world
        .finish("pr-1-try", "it can't be opened", NEEDS_CHANGES)
        .expect("test");
    let manager = world.address_of("pr-1");
    let told = world.typed_to(&manager);
    let found = "`try` found that something has to change: it can't be opened";
    assert!(
        told.contains(found) && told.contains("Sort out first"),
        "{told}"
    );

    let caller = Caller::Agent(manager.clone());
    let mut another = ChangeBranch {
        steps: vec![
            writes("api", None),
            tests("try", &["api"]),
            writes("fix", None),
            tests("try-again", &["fix"]),
        ],
        why: "The test found something".into(),
    };
    let twice = world
        .core
        .change_branch(&caller, another.clone(), world.now_ms);
    assert_refused(twice, "`try-again` would only repeat `try`");
    another.steps.pop();
    world
        .core
        .change_branch(&caller, another, world.now_ms)
        .expect("another step");
    world.settle();
    world.finish("pr-1-fix", "opens", None).expect("finish");
    let tester = world.address_of("pr-1-try");
    assert!(world.typed_to(&tester).contains("What is new since then"));
    world.finish("pr-1-try", "it opens", GOOD).expect("test");
    let told = world.typed_to(&manager);
    assert!(
        told.ends_with("Or plan more steps with `plan_branch`."),
        "{told}"
    );

    // Now that it is good, only what it tried counts.
    let docs = ChangeBranch {
        steps: vec![
            writes("api", None),
            tests("try", &["api"]),
            writes("fix", None),
            writes("docs", None),
        ],
        why: "Docs are missing".into(),
    };
    world
        .core
        .change_branch(&caller, docs, world.now_ms)
        .expect("another step");
    world.settle();
    world.finish("pr-1-docs", "written", None).expect("finish");
    let is_done = |world: &World| {
        matches!(
            world.step_state(plan, "pr-1", "try"),
            StepState::Done { .. }
        )
    };
    assert!(is_done(&world));
    let note = "Shorter".to_owned();
    world
        .decide_step(plan, "api", StepDecision::SendBack { note })
        .expect("send back");
    world.finish("pr-1-api", "shorter", None).expect("finish");
    assert_eq!(world.step_state(plan, "pr-1", "try"), StepState::Working);
}

#[test]
fn a_test_says_what_it_tries_unless_nobody_writes() {
    let mut world = World::new();
    let hasty = branch("pr-1", false, vec![writes("api", None), tests("try", &[])]);
    let refused = world.propose(vec![hasty]);
    assert_refused(
        refused,
        "pr-1/try tests what others write, so name in `after`",
    );

    let (mut world, plan) = approved(false, vec![tests("try", &[])]);
    assert_refused(
        world.finish("pr-1-try", "it opens", None),
        "your step needs a verdict",
    );
    world
        .finish("pr-1-try", "it can't be opened", NEEDS_CHANGES)
        .expect("test");
    assert!(matches!(
        world.state(plan, "pr-1"),
        BranchState::Ready { summary, .. } if summary.contains("it can't be opened")
    ));
}

#[test]
fn a_copy_that_nobody_needs_any_more_is_removed_when_it_is_there() {
    let steps = vec![writes("api", None), reviews("look", "api")];
    let (mut world, plan) = approved(false, steps);
    world.holds = |job| matches!(job, Job::Copy { .. });
    world.finish("pr-1-api", "done", None).expect("finish");
    let ticket = world.held.pop().expect("a job");
    let job = world.jobs.last().cloned().expect("a job");
    world
        .decide_step(plan, "api", StepDecision::Accept)
        .expect("accept");
    let done = world.do_job(&job);
    world.core.done(ticket, done, world.now_ms);
    world.settle();
    world.merge(plan, "pr-1").expect("merge");
    assert_eq!(world.started(), ["pr-1-api"]);
    assert_eq!(
        count(&world, |job| matches!(job, Job::RemoveCopy { .. })),
        1
    );
    assert_eq!(world.core.plan(plan).expect("plan").state, PlanState::Done);
}
