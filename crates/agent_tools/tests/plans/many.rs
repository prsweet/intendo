//! Twelve branches at once.

use std::fs;
use std::os::unix::fs::symlink;
use std::time::{Duration, Instant};

use agent_hub_client::{Budget, SetBudget, WatchProject};

use crate::orders::{branch, finish, plan, write};
use crate::stand_in;
use crate::world::World;

#[test]
#[ignore = "needs hc"]
fn a_running_manager_and_the_editor_see_an_install_upgrade_and_removal() {
    let mut world = World::new();
    let manager = world.start_manager();
    let list = |world: &mut World| {
        let previous = world.answers("project-manager", "call list_agents").len();
        world.say(&manager, "> call list_agents");
        world.wait("the manager lists the programs", |world| {
            world
                .answers("project-manager", "call list_agents")
                .into_iter()
                .nth(previous)
        })
    };
    // Mask anything installed outside this test with an alias of an earlier CLI.
    let alias = world.core.root.join("bin/codex");
    fs::remove_file(&alias).unwrap();
    symlink("claude", &alias).unwrap();
    assert!(!list(&mut world).contains("- codex"));
    let installed = if cfg!(target_os = "macos") {
        world.core.folder("new-bin").join("codex")
    } else {
        alias.clone()
    };
    for model in ["first", "second"] {
        let script = r#"#!/bin/sh
for request in 1 2 3 4; do IFS= read -r line || exit 1; done
echo MODEL >> "$HOME/asked"
echo '{"id":2,"result":{"data":[{"id":"MODEL","displayName":"MODEL"}]}}'
echo '{"id":3}'
"#;
        let next = stand_in::put(&world.core, "replacement", &script.replace("MODEL", model));
        fs::rename(next, &installed).unwrap();
        assert!(list(&mut world).contains("- codex"));
        #[cfg(target_os = "macos")]
        assert_eq!(
            fs::read_to_string(world.core.root.join("logins")).unwrap(),
            "login\n"
        );
        world.wait("the editor has the new model", |world| {
            let cli = world.state.clis.iter().find(|cli| cli.id == "codex")?;
            cli.models
                .as_ref()?
                .iter()
                .find(|item| item.id == model)
                .map(|_| ())
        });
        assert!(list(&mut world).contains(model));
        let state = world
            .call(WatchProject {
                directory: Some(world.project.clone()),
            })
            .unwrap();
        assert!(state.clis.iter().any(|cli| cli.id == "codex"));
    }
    fs::remove_file(&installed).unwrap();
    if installed == alias {
        symlink("claude", &alias).unwrap();
    }
    assert!(!list(&mut world).contains("- codex"));
    world.wait("the editor drops the program", |world| {
        (!world.state.clis.iter().any(|cli| cli.id == "codex")).then_some(())
    });
    assert_eq!(
        fs::read_to_string(world.core.root.join("asked")).unwrap(),
        "first\nsecond\n"
    );
}

#[test]
#[ignore = "needs hc"]
fn the_hub_answers_while_twelve_branches_work() {
    let mut world = World::new();
    let flag = world.flag("go");
    let branches = (1..=12)
        .map(|number| {
            let step = write(
                "a",
                "Add a file",
                &[
                    format!("write {number}.txt: {number}"),
                    format!("wait for {}", flag.display()),
                    finish("done"),
                ],
            );
            branch(&format!("b{number}"), &[step])
        })
        .collect::<Vec<_>>();
    let proposed = world.propose(plan(&branches));
    let at_first = proposed.budget;
    assert!(at_first.at_once < 12, "{at_first:?}");
    let approved = Instant::now();
    world.approve(&proposed);
    let expected = at_first.at_once as usize;
    world.wait("as many are at it as may be", |world| {
        (world.told("writer").len() == expected).then_some(())
    });
    let budget = Budget {
        at_once: 12,
        ..at_first
    };
    let plan = proposed.id;
    world
        .call(SetBudget {
            plan,
            before: at_first,
            budget,
        })
        .expect("allow twelve");

    let mut slowest = Duration::ZERO;
    world.wait("all twelve are at it", |world| {
        let asked = Instant::now();
        let call = WatchProject {
            directory: Some(world.project.clone()),
        };
        world.call(call).expect("ask for the project");
        slowest = slowest.max(asked.elapsed());
        (world.told("writer").len() == 12).then_some(())
    });
    println!(
        "twelve agents were at work {:?} after the approval; the slowest answer took {slowest:?}",
        approved.elapsed()
    );
    assert!(slowest < Duration::from_secs(2), "{slowest:?}");

    world.release("go");
    for number in 1..=12 {
        world.wait_ready(&format!("b{number}"));
    }
}
