//! What an agent may not do is refused with words that help, and the limits hold.

use std::time::{Duration, Instant};

use agent_hub_client::{AgentProgram, ClientKind, DecidePlan, Decision, HubClient, StartAgent};
use futures::executor::block_on;
use serde_json::json;

use crate::orders::{branch, finish, led_branch, plan, plan_branch, write, write_file};
use crate::world::World;

#[test]
#[ignore = "needs hc"]
fn an_employee_can_neither_start_others_nor_decide_about_the_plan() {
    let mut world = World::new();
    let flag = world.flag("go");
    let step = write(
        "a",
        "Add a",
        &[format!("wait for {}", flag.display()), finish("done")],
    );
    let proposed = world.propose(plan(&[branch("b", &[step])]));
    world.approve(&proposed);
    let terminal = world.works_on("b", "a");
    // What its tools would never send, sent all the same.
    let (hub, _events) = HubClient::connect(
        &world.core.hub().socket(),
        &ClientKind::AgentTools { terminal },
    )
    .expect("connect as the employee");

    let started = block_on(hub.call(StartAgent {
        program: AgentProgram::Cli {
            id: "claude".into(),
            model: None,
            effort: None,
        },
        ..StartAgent::default()
    }));
    let words = format!("{:#}", started.expect_err("employees start nobody"));
    assert!(
        words.contains("employee") || words.contains("finish"),
        "{words}"
    );
    let decided = block_on(hub.call(DecidePlan {
        id: proposed.id,
        decision: Decision::Cancel,
    }));
    let words = format!("{:#}", decided.expect_err("only the user decides"));
    assert!(words.contains("user"), "{words}");
    world.release("go");
    world.wait_ready("b");
}

#[test]
#[ignore = "needs hc"]
fn a_branch_manager_keeps_to_its_own_steps_and_to_twenty_of_them() {
    let mut world = World::new();
    let many = (1..=21)
        .map(|number| write_file(&format!("s{number}"), "Add", "a.txt", "a"))
        .collect::<Vec<_>>();
    let other = json!({ "what": "other", "note": "again" });
    let led = led_branch(
        "led",
        &[format!("call send_back {other}"), plan_branch(&many)],
    );
    let elsewhere = branch("elsewhere", &[write_file("other", "Add", "b.txt", "b")]);
    let proposed = world.propose(plan(&[led, elsewhere]));
    world.approve(&proposed);

    let answers = world.wait("both are refused", |world| {
        let mut answers = world.answers("branch-manager", "call send_back");
        answers.extend(world.answers("branch-manager", "call plan_branch"));
        (answers.len() == 2).then_some(answers)
    });
    assert!(
        answers[0].contains("there is no step \"other\""),
        "{answers:?}"
    );
    assert!(answers[1].contains("20"), "{answers:?}");
}

#[test]
#[ignore = "needs hc"]
fn no_more_employees_work_at_once_than_the_branch_allows() {
    let mut world = World::new();
    let steps = ["one", "two", "three"].map(|name| {
        let flag = world.flag(name);
        let orders = [format!("wait for {}", flag.display()), finish(name)];
        write(name, name, &orders)
    });
    let mut narrow = branch("b", &steps);
    narrow["employees_at_once"] = json!(1);
    let proposed = world.propose(plan(&[narrow]));
    world.approve(&proposed);

    for (number, name) in ["one", "two", "three"].into_iter().enumerate() {
        world.wait("the next one begins", |world| {
            (world.told("writer").len() == number + 1).then_some(())
        });
        // Long enough for a second one to begin, if the hub let it.
        let end = Instant::now() + Duration::from_millis(500);
        world.wait("nobody else begins", |world| {
            assert_eq!(world.told("writer").len(), number + 1);
            (Instant::now() >= end).then_some(())
        });
        world.release(name);
    }
    world.wait_ready("b");
}
