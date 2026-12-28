//! What happens between the user's word and the merge.

use super::*;

/// A branch that is ready, with a step that has a check.
fn ready(manager: bool) -> (World, PlanId) {
    let mut world = World::new();
    let steps = vec![writes("api", Some("cargo test"))];
    let plan = world
        .propose(vec![branch("pr-1", manager, steps)])
        .expect("propose");
    world.approve(plan);
    world.finish("pr-1-api", "done", None).expect("finish");
    if manager {
        world.finish("pr-1", "all there", None).expect("finish");
    }
    (world, plan)
}

fn failed(printed: &str) -> Trial {
    Trial::Failed {
        check: StepCheck {
            step: StepId("api".into()),
            command: "cargo test".into(),
        },
        printed: printed.into(),
    }
}

impl World {
    /// What was done to merge, in order.
    fn merge_jobs(&self) -> Vec<&'static str> {
        let jobs = self.jobs.iter();
        let jobs = jobs.filter_map(|job| match job {
            Job::TryMerge { .. } => Some("try"),
            Job::Merge {
                checked: Some(_), ..
            } => Some("merge what was tried"),
            Job::Merge { checked: None, .. } => Some("merge"),
            _ => None,
        });
        jobs.collect()
    }

    fn merging(&self, plan: PlanId) -> Option<Merging> {
        let plan = self.core.plan(plan).expect("plan");
        plan.branches[0].merging().cloned()
    }
}

#[test]
fn a_branch_is_tried_before_it_is_merged_and_again_if_the_project_has_news() {
    let (mut world, plan) = ready(false);
    world.merges = [Merge::Moved].into();
    world.merge(plan, "pr-1").expect("merged");
    let tried = ["try", "merge what was tried"];
    assert_eq!(world.merge_jobs(), [tried, tried].concat());
    let passed = world.jobs.iter().find_map(|job| match job {
        Job::TryMerge { passed, .. } => passed.clone(),
        _ => None,
    });
    assert_eq!(passed, Some(("cargo test".into(), "cab".into())));
}

#[test]
fn a_check_without_a_saved_tree_is_repeated_before_acceptance() {
    let mut world = World::new();
    let steps = vec![writes("api", Some("true"))];
    let plan = world.propose(vec![branch("pr-1", false, steps)]).unwrap();
    world.approve(plan);
    world.holds = |job| matches!(job, Job::Accept { .. });
    world.finish("pr-1-api", "done", None).unwrap();
    world.core.change_plan_of(plan, |_, saved| {
        let (_, record) = saved
            .step_mut(&BranchId("pr-1".into()), &StepId("api".into()))
            .unwrap();
        record.handover.as_mut().unwrap().needs = crate::core::records::Needs::CheckAndReviews;
    });
    world.replace_hub();
    assert_eq!(
        world
            .jobs
            .iter()
            .filter(|job| matches!(job, Job::Check { .. }))
            .count(),
        2
    );
    assert!(matches!(
        world.step_state(plan, "pr-1", "api"),
        StepState::Done { .. }
    ));
}

#[test]
fn an_older_hub_that_only_recorded_the_destination_needs_another_trial() {
    let (mut world, plan) = ready(false);
    let old = serde_json::from_str(r#"{"phase":"joining","onto":"abc"}"#).expect("old plan");
    world.core.change_plan_of(plan, |_, saved| {
        crate::core::merging::set_merging(saved, &BranchId("pr-1".into()), Some(old));
    });
    world.replace_hub();
    assert_eq!(world.merge_jobs(), ["try", "merge what was tried"]);
}

#[test]
fn a_trial_with_nothing_left_never_starts_an_unchecked_merge() {
    let (mut world, plan) = ready(false);
    world.trials.push_back(Trial::NothingNew);
    world.merge(plan, "pr-1").expect("already merged");
    assert_eq!(world.merge_jobs(), ["try"]);
    let heard = world
        .core
        .hear_user(&Caller::Agent(USER_AGENT.into()))
        .unwrap()
        .join(" ");
    assert!(
        heard.contains("`main` already contains the work of `pr-1`"),
        "{heard}"
    );
}

#[test]
fn a_merge_taken_back_at_once_leaves_the_branch_ready_with_its_files() {
    let (mut world, plan) = ready(false);
    world.holds = |job| matches!(job, Job::Merge { .. });
    world
        .decide_branch(plan, "pr-1", BranchDecision::Merge)
        .unwrap();
    let reason = "Git made the merge, but `main` does not have it any more";
    world
        .core
        .done(world.held[0], Err(reason.into()), world.now_ms);
    world.settle();
    let branch = &world.core.plan(plan).unwrap().branches[0];
    assert!(branch.place.is_some());
    assert!(
        matches!(branch.merging(), Some(Merging::Refused(refusal)) if refusal.reason == reason)
    );
    assert!(
        !world
            .jobs
            .iter()
            .any(|job| matches!(job, Job::RemoveBranch { .. }))
    );
}

#[test]
fn an_unchecked_merge_stays_unchecked_when_a_commit_moves() {
    let (mut world, plan) = ready(false);
    world.merges.push_back(Merge::Moved);
    world
        .decide_branch(plan, "pr-1", BranchDecision::MergeUnchecked)
        .expect("merge");
    assert_eq!(world.merge_jobs(), ["merge", "merge"]);
}

#[test]
fn a_branch_without_checks_is_merged_at_once() {
    let mut world = World::new();
    let plan = world
        .propose(vec![branch("pr-1", false, vec![writes("api", None)])])
        .expect("propose");
    world.approve(plan);
    world.finish("pr-1-api", "done", None).expect("finish");
    world.merge(plan, "pr-1").expect("merged");
    assert_eq!(world.merge_jobs(), ["merge"]);
}

/// Such as the review of a pull request, which is not the user's to merge here.
#[test]
fn a_branch_that_changes_nothing_is_read_and_closed() {
    let mut world = World::new();
    let look = step("look", StepKind::Read, &[]);
    let mut fix = branch("pr-2", false, vec![writes("fix", None)]);
    fix.after = vec![BranchId("pr-1".into())];
    let plan = world
        .propose(vec![branch("pr-1", false, vec![look]), fix])
        .expect("propose");
    world.approve(plan);
    world
        .finish("pr-1-look", "it is slow", None)
        .expect("finish");
    let fixes = world.message_of("pr-2-fix");
    assert!(fixes.contains("it is slow"), "{fixes}");
    let builds_on = world.jobs.iter().find_map(|job| match job {
        Job::StartBranch {
            owner, builds_on, ..
        } if owner.branch.0 == "pr-2" => Some(builds_on.as_slice()),
        _ => None,
    });
    let nothing = "what was only looked at isn't merged with the repair";
    assert_eq!(builds_on, Some(&[][..]), "{nothing}");
    let told = world.typed_to(USER_AGENT);
    assert!(told.contains("there is nothing to merge"), "{told}");
    let merged = world.decide_branch(plan, "pr-1", BranchDecision::Merge);
    assert_refused(merged, "nothing to merge");

    let note = "How slow?".into();
    let send_back = BranchDecision::SendBack { note };
    world.decide_branch(plan, "pr-1", send_back).expect("back");
    let asked = world.typed_to(&world.address_of("pr-1-look"));
    assert!(asked.contains("answer again with this in mind"), "{asked}");
    world.finish("pr-1-look", "2 s", None).expect("finish");

    let closed = world.decide_branch(plan, "pr-1", BranchDecision::Close);
    closed.expect("close");
    let read = BranchState::Finished {
        summary: "Do look: 2 s".into(),
    };
    assert_eq!(world.state(plan, "pr-1"), read);
    let is_removed = |job: &Job| matches!(job, Job::RemoveBranch { .. });
    assert!(world.jobs.iter().any(is_removed));
    // What builds on it goes on, and its own work can't be closed like that.
    world.finish("pr-2-fix", "faster", None).expect("finish");
    let closed = world.decide_branch(plan, "pr-2", BranchDecision::Close);
    assert_refused(closed, "changed nothing");
    world.merge(plan, "pr-2").expect("merge");
    assert_eq!(world.core.plan(plan).expect("plan").state, PlanState::Done);
}

/// What was brought into the folder that was made last.
fn brought_in(world: &World) -> Option<(String, Option<String>)> {
    world.jobs.iter().rev().find_map(|job| match job {
        Job::StartStep { id, bring_in, .. } => Some((id.clone(), bring_in.clone())),
        _ => None,
    })
}

#[test]
fn a_check_that_fails_on_the_result_goes_back_with_what_it_printed_and_what_is_new() {
    let mut world = World::new();
    let steps = vec![
        writes("api", Some("cargo test")),
        reviews("look", "api"),
        step("docs", StepKind::Write { check: None }, &["api"]),
    ];
    let plan = world
        .propose(vec![branch("pr-1", true, steps)])
        .expect("propose");
    world.approve(plan);
    world.finish("pr-1-api", "done", None).expect("finish");
    let good = Some(Verdict::Good);
    world.finish("pr-1-look", "fine", good).expect("finish");
    world.finish("pr-1-docs", "written", None).expect("finish");
    world.finish("pr-1", "all there", None).expect("finish");
    world.trials = [failed("two tests failed")].into();
    let refused = world.merge(plan, "pr-1").expect_err("refused");
    assert!(refused.contains("the check of `api`"), "{refused}");
    assert_eq!(world.merge_jobs(), ["try"]);
    let Some(Merging::Refused(refusal)) = world.merging(plan) else {
        panic!("not refused");
    };
    assert_eq!(refusal.printed.as_deref(), Some("two tests failed"));

    let manager = world.address_of("pr-1");
    let before = world.typed_to(&manager);
    let started = world.started().len();
    let note = "Please sort it out".into();
    world
        .decide_branch(plan, "pr-1", BranchDecision::SendBack { note })
        .expect("send back");
    assert_eq!(world.state(plan, "pr-1"), BranchState::Working);
    assert_eq!(
        world.typed_to(&manager),
        before,
        "the manager is left alone"
    );
    let told = world.message_of("pr-1-api");
    for part in ["Please sort it out", "two tests failed", "what is new"] {
        assert!(told.contains(part), "{told}");
    }
    let expected = ("api".to_owned(), Some("main".to_owned()));
    assert_eq!(brought_in(&world), Some(expected));

    world
        .finish("pr-1-api", "sorted out", None)
        .expect("finish");
    assert_eq!(
        world.started().len(),
        started + 1,
        "its manager looks at it, so nobody reviews it again"
    );
    let told = world.typed_to(&manager).split_off(before.len());
    for part in [
        "Please sort it out",
        "the check of `api`",
        "`api`: done\n\nsorted out",
        "You know of `look`, `docs` already",
    ] {
        assert!(told.contains(part), "{told}");
    }
}

#[test]
fn a_branch_without_a_manager_is_reviewed_again_after_it_was_sorted_out() {
    let mut world = World::new();
    let steps = vec![writes("api", Some("cargo test")), reviews("look", "api")];
    let plan = world
        .propose(vec![branch("pr-1", false, steps)])
        .expect("propose");
    world.approve(plan);
    let good = Some(Verdict::Good);
    world.finish("pr-1-api", "done", None).expect("finish");
    world.finish("pr-1-look", "fine", good).expect("finish");
    world.trials = [failed("two tests failed")].into();
    world.merge(plan, "pr-1").expect_err("refused");
    let note = "Please sort it out".into();
    world
        .decide_branch(plan, "pr-1", BranchDecision::SendBack { note })
        .expect("send back");
    world
        .finish("pr-1-api", "sorted out", None)
        .expect("finish");
    assert_eq!(world.started().last(), Some(&"pr-1-look"));
    assert_eq!(world.state(plan, "pr-1"), BranchState::Working);
}

#[test]
fn a_refusal_while_disconnected_is_dated_without_changing_the_revision() {
    let (mut world, plan) = ready(false);
    world.holds = |job| matches!(job, Job::TryMerge { .. });
    world
        .decide_branch(plan, "pr-1", BranchDecision::Merge)
        .unwrap();
    world.core.herdr_disconnected();
    let refused = world.now_ms + 1_000;
    let result = Done::Tried(failed("The test failed"));
    world.core.done(world.held[0], Ok(result), refused);
    let revision = world.revision(plan, "pr-1");
    assert_eq!(world.core.plan(plan).unwrap().waiting()[0].since_ms, None);
    let effects = world.core.take_effects(refused);
    let saved = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::SavePlan(saved) if saved.plan.id == plan => Some(&saved.plan),
            _ => None,
        })
        .unwrap();
    assert_eq!(saved.waiting()[0].since_ms, Some(refused));
    assert_eq!(saved.branches[0].revision, revision);
    assert_eq!(world.revision(plan, "pr-1"), revision);
    world.now_ms = refused + 20_000;
    world.replace_hub();
    assert_eq!(
        world.core.plan(plan).unwrap().waiting()[0].since_ms,
        Some(refused)
    );
}

#[test]
fn an_undated_wait_stays_unknown_until_the_reason_changes() {
    let (mut world, plan) = ready(false);
    // The field is omitted from the saved plan, as in older versions.
    world.core.plans.get_mut(&plan).unwrap().plan.branches[0].waiting_since_ms = None;
    world.replace_hub();
    let original = branch("pr-1", false, vec![writes("api", Some("cargo test"))]);
    let extra = branch("extra", false, vec![writes("docs", None)]);
    world.change(plan, vec![original, extra]);
    assert_eq!(world.core.plan(plan).unwrap().waiting()[1].since_ms, None);

    world
        .core
        .change_plan_of(plan, |_, saved| {
            saved.plan.branches[0].state = BranchState::Failed {
                reason: "Folder lost".into(),
            };
        })
        .unwrap();
    let failed = world.now_ms + 1;
    world.core.take_effects(failed);
    assert_eq!(
        world.core.plan(plan).unwrap().waiting()[1].since_ms,
        Some(failed)
    );
}

#[test]
fn the_user_can_stop_the_checks_of_a_merge() {
    let (mut world, plan) = ready(true);
    let first = world.core.plan(plan).unwrap().waiting()[0]
        .since_ms
        .unwrap();
    world.holds = |job| matches!(job, Job::TryMerge { .. });
    world
        .decide_branch(plan, "pr-1", BranchDecision::Merge)
        .expect("merge");
    assert_eq!(world.merging(plan), Some(Merging::Checking));
    assert_eq!(
        world.core.plan(plan).unwrap().branches[0].waiting_since_ms,
        None
    );
    assert_refused(world.finish("pr-1", "even more", None), "is being merged");

    world
        .decide_branch(plan, "pr-1", BranchDecision::StopMerge)
        .expect("stop");
    assert_eq!(world.stopped, world.held);
    let since = world.core.plan(plan).unwrap().waiting()[0]
        .since_ms
        .unwrap();
    assert!(since > first);
    let passed = Trial::Passed {
        onto: "abc".into(),
        work: "cab".into(),
        tree: "tree".into(),
    };
    let late = Ok(Done::Tried(passed));
    world.core.done(world.held[0], late, world.now_ms);
    world.settle();
    assert_eq!(world.merging(plan), None);
    assert_eq!(
        world.core.plan(plan).unwrap().waiting()[0].since_ms,
        Some(since)
    );
    assert_eq!(world.merge_jobs(), ["try"]);
    assert_refused(
        world.decide_branch(plan, "pr-1", BranchDecision::StopMerge),
        "nothing to stop",
    );
}

#[test]
fn the_user_can_merge_without_waiting_for_the_checks() {
    let (mut world, plan) = ready(false);
    world.holds = |job| matches!(job, Job::TryMerge { .. });
    world
        .decide_branch(plan, "pr-1", BranchDecision::Merge)
        .expect("merge");
    world
        .decide_branch(plan, "pr-1", BranchDecision::MergeUnchecked)
        .expect("merge anyway");
    assert_eq!(world.stopped, world.held);
    assert_eq!(world.merge_jobs(), ["try"], "its folder is still in use");
    let stopped = Err("the check was stopped".to_owned());
    world.core.done(world.held[0], stopped, world.now_ms);
    world.settle();
    assert_eq!(world.merge_jobs(), ["try", "merge"]);
    assert!(matches!(
        world.state(plan, "pr-1"),
        BranchState::Merged { .. }
    ));
}
