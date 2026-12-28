//! The same way with real git and real folders. Only the agents are made up.

use std::path::{Path, PathBuf};
use std::process::Command;

use agent_files::Home;

use super::trying::{RUNNER, claim, try_out, with_manager};
use super::*;

#[expect(clippy::disallowed_methods, reason = "a test has no executor to block")]
fn git(folder: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(folder)
        .args(arguments)
        .output()
        .expect("git");
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "git {arguments:?}: {said}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    said.trim().to_owned()
}

impl World {
    /// Writes in the folder that this agent was started in.
    fn writes_file(&self, name: &str, file: &str, content: &str) {
        std::fs::write(self.folder_of(name).join(file), content).expect("write");
    }

    fn folder_of(&self, name: &str) -> PathBuf {
        let launches = self.launches.iter().rev();
        let mut launches = launches.filter(|(_, it)| it.name.as_deref() == Some(name));
        let folder = launches.next().and_then(|(_, it)| it.directory.clone());
        folder.expect("a folder")
    }
}

/// A project with one commit, in `folder`.
fn real_world(folder: &Path) -> (World, PathBuf) {
    let project = folder.join("app");
    std::fs::create_dir(&project).expect("project");
    git(&project, &["init", "--initial-branch=main"]);
    git(&project, &["config", "user.name", "Somebody"]);
    git(&project, &["config", "user.email", "somebody@example.com"]);
    std::fs::write(project.join("cart"), "empty\n").expect("write");
    git(&project, &["add", "."]);
    git(&project, &["commit", "-m", "Start"]);
    let root = project.canonicalize().expect("root");
    let repositories = Repositories::new(Home::at(folder.join("home")));
    let world = World::at(root.to_str().expect("path"), Some(repositories));
    (world, project)
}

#[test]
fn a_step_changed_during_review_is_checked_and_reviewed_again_after_restart() {
    let folder = tempfile::tempdir().unwrap();
    let (mut world, project) = real_world(folder.path());
    let steps = vec![writes("api", Some("test -f cart")), reviews("look", "api")];
    let plan = world.propose(vec![branch("pr-1", false, steps)]).unwrap();
    world.approve(plan);
    world.writes_file("pr-1-api", "cart", "one\n");
    world.finish("pr-1-api", "done", None).unwrap();
    let writer = world.folder_of("pr-1-api");
    let reviewer = world.folder_of("pr-1-look");
    world.writes_file("pr-1-api", "cart", "two\n");
    git(&writer, &["commit", "-am", "Changed during review"]);
    world.replace_hub();
    world
        .finish("pr-1-look", "fine", Some(Verdict::Good))
        .unwrap();
    assert_eq!(git(&project, &["show", "intendo/pr-1:cart"]), "empty");
    assert_eq!(git(&reviewer, &["show", "HEAD:cart"]), "two");
    assert_eq!(world.step_state(plan, "pr-1", "look"), StepState::Working);
    assert!(
        world.core.plans[&plan]
            .past
            .iter()
            .all(|moment| !matches!(moment.what, crate::core::past::What::Passed { .. }))
    );

    git(&writer, &["commit", "--allow-empty", "-m", "Same files"]);
    world.replace_hub();
    world
        .finish("pr-1-look", "still fine", Some(Verdict::Good))
        .unwrap();
    assert_eq!(git(&project, &["show", "intendo/pr-1:cart"]), "two");
    let jobs = world.jobs.iter();
    let checks = jobs.filter(|job| matches!(job, Job::Check { .. }));
    assert_eq!(checks.count(), 2);
}

#[test]
fn a_screen_without_a_new_commit_names_the_revision_that_was_tried() {
    let folder = tempfile::tempdir().unwrap();
    let (mut world, project) = real_world(folder.path());
    let head = git(&project, &["rev-parse", "HEAD"]);
    let plan = world
        .propose(vec![branch("pr-1", false, vec![writes("api", None)])])
        .unwrap();
    world.approve(plan);
    world.finish_with_screen("pr-1-api");
    let branch = &world.core.plans[&plan].plan.branches[0];
    assert!(branch.steps[0].attempts[0].commit.is_none());
    assert_eq!(branch.screens[0].commit.as_ref(), Some(&head));
}

#[test]
fn a_new_plan_from_a_stopped_branch_names_where_its_work_goes() {
    let folder = tempfile::tempdir().expect("folder");
    let (mut world, project) = real_world(folder.path());
    let head = git(&project, &["rev-parse", "HEAD"]);
    let manager = Caller::Agent(USER_AGENT.into());
    let first = world
        .propose(vec![branch("icons", false, vec![writes("draw", None)])])
        .expect("propose");
    world.approve(first);
    world.writes_file("icons-draw", "cart", "icons\n");
    world
        .finish("icons-draw", "Added icons", None)
        .expect("finish");
    let note = "Try another icon".to_owned();
    world
        .decide_branch(first, "icons", BranchDecision::SendBack { note })
        .expect("send back");
    world.writes_file("icons-draw", "cart", "unfinished\n");
    let stop = DecidePlan {
        about: agent_hub_client::Proposed::Plan,
        id: first,
        decision: Decision::Stop,
    };
    world.core.decide_plan(stop, world.now_ms).expect("stop");
    world.settle();
    let news = world.core.hear_user(&manager).expect("news").join(" ");
    assert!(
        news.contains("intendo/icons") && news.contains("main"),
        "{news}"
    );
    assert_eq!(git(&project, &["show", "intendo/icons:cart"]), "icons");

    let mut next = branch("send", false, vec![writes("draw", None)]);
    next.from = Base::Commit("intendo/icons".into());
    let second = world.propose(vec![next]).expect("propose");
    assert_eq!(world.state(second, "send"), BranchState::Waiting);
    world.approve(second);
    world.writes_file("send-draw", "cart", "plane\n");
    world
        .finish("send-draw", "Added a plane", None)
        .expect("finish");
    let ready = world.typed_to(USER_AGENT);
    assert!(
        ready.contains("Merging it updates `intendo/icons`"),
        "{ready}"
    );
    world.merge(second, "send").expect("merge");
    let news = world.core.hear_user(&manager).expect("news").join(" ");
    assert!(
        news.contains("merged `send` into `intendo/icons`"),
        "{news}"
    );
    assert_eq!(git(&project, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&project, &["show", "intendo/icons:cart"]), "plane");
    world.replace_hub();
    assert_eq!(
        world.core.plan(first).expect("plan").state,
        PlanState::Cancelled
    );
    assert!(matches!(world.state(second, "send"),
        BranchState::Merged { into: Some(target), .. } if target == "intendo/icons"));
}

#[test]
fn two_branches_with_a_failing_check_and_a_conflict_end_up_in_a_clean_project() {
    let folder = tempfile::tempdir().expect("folder");
    let (mut world, project) = real_world(folder.path());

    let steps = vec![
        writes("api", Some("test -f tested")),
        writes("totals", None),
    ];
    let plan = world
        .propose(vec![
            branch("pr-1", true, steps),
            branch("pr-2", false, vec![writes("docs", None)]),
        ])
        .expect("propose");
    world.approve(plan);

    world.writes_file("pr-1-api", "cart", "items\n");
    world
        .finish("pr-1-api", "Added items", None)
        .expect("finish");
    assert_eq!(world.step_state(plan, "pr-1", "api"), StepState::Working);
    world.writes_file("pr-1-api", "tested", "yes\n");
    world
        .finish("pr-1-api", "Added a test", None)
        .expect("finish");
    assert!(matches!(
        world.step_state(plan, "pr-1", "api"),
        StepState::Done { .. }
    ));

    world.writes_file("pr-1-totals", "cart", "totals\n");
    world
        .finish("pr-1-totals", "Added totals", None)
        .expect("finish");
    assert_eq!(world.step_state(plan, "pr-1", "totals"), StepState::Working);
    let told = world.typed.iter().any(|(_, text)| text.contains("cart"));
    assert!(told, "{:?}", world.typed);
    world.writes_file("pr-1-totals", "cart", "items\ntotals\n");
    world
        .finish("pr-1-totals", "Kept both", None)
        .expect("finish");
    world
        .finish("pr-1", "The cart works", None)
        .expect("finish");

    world.writes_file("pr-2-docs", "notes", "How to use it\n");
    world
        .finish("pr-2-docs", "Wrote them", None)
        .expect("finish");

    world.merge(plan, "pr-1").expect("merge pr-1");
    world.merge(plan, "pr-2").expect("merge pr-2");

    assert_eq!(world.core.plan(plan).expect("plan").state, PlanState::Done);
    let read = |file: &str| std::fs::read_to_string(project.join(file)).expect("read");
    assert_eq!(read("cart"), "items\ntotals\n");
    assert_eq!(read("notes"), "How to use it\n");
    assert_eq!(git(&project, &["status", "--porcelain"]), "");
    assert_eq!(
        git(&project, &["branch", "--format=%(refname:short)"]),
        "main"
    );
    assert_eq!(git(&project, &["worktree", "list"]).lines().count(), 1);
    let log = git(&project, &["log", "--format=%s"]);
    for title in ["Do api", "Do totals", "Do docs"] {
        assert_eq!(
            log.lines().filter(|line| *line == title).count(),
            1,
            "{log}"
        );
    }
}

#[test]
fn a_restart_finds_a_branch_made_before_its_place_was_saved() {
    for cancel in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let (mut world, project) = real_world(folder.path());
        git(&project, &["branch", "intendo/ui"]);
        world.holds = |job| matches!(job, Job::StartBranch { .. });
        let id = world
            .propose(vec![branch("ui", false, vec![writes("api", None)])])
            .unwrap();
        world.approve(id);
        let held = world.jobs.last().cloned().unwrap();
        let Done::BranchStarted(place) = world.do_job(&held).unwrap() else {
            panic!("expected a branch")
        };
        assert_eq!(place.git_branch, "intendo/ui-2");
        if cancel {
            let stop = DecidePlan {
                id,
                about: agent_hub_client::Proposed::Plan,
                decision: Decision::Stop,
            };
            world.core.decide_plan(stop, world.now_ms).unwrap();
            world.settle();
        }
        world.replace_hub();
        if cancel {
            assert!(!place.folder.exists());
            assert_eq!(git(&project, &["worktree", "list"]).lines().count(), 1);
        } else {
            let branch = &world.core.plan(id).unwrap().branches[0];
            assert_eq!(branch.place.as_ref(), Some(&place));
            assert_eq!(world.folder_of("ui-api").parent(), place.folder.parent());
        }
        assert_eq!(
            git(&project, &["rev-parse", "intendo/ui"]),
            place.started_from
        );
    }
}

#[test]
fn a_folder_that_a_replaced_hub_never_heard_of_goes_when_the_next_one_starts() {
    let folder = tempfile::tempdir().expect("folder");
    let (mut world, project) = real_world(folder.path());
    world.holds = |job| matches!(job, Job::StartStep { .. });
    let plan = world
        .propose(vec![branch("pr-1", false, vec![writes("api", None)])])
        .expect("propose");
    world.approve(plan);
    let held = world.jobs.last().cloned().expect("a job");
    // Git makes the folder, and nobody hears of it.
    world.do_job(&held).expect("a folder");
    let decide = DecidePlan {
        about: agent_hub_client::Proposed::Plan,
        id: plan,
        decision: Decision::Stop,
    };
    world
        .core
        .decide_plan(decide, world.now_ms)
        .expect("cancel");
    world.settle();
    // The project, the branch and the step: nothing goes while git may be at work.
    assert_eq!(git(&project, &["worktree", "list"]).lines().count(), 3);

    world.replace_hub();
    assert_eq!(git(&project, &["worktree", "list"]).lines().count(), 1);
}

#[test]
fn a_merge_that_breaks_a_check_never_reaches_the_project() {
    let folder = tempfile::tempdir().expect("folder");
    let (mut world, project) = real_world(folder.path());
    let runs = folder.path().join("runs");
    let check = format!(
        "echo ran >> '{}'; test $(ls *.txt | wc -l) -lt 2",
        runs.display()
    );
    let plan = world
        .propose(vec![
            branch("pr-1", false, vec![writes("api", Some(&check))]),
            branch("pr-2", false, vec![writes("docs", Some(&check))]),
        ])
        .expect("propose");
    world.approve(plan);
    for (name, file) in [("pr-1-api", "api.txt"), ("pr-2-docs", "docs.txt")] {
        world.writes_file(name, file, "new\n");
        world.finish(name, "done", None).expect("finish");
    }
    let count = || {
        std::fs::read_to_string(&runs)
            .expect("runs")
            .lines()
            .count()
    };
    assert_eq!(count(), 2);

    // Nothing is new in the project, so the check has passed on this very work.
    world.merge(plan, "pr-1").expect("merge pr-1");
    assert_eq!(count(), 2);

    // Each passes the check by itself, but not both together.
    let head = git(&project, &["rev-parse", "HEAD"]);
    let refused = world.merge(plan, "pr-2").expect_err("refused");
    assert!(refused.contains("the check of `docs`"), "{refused}");
    assert_eq!(count(), 3);
    assert_eq!(git(&project, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&project, &["status", "--porcelain"]), "");
    // The project and the branch, but not where it was tried.
    assert_eq!(git(&project, &["worktree", "list"]).lines().count(), 2);

    world
        .decide_branch(plan, "pr-2", BranchDecision::MergeUnchecked)
        .expect("merge in spite of it");
    assert_eq!(world.core.plan(plan).expect("plan").state, PlanState::Done);
    assert_eq!(count(), 3);
    assert_eq!(git(&project, &["worktree", "list"]).lines().count(), 1);
}

#[test]
fn a_review_and_a_test_see_all_of_the_work_and_leave_nothing_of_their_own() {
    let folder = tempfile::tempdir().expect("folder");
    let (mut world, project) = real_world(folder.path());
    let steps = vec![
        writes("api", None),
        reviews("look", "api"),
        tests("try", &["api"]),
    ];
    let plan = world
        .propose(vec![branch("pr-1", false, steps)])
        .expect("propose");
    world.approve(plan);

    // Neither saved with git nor told to anybody.
    world.writes_file("pr-1-api", "cart", "items\n");
    world.writes_file("pr-1-api", "new", "one\n");
    world.finish("pr-1-api", "done", None).expect("finish");
    let review = world.message_of("pr-1-look");
    assert!(
        review.contains("+items") && review.contains("+one"),
        "{review}"
    );
    world.writes_file("pr-1-look", "cart", "scribbled on\n");
    world.writes_file("pr-1-look", "mine", "scribbled on\n");
    world
        .finish("pr-1-look", "one is missing", Some(Verdict::NeedsChanges))
        .expect("review");

    world.writes_file("pr-1-api", "new", "one\ntwo\n");
    world.finish("pr-1-api", "done", None).expect("finish");
    let told = world.typed_to(&world.address_of("pr-1-look"));
    let is_only_what_is_new = told.contains("+two") && !told.contains("+items");
    assert!(is_only_what_is_new, "{told}");
    let copy = world.folder_of("pr-1-look");
    assert!(!copy.join("mine").exists());
    world
        .finish("pr-1-look", "fine", Some(Verdict::Good))
        .expect("review");
    assert!(!copy.exists());

    let test = world.message_of("pr-1-try");
    assert!(test.contains("+items") && test.contains("+two"), "{test}");
    let copy = world.folder_of("pr-1-try");
    world.writes_file("pr-1-try", "cart", "scribbled on\n");
    world
        .finish("pr-1-try", "it works", Some(Verdict::Good))
        .expect("test");
    world.merge(plan, "pr-1").expect("merge");
    assert!(!copy.exists());
    assert_eq!(git(&project, &["show", "HEAD:cart"]), "items");
    assert_eq!(git(&project, &["show", "HEAD:new"]), "one\ntwo");
    assert_eq!(git(&project, &["ls-files"]), "cart\nnew");
    assert_eq!(git(&project, &["worktree", "list"]).lines().count(), 1);
}

#[test]
fn a_restart_removes_only_the_try_out_that_was_replaced() {
    let folder = tempfile::tempdir().unwrap();
    let (world, _) = real_world(folder.path());
    let (mut world, manager) = with_manager(world);
    world.holds = |job| matches!(job, Job::CopyProject { .. });
    try_out(&mut world, &manager, claim("First"));
    let held = world.jobs.last().cloned().unwrap();
    let Done::Copied { copy, .. } = world.do_job(&held).unwrap() else {
        panic!("expected a copy")
    };
    try_out(&mut world, &manager, claim("Second"));
    world.replace_hub();
    assert!(!copy.folder.exists());
    assert!(world.folder_of(RUNNER).exists());
}

#[test]
fn whoever_tries_something_out_has_what_is_not_committed_and_leaves_nothing() {
    let folder = tempfile::tempdir().expect("folder");
    let (world, project) = real_world(folder.path());
    let (mut world, manager) = with_manager(world);
    std::fs::write(project.join("cart"), "half done\n").expect("write");
    std::fs::write(project.join("new"), "new\n").expect("write");
    let status = git(&project, &["status", "--porcelain"]);
    try_out(&mut world, &manager, claim("The cart is half done"));
    let copy = world.folder_of(RUNNER);
    let read = |file: &str| std::fs::read_to_string(copy.join(file)).expect("read");
    assert_eq!(
        (read("cart"), read("new")),
        ("half done\n".into(), "new\n".into())
    );

    world.writes_file(RUNNER, "cart", "broken\n");
    world
        .finish(RUNNER, "It is", Some(Verdict::Good))
        .expect("finish");
    assert!(!copy.parent().expect("around it").exists());
    assert_eq!(git(&project, &["worktree", "list"]).lines().count(), 1);
    assert_eq!(git(&project, &["status", "--porcelain"]), status);
    let cart = std::fs::read_to_string(project.join("cart")).expect("read");
    assert_eq!(cart, "half done\n");
}

#[test]
fn an_edit_after_a_successful_trial_has_to_pass_the_check_too() {
    let folder = tempfile::tempdir().expect("folder");
    let (mut world, project) = real_world(folder.path());
    let steps = vec![writes("api", Some("grep -q items cart"))];
    let plan = world
        .propose(vec![branch("pr-1", false, steps)])
        .expect("plan");
    world.approve(plan);
    world.writes_file("pr-1-api", "cart", "items\n");
    world.finish("pr-1-api", "Items", None).expect("finish");
    let place = world.core.plan(plan).expect("plan").branches[0]
        .place
        .clone()
        .expect("place");
    let before = git(&project, &["rev-parse", "HEAD"]);
    world.holds = |job| matches!(job, Job::Merge { .. });
    world
        .decide_branch(plan, "pr-1", BranchDecision::Merge)
        .expect("merge");
    assert_eq!(world.held.len(), 1);
    std::fs::write(place.folder.join("cart"), "nothing\n").expect("write");
    world.replace_hub();
    assert_eq!(git(&project, &["rev-parse", "HEAD"]), before);
    assert!(matches!(
        world.state(plan, "pr-1"),
        BranchState::Ready {
            merging: Some(Merging::Refused(_)),
            ..
        }
    ));
    world
        .decide_branch(plan, "pr-1", BranchDecision::MergeUnchecked)
        .expect("merge anyway");
    assert_eq!(git(&project, &["show", "HEAD:cart"]), "nothing");
}

#[test]
fn what_the_user_changes_by_hand_is_checked_again_and_merged() {
    let folder = tempfile::tempdir().expect("folder");
    let (mut world, project) = real_world(folder.path());
    let steps = vec![writes("api", Some("grep -q items cart"))];
    let plan = world.propose(vec![branch("pr-1", false, steps)]);
    let plan = plan.expect("propose");
    world.approve(plan);
    world.writes_file("pr-1-api", "cart", "items\n");
    world.finish("pr-1-api", "Items", None).expect("finish");
    let place = world.core.plan(plan).expect("plan").branches[0]
        .place
        .clone();
    let place = place.expect("a folder").folder;

    // The check does not pass on this any more.
    std::fs::write(place.join("cart"), "nothing\n").expect("write");
    let refused = world.merge(plan, "pr-1").expect_err("it was merged");
    assert!(refused.contains("the check of `api`"), "{refused}");
    // Nor when the user tries once more, with nothing new.
    assert!(world.merge(plan, "pr-1").is_err());

    std::fs::write(place.join("cart"), "items, by hand\n").expect("write");
    // Left behind by a program that was run there.
    std::fs::write(place.join("log"), "noise\n").expect("write");
    world.merge(plan, "pr-1").expect("merge");
    let cart = std::fs::read_to_string(project.join("cart")).expect("read");
    assert_eq!(cart, "items, by hand\n");
    assert!(!project.join("log").exists());
    let log = git(&project, &["log", "--format=%s"]);
    let by_hand = log.lines().filter(|line| *line == "Changes made by hand");
    assert_eq!(by_hand.count(), 2, "{log}");
}

#[test]
fn whoever_corrects_something_has_what_the_user_changed_by_hand() {
    let folder = tempfile::tempdir().expect("folder");
    let (mut world, project) = real_world(folder.path());
    let plan = world.propose(vec![branch("pr-1", false, vec![writes("api", None)])]);
    let plan = plan.expect("propose");
    world.approve(plan);
    world.writes_file("pr-1-api", "cart", "items\n");
    world.finish("pr-1-api", "Items", None).expect("finish");
    let branch = world.core.plan(plan).expect("plan").branches[0].clone();
    let first = branch.steps[0].commit().expect("a commit").to_owned();
    let place = branch.place.expect("a folder").folder;

    std::fs::write(place.join("cart"), "items\nby hand\n").expect("write");
    let comments = vec![super::comments::comment("api", "Add the total")];
    world.comments(plan, comments).expect("comments");
    let cart = world.folder_of("pr-1-api").join("cart");
    assert_eq!(
        std::fs::read_to_string(&cart).expect("read"),
        "items\nby hand\n"
    );
    std::fs::write(&cart, "items\nby hand\ntotal\n").expect("write");
    world.finish("pr-1-api", "Total", None).expect("finish");

    let branch = world.core.plan(plan).expect("plan").branches[0].clone();
    let second = branch.steps[0].commit().expect("a commit").to_owned();
    let blamed = git(&place, &["blame", "-s", "--abbrev=40", "cart"]);
    let commits = blamed.lines().filter_map(|line| line.split(' ').next());
    let commits = commits.map(|it| it.trim_start_matches('^'));
    let commits = commits.collect::<Vec<_>>();
    assert_eq!((commits[0], commits[2]), (&*first, &*second));
    let known = commits.iter().enumerate();
    let known = known.map(|(line, commit)| agent_hub_client::Blamed {
        lines: line as u32..line as u32 + 1,
        commit: (*commit).to_owned(),
    });
    let known = known.collect::<Vec<_>>();
    // The line of the user has no author among the agents, so the nearest one is asked.
    let reasons = [0, 1, 2].map(|line: u32| {
        let author = branch.author_of(&(line..line + 1), &known);
        author.expect("somebody").reason
    });
    use agent_hub_client::AuthorReason::*;
    assert_eq!(reasons, [WroteTheLines, ChangedTheFile, WroteTheLines]);
    world.merge(plan, "pr-1").expect("merge");
    assert_eq!(git(&project, &["status", "--porcelain"]), "");
}
