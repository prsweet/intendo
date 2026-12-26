//! Twelve branches at once.

use std::time::{Duration, Instant};

use agent_hub_client::WatchProject;

use crate::orders::{branch, finish, plan, write};
use crate::world::World;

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
    let approved = Instant::now();
    world.approve(&proposed);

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
