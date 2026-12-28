//! Things that happen at the same moment, and hubs that are replaced.

use crate::store::Store;
use agent_hub_client::{Ask, Seat, Tell, WriteToManager};
use sqlez::connection::Connection;

use super::*;

#[test]
fn a_restart_preserves_unreadable_rows_when_new_work_is_saved() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("plans.db");
    drop(Store::open(&path).unwrap());
    let database = Connection::open_file(&path.to_string_lossy());
    let insert = "INSERT INTO plans VALUES (7, 'old plan');
                  INSERT INTO requests (id,record) VALUES (11, 'old request');
                  INSERT INTO messages VALUES (13, 'old message');";
    database.exec(insert).unwrap()().unwrap();

    let mut store = Store::open(&path).unwrap();
    let mut world = World::new();
    let mut core = Core::new(store.load().unwrap());
    core.files = std::mem::take(&mut world.core.files);
    core.clis = std::mem::take(&mut world.core.clis);
    core.tools_connected(USER_AGENT, world.now_ms);
    core.tools_connected("t2", world.now_ms);
    core.herdr_connected(
        vec![record(ROOT, USER_AGENT, "idle"), record(ROOT, "t2", "idle")],
        world.now_ms,
    );
    let caller = Caller::Agent(USER_AGENT.into());
    let proposal = ProposePlan {
        title: "Next".into(),
        asked: String::new(),
        why_team: String::new(),
        branches: vec![branch("pr-1", false, vec![writes("code", None)])],
    };
    let plan = core.propose(&caller, proposal, world.now_ms).unwrap();
    let request = core
        .ask(
            &caller,
            Ask {
                agent: "t2".into(),
                task: "Read it".into(),
            },
            world.now_ms,
        )
        .unwrap();
    let message = core
        .write_to_manager(
            WriteToManager {
                directory: ROOT.into(),
                with: Seat::ProjectManager,
                text: "Hello".into(),
                id: "first".into(),
            },
            world.now_ms,
        )
        .unwrap();
    store.persist(&core.take_effects(world.now_ms)).unwrap();
    assert_eq!((plan.id.0, request.id.0, message.id.0), (8, 12, 14));
    let saved = store.load().unwrap();
    assert_eq!(
        (saved.last_plan, saved.last_request, saved.last_message),
        (8, 12, 14)
    );
    let read = "SELECT record FROM plans WHERE id = 7
                UNION ALL SELECT record FROM requests WHERE id = 11
                UNION ALL SELECT record FROM messages WHERE id = 13";
    let original = database.select::<String>(read).unwrap()().unwrap();
    assert_eq!(original, ["old plan", "old request", "old message"]);
}

#[test]
fn a_running_plan_needs_the_hub_while_herdr_is_gone() {
    let mut world = World::new();
    let plan = world
        .propose(vec![branch("pr-1", false, vec![writes("api", None)])])
        .unwrap();
    world.approve(plan);
    assert_eq!(world.step_state(plan, "pr-1", "api"), StepState::Working);
    assert!(world.core.is_all_saved());
    world.core.herdr_disconnected();
    assert!(world.core.is_needed());
}

#[test]
fn a_hub_replaced_during_any_job_does_it_again() {
    let jobs: [(&str, fn(&Job) -> bool); 8] = [
        ("start of the branch", |job| {
            matches!(job, Job::StartBranch { .. })
        }),
        ("start of a step", |job| {
            matches!(job, Job::StartStep { .. })
        }),
        ("commit", |job| matches!(job, Job::Commit { .. })),
        ("bringing in", |job| matches!(job, Job::BringIn { .. })),
        ("check", |job| matches!(job, Job::Check { .. })),
        ("accept", |job| matches!(job, Job::Accept { .. })),
        ("trial", |job| matches!(job, Job::TryMerge { .. })),
        ("merge", |job| matches!(job, Job::Merge { .. })),
    ];
    for (name, holds) in jobs {
        let mut world = World::new();
        let plan = world
            .propose(vec![branch(
                "pr-1",
                false,
                vec![writes("api", Some("true"))],
            )])
            .expect("propose");
        world.holds = holds;
        world.approve(plan);
        if world.held.is_empty() {
            world.finish("pr-1-api", "done", None).expect("finish");
        }
        if world.held.is_empty() {
            world
                .decide_branch(plan, "pr-1", BranchDecision::Merge)
                .expect("merge");
        }
        assert_eq!(world.held.len(), 1, "{name}");

        world.replace_hub();
        if world.step_state(plan, "pr-1", "api") == StepState::Working {
            world.finish("pr-1-api", "done", None).expect(name);
        }
        if !matches!(world.state(plan, "pr-1"), BranchState::Merged { .. }) {
            world.merge(plan, "pr-1").expect(name);
        }
        assert!(
            matches!(world.state(plan, "pr-1"), BranchState::Merged { .. }),
            "{name}"
        );
    }
}

#[test]
fn two_branches_that_finish_in_the_same_moment_are_both_ready() {
    let mut world = World::new();
    let plan = world
        .propose(vec![
            branch("pr-1", false, vec![writes("api", Some("true"))]),
            branch("pr-2", false, vec![writes("docs", Some("true"))]),
        ])
        .expect("propose");
    world.approve(plan);
    for name in ["pr-1-api", "pr-2-docs"] {
        let finish = Finish {
            screen: None,
            answer: "done".into(),
            verdict: None,
        };
        let caller = Caller::Agent(world.address_of(name));
        world
            .core
            .finish(&caller, finish, None, world.now_ms)
            .expect("finish");
    }
    world.settle();
    for id in ["pr-1", "pr-2"] {
        assert!(matches!(world.state(plan, id), BranchState::Ready { .. }));
    }
}

#[test]
fn a_step_that_is_changed_while_its_check_runs_starts_again() {
    let mut world = World::new();
    let plan = world
        .propose(vec![branch(
            "pr-1",
            true,
            vec![writes("api", Some("sleep"))],
        )])
        .expect("propose");
    world.approve(plan);
    world.holds = |job| matches!(job, Job::Check { .. });
    world.finish("pr-1-api", "done", None).expect("finish");
    let mut other = writes("api", Some("true"));
    other.task = "Something else".into();
    let manager = Caller::Agent(world.address_of("pr-1"));
    let change = ChangeBranch {
        steps: vec![other],
        why: "The task was wrong".into(),
    };
    world
        .core
        .change_branch(&manager, change, world.now_ms)
        .expect("change");
    world.settle();
    assert_eq!(world.stopped, world.held);
    // The old check says it passed all the same.
    world.core.done(
        world.held[0],
        Ok(Done::Passed { tree: "old".into() }),
        world.now_ms,
    );
    world.settle();
    assert_eq!(world.step_state(plan, "pr-1", "api"), StepState::Working);
    assert!(world.message_of("pr-1-api").contains("Something else"));
}

#[test]
fn nothing_is_typed_to_a_writer_while_its_folder_is_checked() {
    let mut world = World::new();
    let plan = world
        .propose(vec![branch(
            "pr-1",
            true,
            vec![writes("api", Some("true"))],
        )])
        .expect("propose");
    world.approve(plan);
    world.holds = |job| matches!(job, Job::Check { .. });
    world.finish("pr-1-api", "done", None).expect("finish");
    let manager = Caller::Agent(world.address_of("pr-1"));
    let tell = Tell {
        to: "api".into(),
        message: "Also rename it".into(),
    };
    world.core.tell(&manager, tell, world.now_ms).expect("tell");
    world.settle();
    let writer = world.address_of("pr-1-api");
    assert!(!world.typed_to(&writer).contains("Also rename it"));
    world.core.done(
        world.held[0],
        Ok(Done::Passed { tree: "old".into() }),
        world.now_ms,
    );
    world.settle();
    assert!(world.typed_to(&writer).contains("Also rename it"));
}

#[test]
fn an_agent_that_is_lost_is_started_again_in_the_same_folder() {
    let mut world = World::new();
    let plan = world
        .propose(vec![branch("pr-1", false, vec![writes("api", None)])])
        .expect("propose");
    world.approve(plan);
    let lost = world.address_of("pr-1-api");
    world.core.terminal_ended(&lost, End::Lost, world.now_ms);
    world.settle();
    assert_eq!(world.started(), ["pr-1-api", "pr-1-api"]);
    assert_eq!(world.launches[0].1.directory, world.launches[1].1.directory);
    assert_eq!(world.step_state(plan, "pr-1", "api"), StepState::Working);
}

#[test]
fn an_agent_that_ends_while_its_folder_is_made_is_not_missed() {
    let mut world = World::new();
    world.holds = |job| matches!(job, Job::StartStep { .. });
    let plan = world
        .propose(vec![branch("pr-1", true, vec![writes("api", None)])])
        .expect("propose");
    world.approve(plan);
    let manager = world.address_of("pr-1");
    world
        .core
        .terminal_ended(&manager, End::Finished, world.now_ms);
    world.settle();
    assert!(matches!(
        world.state(plan, "pr-1"),
        BranchState::Failed { .. }
    ));
    let place = agent_worktrees::StepPlace {
        folder: "/late".into(),
        git_branch: "late".into(),
    };
    let done = Done::StepStarted {
        place,
        conflicts: vec![],
    };
    world.core.done(world.held[0], Ok(done), world.now_ms);
    world.settle();
    assert_eq!(
        world.started(),
        ["pr-1"],
        "nobody starts in a failed branch"
    );
}

#[test]
fn a_plan_that_is_cancelled_while_everything_starts_leaves_nothing() {
    let holds: [fn(&Job) -> bool; 2] = [
        |job| matches!(job, Job::StartBranch { .. }),
        |job| matches!(job, Job::StartStep { .. }),
    ];
    for holds in holds {
        let mut world = World::new();
        world.holds = holds;
        let plan = world
            .propose(vec![branch("pr-1", false, vec![writes("api", None)])])
            .expect("propose");
        world.approve(plan);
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
        let held = world.jobs.last().cloned().expect("a job");
        world.holds = |_| false;
        let done = world.do_job(&held);
        world.core.done(world.held[0], done, world.now_ms);
        world.settle();
        assert_eq!(world.started(), Vec::<String>::new());
        let removed = world.jobs.iter();
        let removed = removed.filter(|job| matches!(job, Job::RemoveBranch { .. }));
        assert_eq!(removed.count(), 1);
    }
}

impl World {
    pub(super) fn finish_with_screen(&mut self, name: &str) {
        let caller = Caller::Agent(self.address_of(name));
        let (_, step, who) = self.core.screen_for(&caller).unwrap();
        let finish = Finish {
            answer: "Ready".into(),
            verdict: None,
            screen: None,
        };
        let screen = agent_hub_client::BranchScreen {
            step,
            who: Some(who),
            commit: None,
            done_ms: self.now_ms,
            file: "screen.json".into(),
            changes: Default::default(),
            joined: false,
        };
        self.core
            .finish(&caller, finish, Some(screen), self.now_ms)
            .unwrap();
        self.settle();
    }
}

#[test]
fn a_screen_survives_a_restart_but_is_out_of_date_when_other_work_comes_in() {
    let mut world = World::new();
    let id = world
        .propose(vec![branch(
            "pr-1",
            false,
            vec![writes("api", Some("true"))],
        )])
        .unwrap();
    world.approve(id);
    world.holds = |job| matches!(job, Job::Check { .. });
    world.finish_with_screen("pr-1-api");
    let saved = &world.core.plans[&id];
    assert_eq!(saved.screens().count(), 1);
    let branch = &saved.plan.branches[0];
    let start = world
        .core
        .start_of(saved, &branch.id, &branch.steps[0].draft.id)
        .unwrap();
    let writer = world.address_of("pr-1-api");
    world
        .core
        .terminal_ended(&writer, End::Finished, world.now_ms);
    world.moves = 1;
    world.replace_hub();
    let branch = &world.core.plans[&id].plan.branches[0];
    let attempt = &branch.steps[0].attempts[0];
    assert_eq!(attempt.start, Some(start.0));
    let screen = &branch.screens[0];
    assert_eq!(screen.file, std::path::Path::new("screen.json"));
    assert_eq!(screen.commit, attempt.commit);
    assert_eq!(screen.done_ms, attempt.done_ms);
    assert!(screen.joined);
    assert!(screen.changes.is_empty());
}
