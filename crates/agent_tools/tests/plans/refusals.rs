//! What an agent may not do is refused with words that help, and the limits hold.

use std::time::{Duration, Instant};

use agent_hub_client::{
    AgentProgram, ClientKind, DecidePlan, Decision, HubClient, MyWork, StartAgent,
};
use futures::executor::block_on;
use serde_json::json;

use crate::orders::{branch, finish, led_branch, plan, plan_branch, write, write_file};
use crate::stand_in;
use crate::world::World;

#[test]
#[ignore = "needs hc"]
fn the_manager_hears_of_missing_git_before_it_plans_and_cannot_propose_until_it_works() {
    let mut world = World::new();
    let manager = world.start_manager();
    let (hub, _events) = HubClient::connect(
        &world.core.hub().socket(),
        &ClientKind::AgentTools {
            terminal: manager.clone(),
        },
    )
    .unwrap();
    let work = || block_on(hub.call(MyWork {})).unwrap().text;
    let ready = work();
    let git = stand_in::put(&world.core, "git", "#!/bin/sh\nexit 1\n");
    assert!(work().contains("Git could not start"));
    stand_in::put(&world.core, "git", "#!/bin/sh\necho 'git version 2.37.0'\n");
    assert!(work().contains("2.38"));
    std::fs::remove_file(git).unwrap();
    assert_eq!(work(), ready);

    world.git(&["config", "user.useConfigOnly", "true"]);
    world.git(&["config", "--unset", "user.email"]);
    let advice = work();
    let missing = advice.strip_prefix(&ready).unwrap().trim();
    assert!(missing.contains("git config user.email"), "{advice}");
    assert_eq!(missing.lines().count(), 1);
    let proposal = plan(&[branch("b", &[write_file("a", "Add a", "a.txt", "a")])]);
    world.say(&manager, &format!("> call propose_plan {proposal}"));
    let refusal = world.wait("the proposal is refused", |world| {
        world.answers("project-manager", "call propose_plan").pop()
    });
    assert!(refusal.contains(missing), "{refusal}");
    assert!(world.state.plans.is_empty());
    world.git(&["config", "user.email", "test@example.com"]);
    world.say(&manager, &format!("> call propose_plan {proposal}"));
    world.wait("the proposal is accepted", |world| {
        world.state.plans.first().map(|_| ())
    });
}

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
        about: agent_hub_client::Proposed::Plan,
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
