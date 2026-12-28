use agent_hub_client::{BranchState, OpenPoint, OpenPoints, ProjectRecap, UserPoints, WaitsFor};
use serde_json::json;

use super::{answered, owners, run, six, solo};
use crate::mcp_client::McpClient;
use crate::orders::{branch, plan, write_file};
use crate::world::{Version, World};

pub(super) fn add(world: &World, text: &str) -> OpenPoint {
    let points = world
        .call(UserPoints {
            directory: world.project.clone(),
            action: OpenPoints::Add {
                text: text.into(),
                waits_for: WaitsFor::User,
            },
        })
        .expect("save the question");
    assert_eq!(points.len(), 1);
    points.into_iter().next().unwrap()
}

#[test]
#[ignore = "needs hc and INTENDO_VERSION_SIX"]
fn the_archive_points_and_branch_dates_survive_a_return_to_six() {
    let Some(old) = six() else { return };
    let mut world = World::installed(Version::Current);
    let proposed = world.propose(plan(&[branch(
        "sign",
        &[write_file("label", "Label", "label", "open")],
    )]));
    world.approve(&proposed);
    world.wait_ready("sign");
    let manager = world.state.project_manager().unwrap().address.clone();
    let more = branch("hours", &[write_file("hours", "Hours", "hours", "nine")]);
    let change = json!({"plan":proposed.id,"why":"Add the opening hours","branches":[more]});
    run(&mut world, &manager, &format!("call change_plan {change}"));
    let changed = world.wait_plan("a numbered change", |plan| {
        (plan.change.as_ref()?.number > 0).then(|| plan.clone())
    });
    world.approve(&changed);
    world.wait_ready("hours");
    let points = [
        add(&world, "Open on Sundays?"),
        add(&world, "Close on holidays?"),
    ];

    let mut requests = Vec::new();
    {
        let mut chat = McpClient::start(world.core.program(&world.project));
        for id in 1..=201 {
            let text = format!("Receipt {id}.");
            let reply = json!({"id":id,"text":text});
            let ask = json!({"agent":"checker","task":format!("Send receipt {id}.\n> call reply {reply}")});
            let (answer, failed) = chat.call_tool("ask_agent", ask);
            assert!(!failed && answer.contains(&text), "request {id}: {answer}");
            requests.push(answered(&mut world, id));
        }
    }

    // A full rollback closes the newer clients too. Any one left running would
    // ask version 6 to exit on its first connection.
    for agent in &world.state.agents {
        world
            .core
            .rpc_call("terminal.kill", json!({"terminal":agent.address}));
    }
    world.wait("the newer clients have closed", |world| {
        world.state.agents.is_empty().then_some(())
    });
    let before = world.state.plans[0].clone();
    let ownership = owners(&world);
    assert_eq!(ownership.len(), 2);
    for branch in &before.branches {
        assert!(branch.revision > 0 && branch.waiting_since_ms.is_some());
    }

    world.install(Version::Six(&old));
    let missing = requests
        .iter()
        .filter(|request| !world.state.requests.contains(request))
        .map(|request| request.id.0)
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        eprintln!("Version 6 did not show these answers intact: {missing:?}");
    }
    let shown = world.state.plans.iter().find(|plan| plan.id == before.id);
    let visible = shown.is_some_and(|plan| {
        plan.title == before.title
            && plan.branches.len() == before.branches.len()
            && before.branches.iter().all(|branch| {
                plan.branch(&branch.id).is_some_and(|old| {
                    matches!(old.state, BranchState::Ready { .. }) && old.place == branch.place
                })
            })
    });
    if !visible {
        eprintln!(
            "In version 6 the user cannot see both ready branches of {:?} with their folders. Version 6 shows {shown:?}\n{}",
            before.title,
            world.report()
        );
    }
    let asker = solo(&mut world);
    let reply = json!({"id":202,"text":"Receipt 202."});
    let ask = json!({"agent":"checker","task":format!("One more.\n> call reply {reply}")});
    let answer = run(&mut world, &asker, &format!("call ask_agent {ask}"));
    assert!(answer.contains("Receipt 202."), "{answer}");
    requests.push(answered(&mut world, 202));

    world.install(Version::Current);
    assert_eq!(world.state.points, points);
    assert_eq!(world.state.plans, [before]);
    assert_eq!(owners(&world), ownership);
    assert_eq!(world.state.requests, requests[2..]);

    // Only the last 200 are in the editor snapshot. Check the others by
    // number and bracket their exact finish times with the strict recap cutoff.
    let mut chat = McpClient::start(world.core.program(&world.project));
    for request in &requests[..2] {
        let id = format!("answer-{}", request.id);
        let (answer, failed) = chat.call_tool("history", json!({"id":id}));
        assert!(
            !failed && answer.contains(&request.report()),
            "{id}: {answer}"
        );
        let finished = request.finished_ms.unwrap();
        for since_ms in [finished - 1, finished] {
            let recap = world
                .call(ProjectRecap {
                    directory: world.project.clone(),
                    since_ms,
                })
                .unwrap();
            let expected = requests
                .iter()
                .filter(|request| request.finished_ms.unwrap() > since_ms)
                .count();
            assert_eq!(recap.answers, expected as u64, "{id} at {since_ms}");
        }
    }
    assert!(visible, "the user lost sight of the plan in version 6");
    assert!(
        missing.is_empty(),
        "answers missing or changed in version 6: {missing:?}"
    );
}
