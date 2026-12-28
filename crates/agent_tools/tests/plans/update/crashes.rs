use std::io::{BufRead as _, BufReader, ErrorKind, Write as _};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::time::Duration;

use agent_hub_client::{BranchDecision, BranchState, Plan, PlanState};

use super::{back::add, owners, solo};
use crate::orders::{branch, plan, write_file};
use crate::stand_in::{journal, put};
use crate::world::World;

fn proposal(world: &mut World) -> Plan {
    world.propose(plan(&[branch(
        "sign",
        &[write_file("label", "Label", "label", "open")],
    )]))
}

// Both git operations run on after their parent dies. Hold the real checkout or
// merge inside git until we know that the test's child has exited.
fn hold_git(world: &World) -> UnixListener {
    let socket = world.flag("inside-git");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let script = format!(
        r#"#!/usr/bin/env python3
import os, socket, sys
path = "{}"
if os.path.exists(path):
    with socket.socket(socket.AF_UNIX) as gate:
        gate.settimeout(60)
        gate.connect(path)
        gate.sendall(os.fsencode(os.getcwd()) + b'\n')
        if gate.recv(1) != b'1':
            sys.exit(1)
if sys.argv[1:]:
    sys.stdout.buffer.write(sys.stdin.buffer.read())
"#,
        socket.display()
    );
    put(&world.core, "hold-git", &script);
    listener
}

fn crash_inside_git(world: &mut World, listener: UnixListener) -> PathBuf {
    let mut gate = world.wait("git reaches the hold", |_| match listener.accept() {
        Ok((stream, _)) => Some(stream),
        Err(error) if error.kind() == ErrorKind::WouldBlock => None,
        Err(error) => panic!("waiting for git: {error}"),
    });
    gate.set_nonblocking(false).unwrap();
    gate.set_read_timeout(Some(Duration::from_secs(60)))
        .unwrap();
    let mut folder = String::new();
    BufReader::new(&gate).read_line(&mut folder).unwrap();
    assert!(!folder.trim().is_empty());
    std::fs::remove_file(world.flag("inside-git")).unwrap();
    world.kill_hub();
    gate.write_all(b"1").unwrap();
    world.start_hub();
    PathBuf::from(folder.trim())
}

fn check_merge(world: &mut World) {
    world.wait_branch("sign", "merged", |state| {
        matches!(state, BranchState::Merged { .. })
    });
    assert_eq!(world.state.plans.len(), 1);
    assert_eq!(world.state.plans[0].state, PlanState::Done);
    assert_eq!(world.commits(), ["Begin", "Label"]);
    assert_eq!(world.git(&["rev-list", "--count", "--merges", "main"]), "1");
    assert_eq!(world.file("label").as_deref(), Some("open\n"));
    assert_eq!(world.answers("writer", "write label:"), [""]);
    world.assert_cleaned_up();
    assert!(owners(world).is_empty());
}

#[test]
#[ignore = "needs hc"]
fn a_checkout_in_progress_is_recovered_in_the_same_folder() {
    let mut world = World::new();
    let proposed = proposal(&mut world);
    let gate = hold_git(&world);
    // Intendo disables checkout hooks in its own folders. A smudge filter
    // sees the file while git is still populating the new folder.
    world.git(&[
        "config",
        "filter.hold.smudge",
        &format!("{} smudge", world.flag("bin/hold-git").display()),
    ]);
    world.git(&["config", "filter.hold.clean", "cat"]);
    world.git(&["config", "filter.hold.required", "true"]);
    std::fs::write(
        world.project.join(".git/info/attributes"),
        "README.md filter=hold\n",
    )
    .unwrap();
    world.approve(&proposed);
    let checkout = crash_inside_git(&mut world, gate);
    world.wait_ready("sign");
    let place = world.state.plans[0].branches[0].place.as_ref().unwrap();
    assert_eq!(place.git_branch, "intendo/sign");
    assert_eq!(place.folder.canonicalize().unwrap(), checkout);
    assert_eq!(
        std::fs::read_to_string(place.folder.join("README.md")).unwrap(),
        "A shop\n"
    );
    assert_eq!(owners(&world).len(), 1);
    world.merge(&proposed, "sign");
    check_merge(&mut world);
}

#[test]
#[ignore = "needs hc"]
fn git_finishes_one_merge_and_the_restarted_editor_shows_it() {
    let mut world = World::new();
    let proposed = proposal(&mut world);
    world.approve(&proposed);
    world.wait_ready("sign");
    let gate = hold_git(&world);
    std::fs::rename(
        world.flag("bin/hold-git"),
        world.project.join(".git/hooks/pre-merge-commit"),
    )
    .unwrap();
    world.decide_branch(&proposed, "sign", BranchDecision::Merge);
    let merging_in = crash_inside_git(&mut world, gate);
    assert_eq!(merging_in, world.project.canonicalize().unwrap());
    check_merge(&mut world);
}

#[test]
#[ignore = "needs hc"]
fn approval_is_remembered_and_starts_only_one_writer() {
    let mut world = World::new();
    let proposed = proposal(&mut world);
    world.approve(&proposed);
    world.kill_hub();
    world.start_hub();
    world.wait_ready("sign");
    assert_eq!(world.state.plans[0].id, proposed.id);
    assert_eq!(world.told("writer").len(), 1);
    world.merge(&proposed, "sign");
    check_merge(&mut world);
}

// These are the observable boundaries. Neither kill is inside SQLite's savepoint.
#[test]
#[ignore = "needs hc"]
fn a_point_waiting_in_the_chat_is_absent_until_the_call_is_sent() {
    let mut world = World::new();
    let asker = solo(&mut world);
    let order = r#"call open_points {"add":"Open on Sundays?"}"#;
    world.say(
        &asker,
        &format!("> wait for {}\n> {order}", world.flag("send").display()),
    );
    world.wait("the chat has the order", |world| {
        journal(&world.core, &asker)
            .iter()
            .any(|entry| {
                entry["told"]
                    .as_str()
                    .is_some_and(|text| text.contains(order))
            })
            .then_some(())
    });
    world.kill_hub();
    world.start_hub();
    assert!(world.state.points.is_empty());
    world.wait("the chat has reconnected", |world| {
        world.state.agent(&asker)?.has_tools.then_some(())
    });
    world.release("send");
    world.wait("the point appears", |world| {
        (!world.state.points.is_empty()).then_some(())
    });
    assert_eq!(world.state.points.len(), 1);
    assert_eq!(world.state.points[0].text, "Open on Sundays?");
}

#[test]
#[ignore = "needs hc"]
fn a_point_acknowledged_just_before_the_crash_returns_once_with_its_date() {
    let mut world = World::new();
    let point = add(&world, "Open on Sundays?");
    world.kill_hub();
    world.start_hub();
    assert_eq!(world.state.points, [point]);
}
