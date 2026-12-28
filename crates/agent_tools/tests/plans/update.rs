//! Replace only the executable in this world's folder. The CLIs and their pipes stay open.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use agent_hub_client::{
    AgentChoice, AgentProgram, AgentStatus, Need, Outcome, Request, StartAgent,
};
use serde_json::{Value, json};

use crate::orders::{branch, finish, plan, write, write_file};
use crate::stand_in::journal;
use crate::world::{Version, World};

mod back;
mod crashes;

fn six() -> Option<PathBuf> {
    let Some(file) = std::env::var_os("INTENDO_VERSION_SIX").filter(|path| !path.is_empty()) else {
        eprintln!(
            "Left out the switch between versions. Set INTENDO_VERSION_SIX to the old intendo-agents executable."
        );
        return None;
    };
    Some(file.into())
}

fn solo(world: &mut World) -> String {
    let started = world
        .call(StartAgent {
            directory: Some(world.project.clone()),
            program: AgentProgram::Agent(AgentChoice::saved("looker")),
            ..Default::default()
        })
        .expect("start the asking chat");
    world.wait("the chat and its tools are ready", |world| {
        let agent = world.state.agent(&started.address)?;
        (agent.has_tools && agent.status == AgentStatus::Idle).then_some(())
    });
    started.address
}

fn run(world: &mut World, address: &str, order: &str) -> String {
    let before = journal(&world.core, address).len();
    world.say(address, &format!("> {order}"));
    world.wait(order, |world| {
        let entries = journal(&world.core, address);
        let entry = entries
            .iter()
            .skip(before)
            .find(|entry| entry["did"] == order)?;
        assert_eq!(entry["failed"], false, "{entry}");
        Some(entry["answer"].as_str().unwrap().to_owned())
    })
}

fn task(id: u64, agent: &str, wait: &std::path::Path) -> Value {
    let reply = json!({"id": id, "text":format!("Parcel {id} arrived.")});
    json!({"agent":agent, "task":format!("Track parcel {id}.\n> wait for {}\n> call reply {reply}", wait.display())})
}

fn answered(world: &mut World, id: u64) -> Request {
    world.wait(&format!("answer to request {id}"), |world| {
        let request = world
            .state
            .requests
            .iter()
            .find(|request| request.id.0 == id)?;
        if request.outcome.is_open() {
            return None;
        }
        assert!(
            matches!(request.outcome, Outcome::Answered { .. }),
            "{request:?}"
        );
        assert!(request.finished_ms.is_some());
        Some(request.clone())
    })
}

fn deliveries(world: &World, address: &str, id: u64) -> usize {
    let answer = format!("\nParcel {id} arrived.\n");
    journal(&world.core, address)
        .iter()
        .filter(|entry| {
            entry["told"]
                .as_str()
                .is_some_and(|message| message.contains(&answer))
        })
        .count()
}

fn once(world: &World, id: u64, asker: &str) {
    let task = format!("Track parcel {id}.");
    let times = world
        .journals()
        .iter()
        .flat_map(|(_, entries)| entries)
        .filter(|entry| {
            entry["told"]
                .as_str()
                .is_some_and(|text| text.starts_with(&task))
        })
        .count();
    assert_eq!(times, 1, "times request {id} was given");
    assert_eq!(
        deliveries(world, asker, id),
        1,
        "times answer {id} was delivered"
    );
}

fn owners(world: &World) -> Vec<String> {
    world
        .git(&["config", "--local", "--list"])
        .lines()
        .filter(|line| line.starts_with("branch.intendo/") && line.contains(".intendoowner="))
        .map(str::to_owned)
        .collect()
}

#[test]
#[ignore = "needs hc and INTENDO_VERSION_SIX"]
fn a_live_plan_its_question_and_two_requests_continue_after_the_update() {
    let Some(old) = six() else { return };
    let mut world = World::installed(Version::Six(&old));
    let slow = write(
        "paint",
        "Paint",
        &[
            "question Which colour?".into(),
            "write colour: blue".into(),
            finish("Painted"),
        ],
    );
    let busy = write(
        "frame",
        "Frame",
        &[
            "write frame: oak".into(),
            format!("wait for {}", world.flag("frame").display()),
            finish("Framed"),
        ],
    );
    let proposed = world.propose(plan(&[
        branch("sign", &[write_file("label", "Label", "label", "open")]),
        branch("colour", &[slow, busy]),
    ]));
    world.approve(&proposed);
    world.wait_ready("sign");
    let writer = world.works_on("colour", "paint");
    let question = |world: &World| {
        (world.state.agent(&writer)?.status == AgentStatus::NeedsUser(Need::Screen)).then_some(())
    };
    world.wait("the user sees the writer's question", question);
    let working = world.works_on("colour", "frame");
    world.wait("another writer is at work", |world| {
        (world.state.agent(&working)?.status == AgentStatus::Working
            && world.answers("writer", "write frame:") == [""])
        .then_some(())
    });
    let asker = solo(&mut world);
    let mut first = task(1, "checker", &world.flag("first"));
    let mut second = task(2, "lead", &world.flag("second"));
    first["wait"] = json!(false);
    second["wait"] = json!(false);
    world.say(
        &asker,
        &format!(
            "> call ask_agent {first}\n> call ask_agent {second}\n> wait for {}",
            world.flag("read").display()
        ),
    );
    world.wait(
        "both tasks are in progress and the asker has moved on",
        |world| {
            let requests = &world.state.requests;
            let orders = journal(&world.core, &asker);
            let asked = orders
                .iter()
                .filter(|entry| {
                    entry["did"]
                        .as_str()
                        .is_some_and(|order| order.starts_with("call ask_agent "))
                        && entry["failed"] == false
                })
                .count();
            (asked == 2
                && requests.len() == 2
                && requests.iter().all(|r| r.outcome == Outcome::Working))
            .then_some(())
        },
    );
    world.release("first");
    let first = answered(&mut world, 1);
    assert_eq!(deliveries(&world, &asker, 1), 0);
    let branches = world.state.plans[0].branches.clone();
    assert!(owners(&world).is_empty());
    let terminals = world
        .state
        .agents
        .iter()
        .map(|agent| {
            let record = world
                .core
                .rpc_call("terminal.get", json!({"terminal": agent.address}));
            (agent.address.clone(), record["pid"].as_u64().unwrap())
        })
        .collect::<Vec<_>>();

    world.install(Version::Current);
    world.wait("the same agents, branches and question return", |world| {
        question(world)?;
        if world.state.agent(&working)?.status != AgentStatus::Working {
            return None;
        }
        for (address, pid) in &terminals {
            world.state.agent(address)?;
            let terminal = world
                .core
                .rpc_call("terminal.get", json!({"terminal":address}));
            assert_eq!(terminal["pid"], *pid);
        }
        Some(())
    });
    assert_eq!(world.state.requests[0], first);
    assert_eq!(world.state.requests[1].outcome, Outcome::Working);
    for branch in &branches {
        let place = branch.place.as_ref().unwrap();
        assert!(place.folder.is_dir());
        assert_eq!(
            world.state.plans[0]
                .branch(&branch.id)
                .unwrap()
                .place
                .as_ref(),
            Some(place)
        );
    }
    world.release("read");
    world.wait("the queued answer reaches the asker", |world| {
        (deliveries(world, &asker, 1) > 0).then_some(())
    });
    world.release("second");
    answered(&mut world, 2);
    world.wait("the other answer arrives", |world| {
        (deliveries(world, &asker, 2) > 0).then_some(())
    });
    world.answer(&writer, "blue");
    world.release("frame");
    world.wait_ready("colour");
    assert_eq!(world.answers("writer", "question Which colour?"), ["blue"]);
    assert_eq!(
        journal(&world.core, &writer)
            .iter()
            .filter(|entry| entry["asks"] == "Which colour?")
            .count(),
        1
    );
    world.merge(&proposed, "sign");
    world.merge(&proposed, "colour");
    assert_eq!(world.file("label").as_deref(), Some("open\n"));
    assert_eq!(world.file("colour").as_deref(), Some("blue\n"));
    assert_eq!(world.file("frame").as_deref(), Some("oak\n"));
    assert_eq!(world.answers("writer", "write frame:"), [""]);
    once(&world, 1, &asker);
    once(&world, 2, &asker);
}

fn helper(world: &mut World, address: &str, tool: &str) -> u32 {
    let tools: BTreeMap<u32, Vec<String>> =
        serde_json::from_str(&run(world, address, "helpers")).unwrap();
    *tools
        .iter()
        .find(|(_, names)| names.iter().any(|name| name == tool))
        .unwrap_or_else(|| panic!("no helper offers {tool}: {tools:?}"))
        .0
}

#[test]
#[ignore = "needs hc and INTENDO_VERSION_SIX"]
fn an_idle_helper_takes_over_on_the_same_pipe() {
    let Some(old) = six() else { return };
    let mut world = World::installed(Version::Six(&old));
    let asker = solo(&mut world);
    let before = helper(&mut world, &asker, "ask_agent");
    world.install(Version::Current);
    assert_eq!(helper(&mut world, &asker, "open_points"), before);
    run(&mut world, &asker, "call list_agents");
}

#[test]
#[ignore = "needs hc and INTENDO_VERSION_SIX"]
fn an_interrupted_wait_delivers_once_before_the_chat_looks_up_the_answer() {
    let Some(old) = six() else { return };
    let mut world = World::installed(Version::Six(&old));
    let asker = solo(&mut world);
    let before = helper(&mut world, &asker, "ask_agent");
    let ask = format!(
        "call ask_agent {}",
        task(1, "checker", &world.flag("reply"))
    );
    world.say(&asker, &format!("> {ask}"));
    world.wait("version 6 reports progress on the open call", |world| {
        let entries = journal(&world.core, &asker);
        assert!(
            !entries.iter().any(|entry| entry["did"] == ask),
            "{entries:?}"
        );
        (entries.iter().any(|entry| entry.get("progress").is_some())
            && world.state.requests.first()?.outcome == Outcome::Working)
            .then_some(())
    });
    let switching = Instant::now();
    world.install(Version::Current);
    let result = world.wait("the version 6 call returns", |world| {
        journal(&world.core, &asker)
            .into_iter()
            .find(|entry| entry["did"] == ask)
    });
    eprintln!("What the chat saw during the upgrade: {}", result["answer"]);
    assert_eq!(helper(&mut world, &asker, "open_points"), before);
    world.release("reply");
    answered(&mut world, 1);
    world.wait("the abandoned wait brings its own answer", |world| {
        (deliveries(world, &asker, 1) > 0).then_some(())
    });
    assert!(
        switching.elapsed() >= Duration::from_secs(30),
        "the waiter was not given its grace period"
    );
    let answer = run(&mut world, &asker, r#"call check_request {"id":1}"#);
    assert!(answer.contains("Parcel 1 arrived."), "{answer}");
    // Let the same queue deliver a later answer before counting duplicates.
    let mut next = task(2, "checker", &world.flag("next-reply"));
    next["wait"] = json!(false);
    run(&mut world, &asker, &format!("call ask_agent {next}"));
    world.release("next-reply");
    world.wait("the next answer arrives", |world| {
        (deliveries(world, &asker, 2) > 0).then_some(())
    });
    once(&world, 1, &asker);
    once(&world, 2, &asker);
}
