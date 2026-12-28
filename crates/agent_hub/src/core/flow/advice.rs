use agent_hub_client::{Advice, AdviceStatus, Outcome, Reply};

use super::*;

fn chat(status: &str) -> TerminalRecord {
    let mut chat = record(ROOT, "t9", status);
    chat.name = Some("Mira".into());
    chat.created_ms = 91;
    chat
}

fn with_chat() -> World {
    let mut world = World::new();
    world.core.tools_connected("t9", world.now_ms);
    world.core.terminal_changed(chat("working"), world.now_ms);
    world
}

fn advised(id: &str, question: &str) -> StepDraft {
    let mut step = writes(id, Some("check"));
    step.advice = Some(Advice::Ask {
        chat: TerminalId {
            address: "t9".into(),
            created_ms: 91,
        },
        name: "Mira".into(),
        question: question.into(),
    });
    step
}

fn propose(world: &mut World) -> PlanId {
    world
        .propose(vec![branch("pr-1", false, vec![advised("api", "Where?")])])
        .unwrap()
}

fn next_question(world: &mut World) -> (TerminalId, String) {
    world.ends_its_turn("t9");
    let effects = world.core.take_effects(world.now_ms);
    let mut messages = effects.into_iter().filter_map(|effect| match effect {
        Effect::Send { terminal, text, .. } if terminal.address == "t9" => Some((terminal, text)),
        _ => None,
    });
    let (terminal, text) = messages.next().expect("the question");
    assert!(messages.next().is_none());
    (terminal, text)
}

/// Keep the turn open until the test replies.
fn take_question(world: &mut World) -> String {
    let (terminal, text) = next_question(world);
    let turn = world.core.terminals["t9"].turn();
    world
        .core
        .sent_to(&terminal, Sent::In { turn }, world.now_ms);
    world.core.terminal_updated("t9", world.now_ms, |record| {
        record.status = Some("working".into())
    });
    text
}

fn reply(world: &mut World, number: u64, text: &str) -> Result<()> {
    let reply = Reply {
        id: RequestId(number).into(),
        text: text.into(),
        ..Default::default()
    };
    world
        .core
        .reply(&Caller::Agent("t9".into()), reply, world.now_ms)?;
    world.settle();
    Ok(())
}

#[test]
fn a_chat_that_forgets_to_reply_is_reminded() {
    let mut world = with_chat();
    let plan = propose(&mut world);
    world.approve(plan);
    take_question(&mut world);
    world.ends_its_turn("t9");
    world.now_ms += 10_000;
    world.core.advance(world.now_ms);
    let reminder = take_question(&mut world);
    assert!(reminder.contains("still open"), "{reminder}");
    assert_eq!(world.step_state(plan, "pr-1", "api"), StepState::Waiting);
    reply(&mut world, 1, "Use the parser").unwrap();
    assert!(world.message_of("pr-1-api").contains("Use the parser"));
}

#[test]
fn a_busy_chat_answers_once_before_the_worker_starts_even_across_restarts() {
    let mut world = with_chat();
    let plan = propose(&mut world);
    assert!(world.core.requests.is_empty());
    world.approve(plan);
    assert_eq!(world.step_state(plan, "pr-1", "api"), StepState::Waiting);
    assert!(world.started().is_empty());
    assert!(world.typed_to("t9").is_empty());
    assert_eq!(
        world.core.request(RequestId(1)).unwrap().outcome,
        Outcome::Waiting
    );
    assert!(reply(&mut world, 1, "too soon").is_err());
    assert_refused(
        world.core.lead_project(
            &Caller::Agent("t9".into()),
            &Default::default(),
            world.now_ms,
        ),
        "advice",
    );
    world.replace_hub();
    let view = world.core.state_for(&Caller::Editor, Path::new(ROOT));
    assert_eq!(
        view.plans[0].branches[0].steps[0].advice_status,
        Some(AdviceStatus::Waiting)
    );
    let text = take_question(&mut world);
    for part in [
        "Where?",
        "Do api",
        "words only",
        "files unchanged",
        "from plan",
    ] {
        assert!(text.contains(part), "{text}");
    }
    assert!(!text.contains("The task of api"));
    assert!(world.core.seat_of("t9").is_none());
    world.replace_hub();
    assert_eq!(world.core.requests.len(), 1);
    assert!(world.typed_to("t9").is_empty());
    reply(&mut world, 1, "Use the parser").unwrap();
    let view = world.core.state_for(&Caller::Editor, Path::new(ROOT));
    assert_eq!(
        view.plans[0].branches[0].steps[0].advice_status,
        Some(AdviceStatus::Answered(RequestId(1)))
    );
    assert_eq!(world.started(), ["pr-1-api"]);
    let first = world.message_of("pr-1-api");
    assert!(first.contains("Mira answered request 1"), "{first}");
    assert!(first.contains("Use the parser"), "{first}");
    world.checks.push_back(Err("broken".into()));
    world.finish("pr-1-api", "Done", None).unwrap();
    assert_eq!(world.step_state(plan, "pr-1", "api"), StepState::Working);
    let worker = Caller::Agent(world.address_of("pr-1-api"));
    let recalled = world.core.recall(&worker, world.now_ms).unwrap().join("\n");
    assert!(recalled.contains("Use the parser"), "{recalled}");
    assert_eq!(world.core.requests.len(), 1);
}

#[test]
fn losing_the_receipt_of_the_question_does_not_send_it_twice() {
    let mut world = with_chat();
    let plan = propose(&mut world);
    world.approve(plan);
    next_question(&mut world);
    world.core.terminal_updated("t9", world.now_ms, |record| {
        record.status = Some("working".into())
    });
    world.replace_hub();
    assert!(world.typed_to("t9").is_empty());
    reply(&mut world, 1, "Just once").unwrap();
    assert!(world.message_of("pr-1-api").contains("Just once"));
}

#[test]
fn a_send_that_did_not_go_in_stays_in_the_queue_across_a_restart() {
    let mut world = with_chat();
    let plan = propose(&mut world);
    world.approve(plan);
    next_question(&mut world);
    world.core.terminal_updated("t9", world.now_ms, |record| {
        record.status = Some("working".into())
    });
    world.core.sent("t9", Sent::NotNow, world.now_ms);
    assert_eq!(
        world.core.request(RequestId(1)).unwrap().outcome,
        Outcome::Waiting
    );
    world.replace_hub();
    assert!(take_question(&mut world).contains("Where?"));
    reply(&mut world, 1, "The parser").unwrap();
    assert_eq!(world.started(), ["pr-1-api"]);
    assert_eq!(world.core.requests.len(), 1);
}

#[test]
fn losing_the_chat_before_or_during_its_turn_never_redirects_the_question() {
    for when in [
        "before",
        "replaced before approval",
        "queued",
        "working",
        "replaced",
        "disconnected",
        "stopped",
    ] {
        let mut world = with_chat();
        let plan = propose(&mut world);
        let mut replacement = chat("idle");
        replacement.created_ms += 1;
        if when == "before" {
            world.core.terminal_ended("t9", End::Finished, world.now_ms);
        } else if when == "replaced before approval" {
            world
                .core
                .terminal_changed(replacement.clone(), world.now_ms);
        }
        world.approve(plan);
        match when {
            "before" | "replaced before approval" => assert!(world.core.requests.is_empty()),
            "queued" => world.core.terminal_ended("t9", End::Finished, world.now_ms),
            "replaced" => {
                world.core.terminal_changed(replacement, world.now_ms);
                world.settle();
                assert!(world.typed_to("t9").is_empty());
            }
            "disconnected" => {
                world.core.tools_disconnected("t9", world.now_ms);
                world.ends_its_turn("t9");
                world.settle();
                assert!(world.typed_to("t9").is_empty());
            }
            "working" => {
                take_question(&mut world);
                world.core.terminal_ended("t9", End::Finished, world.now_ms);
            }
            _ => {
                take_question(&mut world);
                world.ends_its_turn("t9");
                world.settle();
                assert_eq!(world.typed_to("t9").matches("still open").count(), 1);
                assert!(reply(&mut world, 1, "too late").is_err());
            }
        }
        let StepState::Failed { reason } = world.step_state(plan, "pr-1", "api") else {
            panic!("{when}")
        };
        assert!(
            reason.contains("Mira") && reason.contains("without advice"),
            "{reason}"
        );
        assert!(world.started().is_empty());
    }
}

#[test]
fn stopping_the_plan_withdraws_even_an_unconfirmed_question() {
    for when in ["queued", "sending", "given"] {
        let mut world = with_chat();
        let plan = propose(&mut world);
        world.approve(plan);
        if when == "given" {
            take_question(&mut world);
        } else if when == "sending" {
            next_question(&mut world);
        }
        let stop = DecidePlan {
            id: plan,
            about: world.core.plan(plan).unwrap().proposed(),
            decision: Decision::Stop,
        };
        world.core.decide_plan(stop, world.now_ms).unwrap();
        if when == "sending" {
            world.core.sent("t9", Sent::NotNow, world.now_ms);
        }
        world.ends_its_turn("t9");
        world.settle();
        assert!(reply(&mut world, 1, "too late").is_err());
        assert!(world.typed_to("t9").is_empty());
        assert!(world.started().is_empty());
    }
}

#[test]
fn dropping_the_step_withdraws_its_question_while_the_plan_goes_on() {
    let mut world = with_chat();
    let plan = propose(&mut world);
    world.approve(plan);
    world.change(
        plan,
        vec![branch("pr-1", false, vec![writes("docs", None)])],
    );
    assert!(world.core.request(RequestId(1)).unwrap().outcome.is_open());
    world.approve(plan);
    world.ends_its_turn("t9");
    world.settle();
    assert!(world.typed_to("t9").is_empty());
    assert!(reply(&mut world, 1, "late").is_err());
    assert_eq!(world.started(), ["pr-1-docs"]);
}

#[test]
fn two_steps_queue_in_order_and_waiting_takes_no_employee_place() {
    let mut world = with_chat();
    let mut draft = branch(
        "pr-1",
        false,
        vec![
            advised("api", "First?"),
            advised("docs", "Second?"),
            writes("free", None),
        ],
    );
    draft.limit = 1;
    let plan = world.propose(vec![draft]).unwrap();
    world.approve(plan);
    assert_eq!(world.started(), ["pr-1-free"]);
    assert_eq!(world.core.requests.len(), 2);
    assert!(take_question(&mut world).contains("First?"));
    reply(&mut world, 1, "one").unwrap();
    assert_eq!(world.started(), ["pr-1-free"]);
    assert!(take_question(&mut world).contains("Second?"));
    reply(&mut world, 2, "two").unwrap();
    world.finish("pr-1-free", "Done", None).unwrap();
    assert!(
        world
            .message_of("pr-1-api")
            .contains("Mira answered request 1")
    );
    world.finish("pr-1-api", "Done", None).unwrap();
    assert!(
        world
            .message_of("pr-1-docs")
            .contains("Mira answered request 2")
    );
}

#[test]
fn a_whole_branch_waiting_for_advice_leaves_room_for_the_next() {
    let mut world = with_chat();
    let plan = world
        .propose(vec![
            branch("one", false, vec![advised("api", "Where?")]),
            branch("two", false, vec![writes("docs", None)]),
        ])
        .unwrap();
    let before = world.core.plan(plan).unwrap().budget;
    let change = agent_hub_client::SetBudget {
        plan,
        before,
        budget: agent_hub_client::Budget {
            at_once: 1,
            ..before
        },
    };
    world.core.set_budget(change, world.now_ms).unwrap();
    world.approve(plan);
    assert_eq!(world.started(), ["two-docs"]);
    take_question(&mut world);
    reply(&mut world, 1, "In the parser").unwrap();
    assert_eq!(world.started(), ["two-docs"]);
    world.finish("two-docs", "Done", None).unwrap();
    assert!(world.message_of("one-api").contains("In the parser"));
}

#[test]
fn having_to_review_different_work_keeps_the_same_question() {
    let mut world = with_chat();
    let mut review = reviews("look", "api");
    review.advice = advised("look", "Which cases?").advice;
    let mut writer = writes("api", None);
    let plan = world
        .propose(vec![branch(
            "pr-1",
            true,
            vec![writer.clone(), review.clone()],
        )])
        .unwrap();
    world.approve(plan);
    assert!(world.core.requests.is_empty());
    world.finish("pr-1-api", "Done", None).unwrap();
    assert_eq!(world.core.requests.len(), 1);
    let manager = Caller::Agent(world.address_of("pr-1"));
    writer.task = "Also handle empty input".into();
    let change = ChangeBranch {
        steps: vec![writer, review],
        why: "Another case".into(),
    };
    world
        .core
        .change_branch(&manager, change, world.now_ms)
        .unwrap();
    world.settle();
    world.finish("pr-1-api", "Changed", None).unwrap();
    assert_eq!(world.core.requests.len(), 1);
    assert!(take_question(&mut world).contains("Which cases?"));
    reply(&mut world, 1, "Check for empty input").unwrap();
    assert!(
        world
            .message_of("pr-1-look")
            .contains("Check for empty input")
    );
}

#[test]
fn renaming_the_chat_or_the_step_asks_nothing_again() {
    let mut world = with_chat();
    let plan = propose(&mut world);
    world.approve(plan);
    take_question(&mut world);
    world.core.terminal_updated("t9", world.now_ms, |record| {
        record.name = Some("Noor".into())
    });
    let mut step = advised("api", "Where?");
    step.title = "Another title".into();
    if let Some(Advice::Ask { name, .. }) = &mut step.advice {
        *name = "Noor".into();
    }
    world.change(plan, vec![branch("pr-1", false, vec![step])]);
    world.approve(plan);
    assert_eq!(world.core.requests.len(), 1);
    reply(&mut world, 1, "In the parser").unwrap();
    assert!(world.message_of("pr-1-api").contains("In the parser"));
}

#[test]
fn only_an_approved_change_can_replace_a_question() {
    let mut world = with_chat();
    let original = advised("api", "First?");
    let plan = world
        .propose(vec![branch("pr-1", true, vec![original.clone()])])
        .unwrap();
    world.approve(plan);
    let manager = Caller::Agent(world.address_of("pr-1"));
    let change = |step| ChangeBranch {
        steps: vec![step],
        why: "It changed".into(),
    };
    let next = advised("api", "Second?");
    let mut retitled = original.clone();
    retitled.title = "Something else".into();
    for step in [next.clone(), retitled, advised("extra", "First?")] {
        let change = change(step);
        assert_refused(
            world.core.agents_of_change(&manager, &change),
            "ask_manager",
        );
        assert_refused(
            world.core.change_branch(&manager, change, world.now_ms),
            "ask_manager",
        );
    }
    world
        .core
        .change_branch(&manager, change(original), world.now_ms)
        .unwrap();
    world.change(plan, vec![branch("pr-1", true, vec![next])]);
    assert_eq!(world.core.requests.len(), 1);
    world.approve(plan);
    assert!(reply(&mut world, 1, "late").is_err());
    assert!(take_question(&mut world).contains("Second?"));
    world
        .core
        .change_branch(&manager, change(writes("api", None)), world.now_ms)
        .unwrap();
    world.settle();
    assert!(reply(&mut world, 2, "late").is_err());
    assert!(!world.message_of("pr-1-api").contains("Mira"));
}

#[test]
fn advice_is_only_from_another_running_chat_in_this_project_with_tools() {
    let mut world = with_chat();
    let proposal = |step| vec![branch("pr-1", false, vec![step])];
    let mut own = advised("api", "Where?");
    if let Some(Advice::Ask { chat, .. }) = &mut own.advice {
        chat.address = USER_AGENT.into();
    }
    assert_refused(world.propose(proposal(own)), "yourself");
    assert_refused(world.propose(proposal(advised("api", " "))), "question");
    world.core.tools_disconnected("t9", world.now_ms);
    assert_refused(world.propose(proposal(advised("api", "Where?"))), "tools");
    world.core.tools_connected("t9", world.now_ms);
    world.core.terminal_updated("t9", world.now_ms, |record| {
        record.cwd = "/projects/other".into()
    });
    assert_refused(
        world.propose(proposal(advised("api", "Where?"))),
        "this project",
    );
}
