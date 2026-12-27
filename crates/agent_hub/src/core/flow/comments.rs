//! The user reads what is in a branch and says what has to be different.

use agent_hub_client::{Comment, Seat, SendComments, Step, Subject};

use super::*;

pub(super) fn comment(step: &str, text: &str) -> Comment {
    Comment {
        step: StepId(step.into()),
        text: text.into(),
        about: Subject::Lines {
            file: "src/draw.rs".into(),
            first: 7,
            last: 7,
            code: "    icon(\"[x]\")".into(),
            before: Some("    icon(\"X\")".into()),
            has_changed: false,
        },
        is_moved: false,
    }
}

impl World {
    pub(super) fn comments(&mut self, plan: PlanId, comments: Vec<Comment>) -> Result<()> {
        let sent = SendComments {
            plan,
            branch: BranchId("pr-1".into()),
            comments,
        };
        self.core
            .send_comments(&Caller::Editor, sent, self.now_ms)?;
        self.settle();
        Ok(())
    }

    fn step_of(&self, plan: PlanId, step: &str) -> Step {
        let plan = self.core.plan(plan).expect("plan");
        let step = plan.branches[0].step(&StepId(step.into()));
        step.expect("step").clone()
    }

    fn times_started(&self, name: &str) -> usize {
        self.started().iter().filter(|it| **it == name).count()
    }
}

/// A branch that is led, reviewed, tested and ready.
fn ready(world: &mut World) -> PlanId {
    let steps = vec![
        writes("icons", Some("cargo test")),
        reviews("look", "icons"),
        writes("runner", None),
        tests("use", &["icons", "runner"]),
    ];
    let plan = world.propose(vec![branch("pr-1", true, steps)]);
    let plan = plan.expect("propose");
    world.approve(plan);
    let good = Some(Verdict::Good);
    for (name, answer, verdict) in [
        ("pr-1-icons", "Drew the icons", None),
        ("pr-1-look", "Fine", good),
        ("pr-1-runner", "Runs one case", None),
        ("pr-1-use", "It works", good),
        ("pr-1", "Cases have icons and run alone", None),
    ] {
        world.finish(name, answer, verdict).expect(name);
    }
    assert!(matches!(
        world.state(plan, "pr-1"),
        BranchState::Ready { .. }
    ));
    plan
}

#[test]
fn comments_go_straight_to_whoever_wrote_it_and_nobody_else_works_for_them() {
    let mut world = World::new();
    world.uses.output = 1_000;
    let plan = ready(&mut world);
    let typed = world.typed.len();
    let started = world.launches.len();

    world
        .comments(
            plan,
            vec![
                comment("icons", "Make it smaller"),
                Comment {
                    is_moved: true,
                    ..comment("icons", "And without brackets")
                },
            ],
        )
        .expect("comments");
    assert_eq!(world.launches.len(), started + 1);
    assert_eq!(world.times_started("pr-1-icons"), 2);
    let begins = world.message_of("pr-1-icons");
    for words in [
        "whose work is in the branch already",
        "Change only that",
        "1. src/draw.rs, line 7:\n   >     icon(\"[x]\")\n   Before this branch:\n   >     icon(\"X\")\n   \
         Make it smaller",
        "And without brackets",
        "Drew the icons",
        "cargo test",
    ] {
        assert!(begins.contains(words), "{words} is not in: {begins}");
    }

    world
        .finish("pr-1-icons", "They are smaller now", None)
        .expect("finish");
    let BranchState::Ready { summary, .. } = world.state(plan, "pr-1") else {
        panic!("it is not ready again");
    };
    assert!(summary.starts_with("Cases have icons"), "{summary}");
    assert!(summary.ends_with("They are smaller now"), "{summary}");
    // Neither a manager nor the reviewer nor the tester did anything for it.
    assert_eq!(world.launches.len(), started + 1);
    let writer = world.address_of("pr-1-icons");
    let mut since = world.typed[typed..].iter();
    assert!(since.all(|(to, _)| *to == writer), "{:?}", world.typed);
    let checks = |job: &&Job| matches!(job, Job::Check { .. });
    assert_eq!(world.jobs.iter().filter(checks).count(), 2);

    let icons = world.step_of(plan, "icons");
    assert_eq!(icons.attempts.len(), 2);
    assert_eq!(icons.attempts[0].correction, None);
    let correction = icons.attempts[1].correction.expect("a correction");
    assert_eq!((correction.comments, correction.moved), (2, 1));
    assert_eq!(correction.expected, 80_000);
    assert_ne!(icons.attempts[0].start, icons.attempts[1].start);

    // The project manager hears of it with the next thing that it is told.
    let caller = Caller::Agent(USER_AGENT.into());
    world
        .core
        .terminals
        .get_mut(USER_AGENT)
        .expect("it")
        .record
        .labels = world
        .core
        .seat_labels(&Seat::ProjectManager)
        .into_iter()
        .collect();
    let heard = world.core.hear_user(&caller).expect("news").join("\n");
    assert!(heard.contains("Make it smaller"), "{heard}");
    assert!(heard.contains("is done"), "{heard}");
    world.merge(plan, "pr-1").expect("merge");
}

#[test]
fn comments_on_the_work_of_two_start_both_and_the_branch_waits_for_them() {
    let mut world = World::new();
    let plan = ready(&mut world);
    let comments = vec![comment("icons", "Smaller"), comment("runner", "Faster")];
    world.comments(plan, comments).expect("comments");
    assert!(!world.message_of("pr-1-icons").contains("Faster"));
    assert!(world.message_of("pr-1-runner").contains("Faster"));

    // Something more comes to mind while they work.
    world
        .comments(plan, vec![comment("icons", "Blue, too")])
        .expect("comments");
    assert_eq!(world.times_started("pr-1-icons"), 2);
    let told = world.typed_to(&world.address_of("pr-1-icons"));
    assert!(told.contains("Blue, too"), "{told}");

    world
        .finish("pr-1-icons", "Smaller, blue", None)
        .expect("it");
    assert_eq!(world.state(plan, "pr-1"), BranchState::Working);
    world.finish("pr-1-runner", "Faster", None).expect("it");
    let state = world.state(plan, "pr-1");
    assert!(
        matches!(&state, BranchState::Ready { summary, .. } if summary.contains("Smaller, blue")),
        "{state:?}"
    );
}

#[test]
fn a_small_conversation_goes_on_and_a_large_one_does_not() {
    for (context, goes_on) in [(40_000, true), (300_000, false)] {
        let mut world = World::new();
        world.uses.output = 1_000;
        world.context = context;
        let plan = ready(&mut world);
        let icons = world.step_of(plan, "icons");
        let start = icons.attempts[0].start.expect("a start");
        let before = goes_on.then(|| format!("chat {start}"));
        let takes = |world: &World| {
            let plan = world.core.plan(plan).expect("plan");
            plan.correction_takes(&BranchId("pr-1".into()), &icons)
        };
        assert_eq!(takes(&world), if goes_on { 102_000 } else { 80_000 });

        world
            .comments(plan, vec![comment("icons", "Smaller")])
            .expect("comments");
        let (_, launch) = world.launches.last().expect("a start");
        assert_eq!(launch.goes_on_with, before);
        world.finish("pr-1-icons", "Smaller", None).expect("it");
        if !goes_on {
            // What the last one took is known now.
            assert_eq!(takes(&world), 5_000);
        }
    }
}

#[test]
fn a_correction_that_fails_is_for_the_manager_after_all() {
    let mut world = World::new();
    let plan = ready(&mut world);
    world
        .comments(plan, vec![comment("icons", "Smaller")])
        .expect("comments");
    world.checks = (0..4).map(|_| Err("a test failed".to_owned())).collect();
    for _ in 0..4 {
        world.finish("pr-1-icons", "Smaller", None).expect("finish");
    }
    assert!(matches!(
        world.step_state(plan, "pr-1", "icons"),
        StepState::Failed { .. }
    ));
    let told = world.typed_to(&world.address_of("pr-1"));
    assert!(told.contains("Step `icons` has failed"), "{told}");
    assert_eq!(world.state(plan, "pr-1"), BranchState::Working);
}

#[test]
fn a_correction_goes_on_after_the_hub_was_replaced() {
    let mut world = World::new();
    let plan = ready(&mut world);
    world
        .comments(plan, vec![comment("runner", "Faster")])
        .expect("comments");
    world.replace_hub();
    world.finish("pr-1-runner", "Faster", None).expect("finish");
    assert!(matches!(
        world.state(plan, "pr-1"),
        BranchState::Ready { .. }
    ));
}

#[test]
fn what_nobody_could_do_anything_about_is_refused() {
    let mut world = World::new();
    let plan = ready(&mut world);
    assert_refused(world.comments(plan, vec![]), "no comments");
    assert_refused(
        world.comments(plan, vec![comment("nobody", "x")]),
        "no step nobody",
    );
    assert_refused(
        world.comments(plan, vec![comment("look", "x")]),
        "has not changed anything",
    );
    assert_refused(world.comments(plan, vec![comment("icons", " ")]), "empty");
    let sent = SendComments {
        plan,
        branch: BranchId("pr-1".into()),
        comments: vec![comment("icons", "x")],
    };
    let agent = Caller::Agent(USER_AGENT.into());
    let refused = world.core.send_comments(&agent, sent, world.now_ms);
    assert_refused(refused, "only the user");
    world.merge(plan, "pr-1").expect("merge");
    assert!(world.comments(plan, vec![comment("icons", "x")]).is_err());
}
