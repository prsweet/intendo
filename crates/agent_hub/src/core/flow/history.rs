use agent_hub_client::{FoundBy, History, HistoryAnswer};

use super::comments::comment;
use super::sentences::approved;
use super::*;
use crate::core::history::Evidence;
use crate::facts::{Facts, TakenOut};

impl World {
    fn history(&self, project: &str, request: &History, evidence: Evidence) -> HistoryAnswer {
        let none = TakenOut::none();
        self.core
            .history(project, request, evidence, Facts::new("", &none))
    }
}

#[test]
fn a_new_chat_learns_what_finished_work_was_checked_with() {
    let (mut world, _) = approved(
        false,
        vec![
            writes("api", Some("just build && just test api")),
            writes("ui", Some("just build && just lint")),
            writes("docs", Some("just build && just docs")),
        ],
    );
    let recent = |world: &mut World| {
        let project = world.core.project_state(Path::new(ROOT)).project;
        world.core.recent_work(&project).unwrap()
    };
    world.finish("pr-1-api", "Done", None).unwrap();
    assert!(!recent(&mut world).contains("Finished work"));
    world.finish("pr-1-ui", "Done", None).unwrap();
    let known = recent(&mut world);
    assert!(
        known.contains("Finished work was checked with: `just build` (2 jobs)\n"),
        "{known}"
    );
}

#[test]
fn the_newest_job_comes_first_also_if_its_plan_does_not_say_when_it_was_done() {
    let (mut world, old) = approved(false, vec![writes("old", None)]);
    world.finish("pr-1-old", "Done", None).unwrap();
    world.merge(old, "pr-1").unwrap();
    world.now_ms += 60_000;
    let new = world
        .propose(vec![branch("pr-2", false, vec![writes("new", None)])])
        .unwrap();
    world.approve(new);
    world.finish("pr-2-new", "Done", None).unwrap();
    // As it is read from a plan that was made before there were attempts.
    let saved = world.core.plans.get_mut(&new).unwrap();
    saved.plan.branches[0].steps[0].attempts[0].done_ms = 0;
    let project = world.core.project_state(Path::new(ROOT)).project;
    let known = world.core.recent_work(&project).unwrap();
    let place = |id: &str| known.find(id).unwrap_or_else(|| panic!("{id}: {known}"));
    assert!(place("pr-2/new") < place("pr-1/old"), "{known}");
}

#[test]
fn work_that_was_accepted_as_it_was_says_nothing_about_checks() {
    let steps = ["api", "ui"].map(|id| writes(id, Some("just test")));
    let (mut world, plan) = approved(false, steps.into());
    world.checks = [Err("broken".to_owned()), Err("broken".to_owned())].into();
    for (address, step) in [("pr-1-api", "api"), ("pr-1-ui", "ui")] {
        world.finish(address, "Done", None).unwrap();
        world.decide_step(plan, step, StepDecision::Accept).unwrap();
        let state = world.step_state(plan, "pr-1", step);
        assert!(matches!(state, StepState::Done { .. }), "{state:?}");
    }
    let project = world.core.project_state(Path::new(ROOT)).project;
    let known = world.core.recent_work(&project).unwrap();
    assert!(!known.contains("Finished work"), "{known}");
}

#[test]
fn a_line_keeps_its_author_after_a_correction_a_merge_and_a_restart() {
    let (mut world, plan) = approved(false, vec![writes("api", Some("cargo test"))]);
    world
        .finish("pr-1-api", "It keeps the original order.", None)
        .unwrap();
    let saved = world.core.plan(plan).unwrap();
    let project = saved.project.clone();
    let first = saved.branches[0].steps[0].commit().unwrap().to_owned();
    world
        .comments(plan, vec![comment("api", "Use the short label")])
        .unwrap();
    world.finish("pr-1-api", "Shortened.", None).unwrap();
    world.merge(plan, "pr-1").unwrap();
    world.replace_hub();
    let line = History::Line {
        file: "src/draw.rs".into(),
        line: 7,
    };
    let blame = || Evidence::Line {
        commit: first.clone(),
        subject: "old".into(),
        text: "old".into(),
    };
    let result = world.history(&project, &line, blame());
    assert_eq!(result.origin.as_ref(), Some(&first));
    assert_eq!(result.entries[0].found_by, FoundBy::Commit);
    assert!(result.text.contains("original order"), "{}", result.text);
    assert!(
        result.text.contains("Use the short label"),
        "{}",
        result.text
    );
    assert!(result.text.contains("cargo test"), "{}", result.text);
    assert!(
        world
            .history("elsewhere", &line, blame())
            .entries
            .is_empty()
    );
    let ask = |query: &str| {
        world.history(
            &project,
            &History::Search {
                query: query.into(),
            },
            Evidence::None,
        )
    };
    let by_words = ask("SHORT LABEL");
    assert_eq!(by_words.entries[0].step.0, "api");
    let found = &by_words.entries[0];
    let id = format!("{}/{}/{}", found.plan, found.branch, found.step);
    let detail = world.history(&project, &History::Detail { id }, Evidence::None);
    for proof in [
        "src/draw.rs:7",
        "Use the short label",
        "Shortened.",
        "cargo test",
        &first,
    ] {
        assert!(
            detail.text.contains(proof),
            "{proof} missing in {}",
            detail.text
        );
    }
    assert!(ask("something unrelated").entries.is_empty());
}

#[test]
fn a_missing_commit_never_turns_a_title_into_proof() {
    let (mut world, plan) = approved(false, vec![writes("api", None)]);
    world
        .finish("pr-1-api", "The user wants it blue", None)
        .unwrap();
    let saved = world.core.plans.get_mut(&plan).unwrap();
    let project = saved.plan.project.clone();
    let step = &mut saved.plan.branches[0].steps[0];
    let subject = step.draft.title.clone();
    step.attempts.clear();
    let source = Evidence::Line {
        commit: "abc123".into(),
        subject,
        text: "blue".into(),
    };
    let answer = world.history(
        &project,
        &History::Line {
            file: "a".into(),
            line: 1,
        },
        source,
    );
    assert_eq!(answer.entries[0].found_by, FoundBy::Subject);
    assert!(answer.text.contains("Possible"), "{}", answer.text);
    assert!(answer.text.contains("Agent report"), "{}", answer.text);
    assert!(!answer.text.contains("User said"));
}

#[test]
fn an_earlier_commit_that_an_old_plan_did_not_keep_is_possibly_of_the_step() {
    let (mut world, plan) = approved(false, vec![writes("api", None)]);
    world.finish("pr-1-api", "Blue.", None).unwrap();
    let saved = world.core.plan(plan).unwrap();
    let project = saved.project.clone();
    let step = &saved.branches[0].steps[0];
    assert!(step.commit().is_some());
    let line_of = |subject: String| {
        let request = History::Line {
            file: "a".into(),
            line: 1,
        };
        let evidence = Evidence::Line {
            commit: "abc123".into(),
            subject,
            text: "blue".into(),
        };
        world.history(&project, &request, evidence)
    };
    let answer = line_of(step.draft.title.clone());
    assert_eq!(answer.entries[0].found_by, FoundBy::Subject);
    assert!(answer.text.contains("Possible job"), "{}", answer.text);
    let answer = line_of("Something else".into());
    assert!(answer.entries.is_empty(), "{}", answer.text);
}

#[test]
fn a_long_answer_keeps_its_beginning_and_the_matching_passage() {
    let (mut world, plan) = approved(false, vec![writes("api", None)]);
    let report = format!(
        "There was a race while opening the file. {}\n\nThe shell creates an empty receipt before writing.",
        "Other details. ".repeat(200)
    );
    world.finish("pr-1-api", &report, None).unwrap();
    let project = &world.core.plan(plan).unwrap().project;
    let answer = world.history(
        project,
        &History::Search {
            query: "receipt".into(),
        },
        Evidence::None,
    );
    assert!(answer.text.contains("race while opening"));
    assert!(answer.text.contains("empty receipt"), "{}", answer.text);
    assert!(answer.text.len() <= 1200);
}

#[test]
fn an_unchecked_merge_does_not_inherit_the_writers_check() {
    let (mut world, plan) = approved(false, vec![writes("api", Some("cargo test"))]);
    world.finish("pr-1-api", "Added a label.", None).unwrap();
    world
        .decide_branch(plan, "pr-1", BranchDecision::MergeUnchecked)
        .unwrap();
    let project = &world.core.plan(plan).unwrap().project;
    let result = world.history(
        project,
        &History::Search {
            query: "label".into(),
        },
        Evidence::None,
    );
    assert!(result.text.contains("cargo test"), "{}", result.text);
    assert!(
        result.text.contains("without a confirmed check"),
        "{}",
        result.text
    );
    assert!(!result.text.contains("Checks passed on the merge"));
}

#[test]
fn stopping_a_plan_does_not_erase_a_commit_that_is_in_head() {
    let (mut world, plan) = approved(false, vec![writes("api", None)]);
    world.finish("pr-1-api", "Blue.", None).unwrap();
    let saved = world.core.plan(plan).unwrap();
    let commit = saved.branches[0].steps[0].commit().unwrap().to_owned();
    let project = saved.project.clone();
    world
        .core
        .decide_plan(
            DecidePlan {
                id: plan,
                decision: Decision::Cancel,
            },
            world.now_ms,
        )
        .unwrap();
    let request = History::Line {
        file: "label".into(),
        line: 1,
    };
    let evidence = || Evidence::Line {
        commit: commit.clone(),
        subject: "Do api".into(),
        text: "blue".into(),
    };
    let result = world.history(&project, &request, evidence());
    assert_eq!(result.entries[0].found_by, FoundBy::Commit);
    assert!(
        result.text.contains("cancelled, dropped"),
        "{}",
        result.text
    );
    assert!(!result.text.contains("Merged into"));
    world.core.plans.get_mut(&plan).unwrap().is_try_out = true;
    assert!(
        world
            .history(&project, &request, evidence())
            .entries
            .is_empty()
    );
}

#[test]
fn an_earlier_comment_is_found_even_after_a_later_one() {
    let (mut world, plan) = approved(false, vec![writes("api", None)]);
    world.finish("pr-1-api", "Done.", None).unwrap();
    world
        .comments(plan, vec![comment("api", "Use green here")])
        .unwrap();
    world.finish("pr-1-api", "Changed.", None).unwrap();
    world
        .comments(plan, vec![comment("api", "Leave a gap")])
        .unwrap();
    world.finish("pr-1-api", "Spaced.", None).unwrap();
    let project = &world.core.plan(plan).unwrap().project;
    let reply = world.history(
        project,
        &History::Search {
            query: "green".into(),
        },
        Evidence::None,
    );
    assert!(reply.text.contains("Use green here"), "{}", reply.text);
    assert!(!reply.text.contains("Leave a gap"));
    let reply = world.history(
        project,
        &History::Detail {
            id: format!("{plan}/pr-1/api"),
        },
        Evidence::None,
    );
    assert!(reply.text.contains("Leave a gap"), "{}", reply.text);
}

#[test]
fn a_reused_step_id_is_not_proof_that_an_old_check_ran_on_the_new_job() {
    let (mut world, plan) = approved(false, vec![writes("api", Some("test_old"))]);
    world.finish("pr-1-api", "Old.", None).unwrap();
    world
        .comments(plan, vec![comment("api", "Make the old menu green")])
        .unwrap();
    let mut step = writes("api", None);
    step.title = "Invoices".into();
    step.task = "Print an invoice".into();
    world.change(plan, vec![branch("pr-1", false, vec![step])]);
    world.approve(plan);
    let project = &world.core.plan(plan).unwrap().project;
    let answer = world.history(
        project,
        &History::Search {
            query: "invoice".into(),
        },
        Evidence::None,
    );
    assert!(!answer.text.contains("test_old"), "{}", answer.text);
    assert!(!answer.text.contains("old menu"), "{}", answer.text);
    let detail = world.history(
        project,
        &History::Detail {
            id: format!("{plan}/pr-1/api"),
        },
        Evidence::None,
    );
    assert!(detail.text.contains("different task"), "{}", detail.text);
    assert!(detail.text.contains("old menu"), "{}", detail.text);
}

#[test]
fn what_was_said_before_a_change_still_counts_for_a_step_that_stayed_the_same() {
    let (mut world, plan) = approved(false, vec![writes("api", None)]);
    world.finish("pr-1-api", "Done.", None).unwrap();
    world
        .comments(plan, vec![comment("api", "Use green here")])
        .unwrap();
    world.finish("pr-1-api", "Green.", None).unwrap();
    // The manager writes it anew after that comment, with another check, and it is still that step.
    let mut same = writes("api", Some("cargo test"));
    same.task = "Do it in green".into();
    let steps = vec![same, writes("docs", None)];
    world.change(plan, vec![branch("pr-1", false, steps)]);
    world.approve(plan);
    let answer = world.history(
        &world.core.plan(plan).unwrap().project,
        &History::Search {
            query: "green".into(),
        },
        Evidence::None,
    );
    assert!(answer.text.contains("Use green here"), "{}", answer.text);
}

#[test]
fn a_review_with_the_title_of_a_commit_has_not_written_it() {
    let mut review = reviews("review", "api");
    review.title = "Add a label".into();
    let (mut world, plan) = approved(false, vec![writes("api", None), review]);
    world.finish("pr-1-api", "Blue.", None).unwrap();
    world
        .finish("pr-1-review", "Fine.", Some(Verdict::Good))
        .unwrap();
    let project = &world.core.plan(plan).unwrap().project;
    let request = History::Line {
        file: "a".into(),
        line: 1,
    };
    let evidence = Evidence::Line {
        commit: "abc123".into(),
        subject: "Add a label".into(),
        text: "blue".into(),
    };
    let answer = world.history(project, &request, evidence);
    assert!(answer.entries.is_empty(), "{}", answer.text);
}

#[test]
fn a_new_chat_learns_that_the_user_decided_it_and_what_they_asked_for() {
    let mut step = writes("night", None);
    step.task = "Say good night by name, in lower case and without an exclamation mark".into();
    let mut world = World::new();
    let asked = "Say good night by name, please";
    let plan = world.propose_for(asked, vec![branch("pr-1", false, vec![step])]);
    let plan = plan.expect("propose");
    world.approve(plan);
    world
        .finish("pr-1-night", "Added good_night.", None)
        .unwrap();
    let plan = world.core.plan(plan).unwrap();
    let project = &plan.project;
    let commit = plan.branches[0].steps[0].commit().unwrap().to_owned();
    let facts = "\
- Mail goes out at night\n\
- Every greeting is lower case and has no exclamation mark (decided by the user, 2026-12-27: \"no shouting\")\n\
- The lower tests are slow";
    let none = TakenOut::none();
    let facts = Facts::new(facts, &none);
    let ask = |request: History, evidence| world.core.history(project, &request, evidence, facts);
    let line = History::Line {
        file: "greet.py".into(),
        line: 6,
    };
    let blame = Evidence::Line {
        commit,
        subject: String::new(),
        text: "return \"good night, \" + name".into(),
    };
    let answer = ask(line, blame).text;
    assert!(
        answer.contains("Known in this project: Every greeting is lower case"),
        "{answer}"
    );
    assert!(
        answer.contains("(decided by the user, 2026-12-27: \"no shouting\")"),
        "{answer}"
    );
    assert!(
        answer.contains("as quoted by the planner: \"Say good night by name"),
        "{answer}"
    );
    assert!(!answer.contains("words unknown"), "{answer}");
    assert!(
        !answer.contains("Mail") && !answer.contains("slow"),
        "{answer}"
    );

    let search = |query: &str| History::Search {
        query: query.into(),
    };
    let only_a_fact = ask(search("mail"), Evidence::None);
    assert!(only_a_fact.entries.is_empty());
    assert!(only_a_fact.text.contains("Mail goes out at night"));
    let nothing = ask(search("invoice"), Evidence::None).text;
    assert!(!nothing.contains("Known"), "{nothing}");
}
