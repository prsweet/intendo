//! What can still be looked up about a plan when everybody who worked on it is gone.

use agent_hub_client::Seat;

use super::super::past::What;
use super::comments::comment;
use super::sentences::approved;
use super::*;

impl World {
    fn past(&self, plan: PlanId) -> Vec<(Option<&str>, &What)> {
        let past = self.core.plans[&plan].past.iter();
        past.map(|it| (it.step.as_ref().map(|step| step.0.as_str()), &it.what))
            .collect()
    }
}

fn said(text: &str, about: Option<&str>) -> What {
    What::Said {
        text: text.into(),
        about: about.map(str::to_owned),
    }
}

fn passed(commit: &str) -> What {
    What::Passed {
        check: "cargo test".into(),
        commit: commit.into(),
    }
}

#[test]
fn the_words_of_the_user_and_what_was_checked_outlast_the_branch() {
    let (mut world, plan) = approved(false, vec![writes("api", Some("cargo test"))]);
    world.finish("pr-1-api", "written", None).expect("finish");
    let first = world.core.plan(plan).expect("plan").branches[0].steps[0]
        .commit()
        .expect("a commit")
        .to_owned();
    world
        .comments(plan, vec![comment("api", " Make it blue ")])
        .expect("comments");
    world.finish("pr-1-api", "blue", None).expect("finish");
    world
        .decide_branch(
            plan,
            "pr-1",
            BranchDecision::SendBack {
                note: "And larger".into(),
            },
        )
        .expect("send back");
    world.finish("pr-1-api", "larger", None).expect("finish");
    world.merge(plan, "pr-1").expect("merge");
    world.replace_hub();

    let commits = world.core.plan(plan).expect("plan").branches[0].steps[0]
        .attempts
        .iter()
        .filter_map(|attempt| attempt.commit.clone())
        .collect::<Vec<_>>();
    assert_eq!(commits.first(), Some(&first));
    let BranchState::Merged {
        commit: Some(merged),
        ..
    } = world.state(plan, "pr-1")
    else {
        panic!("it is merged with a commit");
    };
    let checked = |index: usize| passed(&commits[index]);
    assert_eq!(
        world.past(plan),
        [
            (None, &What::Approved),
            (Some("api"), &checked(0)),
            (Some("api"), &said("Make it blue", Some("src/draw.rs:7"))),
            (Some("api"), &checked(1)),
            (None, &said("And larger", None)),
            (Some("api"), &checked(2)),
            (Some("api"), &passed(&merged)),
            (
                None,
                &What::Merged {
                    commit: Some(merged.clone()),
                    is_checked: true
                }
            ),
        ]
    );
}

#[test]
fn after_a_restart_only_the_tree_that_was_tried_gets_credit_for_the_checks() {
    for tree in ["tree", "different"] {
        let (mut world, plan) = approved(false, vec![writes("api", Some("cargo test"))]);
        world.finish("pr-1-api", "written", None).unwrap();
        world.holds = |job| matches!(job, Job::Merge { .. });
        world
            .decide_branch(plan, "pr-1", BranchDecision::Merge)
            .unwrap();
        world.merges.push_back(Merge::Done(Some(MergeCommit {
            commit: "merged".into(),
            tree: tree.into(),
        })));
        world.replace_hub();
        let past = world.past(plan);
        let is_checked = tree == "tree";
        let expected = What::Merged {
            commit: Some("merged".into()),
            is_checked,
        };
        assert_eq!(past.last(), Some(&(None, &expected)));
        assert_eq!(past.contains(&(Some("api"), &passed("merged"))), is_checked);
    }
}

#[test]
fn a_merge_that_was_not_checked_does_not_claim_it() {
    let (mut world, plan) = approved(false, vec![writes("api", Some("cargo test"))]);
    world.finish("pr-1-api", "written", None).expect("finish");
    world
        .decide_branch(plan, "pr-1", BranchDecision::MergeUnchecked)
        .expect("merge");
    let past = world.past(plan);
    let (_, last) = past.last().expect("the merge");
    assert!(
        matches!(
            last,
            What::Merged {
                is_checked: false,
                ..
            }
        ),
        "{last:?}"
    );
    let checks = past.iter();
    let checks = checks.filter(|(_, what)| matches!(what, What::Passed { .. }));
    assert_eq!(checks.count(), 1);
}

#[test]
fn only_the_user_is_quoted_as_the_user() {
    let (mut world, plan) = approved(true, vec![writes("api", None)]);
    world.finish("pr-1-api", "written", None).expect("finish");
    let manager = Caller::Agent(world.address_of("pr-1"));
    let back = DecideStep {
        revision: world.revision(plan, "pr-1"),
        plan,
        branch: BranchId("pr-1".into()),
        step: StepId("api".into()),
        decision: StepDecision::SendBack {
            note: "The user wants it green".into(),
        },
    };
    world
        .core
        .decide_step(&manager, back, world.now_ms)
        .expect("send back");
    assert_eq!(world.past(plan), [(None, &What::Approved)]);
}

#[test]
fn who_proposed_a_plan_is_known_after_others_have_led_the_project() {
    let (mut world, plan) = approved(false, vec![writes("api", None)]);
    let project = world.core.plan(plan).expect("plan").project.clone();
    let hub = &mut world.core.hub;
    hub.managers.insert(project.clone(), USER_AGENT.into());
    for next in ["second", "third"] {
        let party = Party {
            address: Some(next.into()),
            name: next.into(),
        };
        let seat = Seat::ProjectManager;
        world.core.take_seat(&project, seat, party, false);
    }
    let saved = &world.core.plans[&plan];
    assert_eq!(saved.plan.by.name, "third");
    let first = saved.first_by.as_ref().and_then(|it| it.address.as_deref());
    assert_eq!(first, Some(USER_AGENT));
}
