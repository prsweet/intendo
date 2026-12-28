//! The user reads what is in a branch and says what has to be different.

use std::collections::BTreeMap;

use agent_hub_client::{ChatChoice, Comment, NoChat, Seat, SendComments, Step, Subject};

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
        id: String::new(),
    }
}

impl World {
    fn working(&mut self, name: &str) {
        let address = self.address_of(name);
        let now = self.now_ms;
        self.core.terminal_updated(&address, now, |record| {
            record.status = Some("working".into());
            record.status_ms = Some(now);
        });
    }

    pub(super) fn comments(&mut self, plan: PlanId, comments: Vec<Comment>) -> Result<()> {
        self.comments_in(plan, comments, BTreeMap::new())
    }

    /// What goes on in the same chat would take, and what a new one would.
    fn again(&self, plan: PlanId, step: &str) -> (Result<u64, NoChat>, u64) {
        let step = self.step_of(plan, step);
        let plan = self.core.plan(plan).expect("plan");
        let again = plan.again(&BranchId("pr-1".into()), &step);
        (again.same_chat.map(|it| it.tokens), again.new_chat)
    }

    fn comments_in(
        &mut self,
        plan: PlanId,
        comments: Vec<Comment>,
        chats: BTreeMap<StepId, ChatChoice>,
    ) -> Result<()> {
        let sent = SendComments {
            plan,
            branch: BranchId("pr-1".into()),
            comments,
            chats,
        };
        self.core.send_comments(sent, self.now_ms)?;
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
fn the_editor_gets_sent_comments_back_until_the_branch_closes() {
    let mut world = World::new();
    let plan = ready(&mut world);
    let sent = |world: &mut World, caller: Caller| {
        let project = world.core.state_for(&caller, Path::new(ROOT));
        let branch = &project.plans[0].branches[0];
        let step = branch.step(&StepId("icons".into())).unwrap();
        step.sent_comments.clone()
    };
    world
        .comments(plan, vec![comment("icons", "Smaller")])
        .unwrap();
    world
        .comments(plan, vec![comment("icons", "Blue, too")])
        .unwrap();
    world.replace_hub();
    assert_eq!(sent(&mut world, Caller::Editor), ["Smaller", "Blue, too"]);
    assert!(sent(&mut world, Caller::Agent(USER_AGENT.into())).is_empty());
    world.finish("pr-1-icons", "Small and blue", None).unwrap();
    assert_eq!(sent(&mut world, Caller::Editor), ["Smaller", "Blue, too"]);
    world
        .comments(plan, vec![comment("icons", "Darker")])
        .unwrap();
    world.finish("pr-1-icons", "Darker", None).unwrap();
    world.replace_hub();
    assert_eq!(sent(&mut world, Caller::Editor), ["Darker"]);
    world.merge(plan, "pr-1").unwrap();
    assert!(sent(&mut world, Caller::Editor).is_empty());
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
fn a_busy_writer_gets_waiting_comments_at_finish_even_after_a_restart() {
    for restart in [false, true] {
        let (mut world, plan) = super::sentences::approved(false, vec![writes("icons", None)]);
        world.working("pr-1-icons");
        world
            .comments(plan, vec![comment("icons", "Make it blue")])
            .expect("comment");
        if restart {
            world.replace_hub();
        }
        let finish = world.finish("pr-1-icons", "First version", None);
        assert_refused(finish, "Make it blue");
        assert_eq!(world.step_of(plan, "icons").state, StepState::Working);
        assert!(
            !world
                .typed_to(&world.address_of("pr-1-icons"))
                .contains("Make it blue")
        );
        world
            .finish("pr-1-icons", "Blue", None)
            .expect("finish again");
        assert!(matches!(
            world.state(plan, "pr-1"),
            BranchState::Ready { .. }
        ));
    }
}

#[test]
fn what_was_said_is_kept_when_more_comes_in_before_it_is_taken() {
    let mut world = World::new();
    let plan = ready(&mut world);
    let summary = |world: &World| match world.state(plan, "pr-1") {
        BranchState::Ready { summary, .. } => summary,
        state => panic!("it is not ready: {state:?}"),
    };
    let before = summary(&world);
    let drawn = said_by_icons(&world, plan);
    world
        .comments(plan, vec![comment("icons", "Make it blue")])
        .expect("comment");
    world.working("pr-1-icons");
    world
        .comments(plan, vec![comment("icons", "Mention it in the readme")])
        .expect("another");
    let finish = world.finish("pr-1-icons", "They are blue", None);
    assert_refused(finish, "Say only what is new");
    world.replace_hub();
    world
        .finish("pr-1-icons", "The readme has it", None)
        .expect("finish");
    let after = "After your comments:\n\nThey are blue\n\nThe readme has it";
    assert_eq!(summary(&world), format!("{before}\n\n{after}"));
    let all = format!("{drawn}\n\nThey are blue\n\nThe readme has it");
    assert_eq!(said_by_icons(&world, plan), all);
}

#[test]
fn nobody_reads_the_same_twice() {
    let mut world = World::new();
    let plan = ready(&mut world);
    world
        .comments(plan, vec![comment("icons", "Make it blue")])
        .expect("comment");
    world.working("pr-1-icons");
    world
        .comments(plan, vec![comment("icons", "Mention it in the readme")])
        .expect("another");
    let all = "Drew the icons\n\nMade them blue";
    let finish = world.finish("pr-1-icons", all, None);
    assert_refused(finish, "readme");
    world
        .finish("pr-1-icons", "The readme has it", None)
        .expect("finish");
    let said = said_by_icons(&world, plan);
    assert_eq!(said, format!("{all}\n\nThe readme has it"));
    let BranchState::Ready { summary, .. } = world.state(plan, "pr-1") else {
        panic!("it is not ready");
    };
    assert!(
        summary.ends_with("comments:\n\nMade them blue\n\nThe readme has it"),
        "{summary}"
    );
}

#[test]
fn a_verdict_that_is_turned_around_is_not_told_with_its_opposite() {
    let steps = vec![writes("icons", None), reviews("look", "icons")];
    let mut world = World::new();
    let plan = world.propose(vec![branch("pr-1", true, steps)]);
    let plan = plan.expect("propose");
    world.approve(plan);
    world
        .finish("pr-1-icons", "Drew the icons", None)
        .expect("finish");
    world.working("pr-1-look");
    let manager = Caller::Agent(world.address_of("pr-1"));
    let tell = agent_hub_client::Tell {
        to: "look".into(),
        message: "The brackets are wanted".into(),
    };
    world.core.tell(&manager, tell, world.now_ms).expect("tell");
    let first = world.finish("pr-1-look", "Remove them", Some(Verdict::NeedsChanges));
    assert_refused(first, "Say all of it again");
    world
        .finish("pr-1-look", "It is fine", Some(Verdict::Good))
        .expect("finish");
    let look = world.step_of(plan, "look");
    assert_eq!(look.state.answer(), Some("It is fine"));
}

#[test]
fn a_step_that_becomes_another_one_is_no_correction_any_more() {
    let (mut world, plan) = super::sentences::approved(false, vec![writes("icons", None)]);
    world
        .finish("pr-1-icons", "Drew the icons", None)
        .expect("finish");
    world
        .comments(plan, vec![comment("icons", "Make it blue")])
        .expect("comment");
    let mut another = writes("icons", None);
    another.task = "Write a theme".into();
    world.change(plan, vec![branch("pr-1", false, vec![another])]);
    world.approve(plan);
    world
        .finish("pr-1-icons", "Wrote a theme", None)
        .expect("finish");
    let BranchState::Ready { summary, .. } = world.state(plan, "pr-1") else {
        panic!("it is not ready");
    };
    assert!(!summary.contains("your comments"), "{summary}");
    assert!(summary.contains("Wrote a theme"), "{summary}");
}

fn said_by_icons(world: &World, plan: PlanId) -> String {
    let step = world.step_of(plan, "icons");
    step.state.answer().expect("an answer").to_owned()
}

#[test]
fn what_was_said_is_kept_when_a_check_or_the_user_sends_the_work_back() {
    let steps = vec![writes("icons", Some("test"))];
    let (mut world, plan) = super::sentences::approved(false, steps);
    world.holds = |job| matches!(job, Job::Check { .. });
    world
        .finish("pr-1-icons", "Drew the icons", None)
        .expect("finish");
    world.holds = |_| false;
    let failed = Err("one test failed".to_owned());
    world.core.done(world.held[0], failed, world.now_ms);
    world.settle();
    assert_eq!(world.step_of(plan, "icons").state, StepState::Working);
    world
        .finish("pr-1-icons", "The test passes", None)
        .expect("finish");
    assert_eq!(
        said_by_icons(&world, plan),
        "Drew the icons\n\nThe test passes"
    );

    let note = "The case is too dark".to_owned();
    world
        .decide_branch(plan, "pr-1", BranchDecision::SendBack { note })
        .expect("send back");
    // Some say all of it again.
    let all = "Drew the icons\n\nThe test passes\n\nIt is brighter";
    world.finish("pr-1-icons", all, None).expect("finish");
    assert_eq!(said_by_icons(&world, plan), all);
}

#[test]
fn a_delivery_without_confirmation_is_still_waiting_at_finish() {
    for reply in [Sent::Refused("cannot type".into()), Sent::Unknown] {
        let (mut world, plan) = super::sentences::approved(false, vec![writes("icons", None)]);
        let writer = world.address_of("pr-1-icons");
        world.send_without_reply(plan);
        world.core.sent(&writer, reply, world.now_ms);
        world.settle();
        assert!(!world.typed_to(&writer).contains("Blue"));
        assert_refused(world.finish("pr-1-icons", "Done", None), "Blue");
        world.finish("pr-1-icons", "Blue", None).expect("finish");
    }
}

#[test]
fn a_late_receipt_cannot_take_the_next_letter_even_if_it_reads_the_same() {
    let (mut world, plan) = super::sentences::approved(false, vec![writes("icons", None)]);
    let writer = world.address_of("pr-1-icons");
    world.send_without_reply(plan);
    world.working("pr-1-icons");
    assert_refused(world.finish("pr-1-icons", "First", None), "Blue");
    world
        .comments(plan, vec![comment("icons", "Blue")])
        .expect("again");
    world.core.sent(&writer, Sent::In { turn: 1 }, world.now_ms);
    assert_refused(world.finish("pr-1-icons", "Second", None), "Blue");
    world.finish("pr-1-icons", "Blue", None).expect("finish");
}

impl World {
    fn send_without_reply(&mut self, plan: PlanId) {
        let request = SendComments {
            plan,
            branch: BranchId("pr-1".into()),
            comments: vec![comment("icons", "Blue")],
            chats: BTreeMap::new(),
        };
        self.core.send_comments(request, self.now_ms).expect("send");
        let effects = self.core.take_effects(self.now_ms);
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::Send { text, .. } if text.contains("Blue")))
        );
    }
}

#[test]
fn a_manager_gets_a_waiting_letter_at_finish_too() {
    let mut world = World::new();
    let plan = ready(&mut world);
    world.working("pr-1");
    world
        .decide_branch(
            plan,
            "pr-1",
            BranchDecision::SendBack {
                note: "Please check the colours".into(),
            },
        )
        .expect("send back");
    assert_refused(world.finish("pr-1", "Done", None), "check the colours");
    assert_eq!(world.state(plan, "pr-1"), BranchState::Working);
    world.finish("pr-1", "Checked", None).expect("finish again");
}

#[test]
fn a_comment_during_a_check_survives_its_late_result() {
    let (mut world, plan) = super::sentences::approved(false, vec![writes("icons", Some("test"))]);
    world.holds = |job| matches!(job, Job::Check { .. });
    world.finish("pr-1-icons", "First", None).expect("finish");
    world
        .comments(plan, vec![comment("icons", "Make it blue")])
        .expect("comment");
    assert_eq!(world.held, world.stopped);
    world.core.done(
        world.held[0],
        Ok(Done::Passed { tree: "old".into() }),
        world.now_ms,
    );
    world.holds = |_| false;
    world.settle();
    assert_eq!(world.step_of(plan, "icons").state, StepState::Working);
    let told = world.typed_to(&world.address_of("pr-1-icons"));
    assert_eq!(told.matches("Make it blue").count(), 1, "{told}");
    world
        .finish("pr-1-icons", "Blue", None)
        .expect("finish again");
    assert!(matches!(
        world.state(plan, "pr-1"),
        BranchState::Ready { .. }
    ));
}

#[test]
fn a_retry_only_sends_unseen_comments_even_after_restarting_or_merging() {
    let mut world = World::new();
    let plan = ready(&mut world);
    let first = Comment {
        id: "one".into(),
        ..comment("icons", "Make it blue")
    };
    world
        .comments(plan, vec![first.clone(), first.clone()])
        .expect("send");
    let message = world.message_of("pr-1-icons");
    assert_eq!(message.matches("Make it blue").count(), 1);
    let told = world.typed.len();
    world
        .comments(plan, vec![first.clone()])
        .expect("same comment in flight");
    assert_eq!(world.typed.len(), told);
    world.finish("pr-1-icons", "Blue", None).expect("finish");
    world.replace_hub();
    let second = Comment {
        id: "two".into(),
        ..comment("icons", "Darker")
    };
    world
        .comments(plan, vec![first.clone(), second.clone()])
        .expect("retry");
    let message = world.message_of("pr-1-icons");
    assert!(!message.contains("Make it blue"), "{message}");
    assert!(message.contains("Darker"), "{message}");
    world.finish("pr-1-icons", "Darker", None).expect("finish");
    world.merge(plan, "pr-1").expect("merge");
    world.replace_hub();
    let launches = world.launches.len();
    world
        .comments(plan, vec![first, second])
        .expect("already taken");
    assert_eq!(world.launches.len(), launches);
}

#[test]
fn whoever_did_the_work_goes_on_with_it_until_the_conversation_is_nearly_full() {
    for (context, window, same_chat) in [
        (20_000, None, Ok(61_000)),
        // Somebody new would take less, and know less.
        (149_000, None, Ok(325_450)),
        (150_000, None, Err(NoChat::NearlyFull)),
        (150_000, Some(258_400), Ok(327_500)),
        (194_000, Some(258_400), Err(NoChat::NearlyFull)),
    ] {
        let mut world = World::new();
        world.uses.output = 1_000;
        world.context = context;
        world.window = window;
        let plan = ready(&mut world);
        let start = world.step_of(plan, "icons").attempts[0].start;
        let start = start.expect("a start");
        assert_eq!(world.again(plan, "icons"), (same_chat, 80_000));

        world
            .comments(plan, vec![comment("icons", "Smaller")])
            .expect("comments");
        let (_, launch) = world.launches.last().expect("a start");
        let goes_on_with = launch.goes_on_with.as_ref();
        assert_eq!(
            goes_on_with.map(|it| it.conversation.clone()),
            same_chat.is_ok().then(|| format!("chat {start}"))
        );
        let message = world.message_of("pr-1-icons");
        assert!(message.contains("Smaller"), "{message}");
        // Whoever still has it in the conversation is not told again.
        for known in ["The task of the step was", "What was said last time"] {
            assert_eq!(message.contains(known), same_chat.is_err(), "{message}");
        }
        world.finish("pr-1-icons", "Smaller", None).expect("it");
        world.replace_hub();
        // It took 5,000, so somebody new needs less to get in than the 60,000 expected.
        let new_chat = if same_chat.is_ok() { 80_000 } else { 50_000 };
        assert_eq!(world.again(plan, "icons").1, new_chat);
    }
}

#[test]
fn the_user_can_have_somebody_new_for_one_correction() {
    let mut world = World::new();
    world.uses.output = 1_000;
    world.context = 100_000;
    let plan = ready(&mut world);
    let icons = StepId("icons".into());
    world
        .comments_in(
            plan,
            vec![comment("icons", "Smaller"), comment("runner", "Faster")],
            BTreeMap::from([(icons, ChatChoice::New)]),
        )
        .expect("comments");
    let goes_on = |world: &World, name: &str| {
        let launches = world.launches.iter().rev();
        let mut its = launches.filter(|(_, it)| it.name.as_deref() == Some(name));
        its.next().expect("a start").1.goes_on_with.is_some()
    };
    assert!(!goes_on(&world, "pr-1-icons"));
    world.finish("pr-1-icons", "Smaller", None).expect("it");
    assert!(goes_on(&world, "pr-1-runner"));
    world.finish("pr-1-runner", "Faster", None).expect("it");
    let correction = |world: &World, step: &str| {
        let correction = world.step_of(plan, step).attempts[1].correction;
        let correction = correction.expect("a correction");
        (correction.began_anew, correction.expected)
    };
    assert_eq!(correction(&world, "icons"), (true, 80_000));
    assert_eq!(correction(&world, "runner"), (false, 225_000));

    // It was for that one time.
    world
        .comments(plan, vec![comment("icons", "Smaller still")])
        .expect("comments");
    assert!(goes_on(&world, "pr-1-icons"));
}

#[test]
fn what_a_conversation_used_before_is_not_counted_again() {
    let (mut world, plan) = super::sentences::approved(false, vec![writes("icons", None)]);
    world.uses.output = 1_000;
    world.context = 10_000;
    // Heard while it is at work, so it belongs to the same attempt.
    world
        .comments(plan, vec![comment("icons", "Make it blue")])
        .expect("comments");
    world.now_ms += 60_000;
    world.finish("pr-1-icons", "Blue", None).expect("it");
    world.now_ms += 60_000;
    let note = "Too dark".to_owned();
    world
        .decide_branch(plan, "pr-1", BranchDecision::SendBack { note })
        .expect("back");
    let (_, launch) = world.launches.last().expect("a start");
    assert!(launch.goes_on_with.is_some());
    world.finish("pr-1-icons", "Lighter", None).expect("it");
    let attempts = world.step_of(plan, "icons").attempts;
    let since = attempts.iter().map(|attempt| {
        let mut read = world.uses_read.iter().rev();
        let read = read.find(|(start, _)| Some(*start) == attempt.start);
        read.expect("it was read").1
    });
    let since = since.collect::<Vec<_>>();
    let done_ms = attempts[0].done_ms;
    assert!(since[0] < done_ms && done_ms <= since[1], "{since:?}");
}

#[test]
fn what_somebody_used_who_was_lost_is_not_counted_for_the_next() {
    let mut world = World::new();
    world.uses.output = 1_000;
    world.context = 10_000;
    let plan = ready(&mut world);
    world
        .comments(plan, vec![comment("icons", "Smaller")])
        .expect("comments");
    let lost = world.address_of("pr-1-icons");
    let now_ms = world.now_ms;
    world.core.terminal_ended(&lost, End::Lost, now_ms);
    world.settle();
    let next = world.address_of("pr-1-icons");
    assert_ne!(lost, next);
    let (_, launch) = world.launches.last().expect("a start");
    assert!(launch.goes_on_with.is_some());
    world.finish("pr-1-icons", "Smaller", None).expect("it");
    let start = world.step_of(plan, "icons").attempts[1].start;
    let mut read = world.uses_read.iter().rev();
    let read = read.find(|(its, _)| Some(*its) == start);
    let since_ms = read.expect("it was read").1;
    assert!(since_ms >= now_ms, "{since_ms} is before {now_ms}");
}

#[test]
fn somebody_else_does_not_get_the_conversation_of_whoever_did_it_before() {
    let mut world = World::new();
    world.uses.output = 1_000;
    world.context = 10_000;
    let plan = ready(&mut world);
    let is_shown = |world: &mut World| {
        let state = world.core.project_state(Path::new(ROOT));
        let shown = state.plans.first().expect("the plan");
        let step = shown.branches[0].step(&StepId("icons".into()));
        let again = shown.again(&BranchId("pr-1".into()), step.expect("the step"));
        again.same_chat.is_ok()
    };
    assert!(is_shown(&mut world));
    // Nobody begins before somebody else is chosen.
    let resets_ms = world.now_ms + 3_600_000;
    world.use_subscription(100, resets_ms);
    world
        .comments(plan, vec![comment("icons", "Smaller")])
        .expect("comments");
    let choice = ChooseAgent {
        revision: world.revision(plan, "pr-1"),
        plan,
        chosen: ChosenAgent {
            branch: BranchId("pr-1".into()),
            step: Some(StepId("icons".into())),
            who: saved("lead"),
        },
    };
    world
        .core
        .choose_agent(choice, world.now_ms)
        .expect("choose");
    assert!(!is_shown(&mut world));
    world.now_ms = resets_ms;
    world.use_subscription(0, resets_ms + 3_600_000);
    world.settle();
    let (_, launch) = world.launches.last().expect("a start");
    assert_eq!(launch.name.as_deref(), Some("pr-1-icons"));
    assert!(matches!(&launch.program, Program::Agent { name, .. } if name == "lead"));
    assert!(launch.goes_on_with.is_none());
}

#[test]
fn a_choice_holds_for_what_is_sent_before_anybody_has_begun() {
    let mut world = World::new();
    world.uses.output = 1_000;
    world.context = 100_000;
    let plan = ready(&mut world);
    let icons = || StepId("icons".into());
    // Nothing is left of the limits, so nobody begins.
    let resets_ms = world.now_ms + 3_600_000;
    world.use_subscription(100, resets_ms);
    let new = BTreeMap::from([(icons(), ChatChoice::New)]);
    world
        .comments_in(plan, vec![comment("icons", "Smaller")], new)
        .expect("comments");
    world
        .comments(plan, vec![comment("icons", "And rounder")])
        .expect("comments");
    let expected = |world: &World| {
        let (_, record) = world.core.plans[&plan]
            .step(&BranchId("pr-1".into()), &icons())
            .expect("the step");
        let correction = record.correction.expect("a correction");
        (correction.chat, correction.expected, correction.comments)
    };
    assert_eq!(expected(&world), (ChatChoice::New, 80_000, 2));
    let same = BTreeMap::from([(icons(), ChatChoice::Same)]);
    world
        .comments_in(plan, vec![comment("icons", "Not that round")], same)
        .expect("comments");
    assert_eq!(expected(&world), (ChatChoice::Same, 225_000, 3));
    world
        .comments_in(
            plan,
            vec![comment("icons", "Blue")],
            BTreeMap::from([(icons(), ChatChoice::New)]),
        )
        .expect("comments");
    world.now_ms = resets_ms;
    world.use_subscription(0, resets_ms + 3_600_000);
    world.settle();
    let (_, launch) = world.launches.last().expect("a start");
    assert_eq!(launch.name.as_deref(), Some("pr-1-icons"));
    assert!(launch.goes_on_with.is_none());
}

#[test]
fn whoever_goes_on_hears_of_a_goal_that_changed() {
    let mut world = World::new();
    world.uses.output = 1_000;
    world.context = 10_000;
    let plan = ready(&mut world);
    let mut other = branch("pr-1", true, vec![]);
    other.goal = "Icons for the blind too".into();
    world.change(plan, vec![other]);
    world.approve(plan);
    world
        .comments(plan, vec![comment("icons", "Smaller")])
        .expect("comments");
    let (_, launch) = world.launches.last().expect("a start");
    let continued = launch.goes_on_with.as_ref().expect("the same conversation");
    for told in ["Icons for the blind too", "Smaller"] {
        assert!(continued.message.contains(told), "{}", continued.message);
    }
}

#[test]
fn a_correction_of_a_large_step_is_expected_to_take_more() {
    let mut world = World::new();
    world.uses.output = 1_000;
    world.context = 300_000;
    let plan = ready(&mut world);
    let icons = world.step_of(plan, "icons");
    let mut plan = world.core.plan(plan).expect("plan").clone();
    for (output, takes) in [(1_000, 80_000), (240_000, 260_000)] {
        for used in &mut plan.used {
            used.spent.output = output;
        }
        let again = plan.again(&BranchId("pr-1".into()), &icons);
        assert_eq!(again.new_chat, takes);
    }
}

#[test]
fn a_different_cli_begins_anew_in_the_panel_and_in_the_folder() {
    let mut world = World::new();
    world.uses.output = 1_000;
    world.context = 10_000;
    let plan = ready(&mut world);
    let project = world.core.plan(plan).expect("plan").project.clone();
    let files = world.core.files.get_mut(&project).expect("files");
    let worker = files
        .agents
        .iter_mut()
        .find(|agent| agent.name == "worker")
        .expect("worker");
    worker.program = agent_files::Program::Cli {
        id: "codex".into(),
        model: None,
        effort: None,
    };
    world.core.clis.push(InstalledCli {
        id: "codex".into(),
        name: "Codex".into(),
        roles: Role::ALL.to_vec(),
        ..InstalledCli::default()
    });
    let shown = world.core.project_state(Path::new(ROOT));
    let shown = shown.plans.iter().find(|it| it.id == plan).expect("plan");
    let branch = &shown.branches[0];
    let icons = branch.step(&StepId("icons".into())).expect("icons");
    let again = shown.again(&branch.id, icons);
    assert_eq!(
        (again.same_chat, again.new_chat),
        (Err(NoChat::Gone), 80_000)
    );
    world
        .comments(plan, vec![comment("icons", "Smaller")])
        .expect("comment");
    assert_eq!(world.launches.last().expect("launch").1.goes_on_with, None);
    world.finish("pr-1-icons", "Smaller", None).expect("finish");
    let icons = world.step_of(plan, "icons");
    assert_eq!(
        icons.attempts[1].correction.expect("correction").expected,
        80_000
    );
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
    let agent = Caller::Agent(USER_AGENT.into());
    assert_refused(world.may::<SendComments>(&agent), "only the user");
    world.merge(plan, "pr-1").expect("merge");
    assert!(world.comments(plan, vec![comment("icons", "x")]).is_err());
}
