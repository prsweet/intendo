use super::*;

const AGENTS: &[(&str, &str)] = &[("t1", "orc"), ("t2", "worker")];

#[test]
fn a_long_running_request_is_recent_when_its_answer_arrives() {
    let mut world = World::new(&[
        ("t1", "orc"),
        ("t2", "worker"),
        ("t3", "fast"),
        ("t4", "leader"),
    ]);
    let leader = World::agent("t4");
    world
        .core
        .lead_project(&leader, &LeadProject::default(), world.now_ms)
        .unwrap();
    let first = world.ask("t1", "worker", "Long task").unwrap();
    world.typed();
    world.works("t2");
    for _ in 0..SavedRequest::RECENT {
        let id = world.ask("t1", "fast", "Quick task").unwrap();
        world.typed();
        world.works("t3");
        world.reply("t3", id, "Done").unwrap();
        world.stops("t3");
    }
    world.pass(1);
    let sent = world.reply("t2", first, "Last answer").unwrap();
    assert!(sent.report().contains("Last answer"));
    let shown = world
        .core
        .request_to_show(&World::agent("t1"), first, world.now_ms)
        .unwrap();
    assert_eq!(world.core.shown_request(first, shown), Some(sent));
    assert!(
        world
            .core
            .hear_user(&leader)
            .unwrap()
            .iter()
            .any(|line| line.contains("Long task"))
    );
    assert_eq!(world.core.requests.len(), SavedRequest::RECENT);
}

#[test]
fn a_version_six_task_resumes_only_in_the_original_terminals() {
    let mut world = World::new(AGENTS);
    let id = world.ask("t1", "worker", "Task").unwrap();
    world.typed();
    world.core.answer_later(&World::agent("t1"), id).unwrap();
    let mut record = serde_json::to_value(&world.core.requests[&id]).unwrap();
    let fields = record.as_object_mut().unwrap();
    fields.remove("from_created_ms");
    fields.remove("to_created_ms");
    assert_eq!(fields["answer_later"], true);
    let old: SavedRequest = serde_json::from_value(record).unwrap();
    let mut resumed = World::with_requests(AGENTS, vec![old.clone()]);
    assert!(resumed.my_work("t2").contains("Task"));
    assert!(resumed.typed().is_empty());
    resumed.reply("t2", id, "Done").unwrap();
    assert!(resumed.typed_text().contains("Done"));

    let mut newer = claude("t2", "worker");
    newer.created_ms = old.sent_ms + 1;
    let mut asker = claude("t1", "orc");
    asker.created_ms = old.request.asked_ms + 1;
    let mut replaced = World::with_records(vec![asker, newer], vec![old]);
    assert!(matches!(replaced.outcome(id), Outcome::Failed { .. }));
    assert!(replaced.core.request_of(&World::agent("t1"), id).is_err());
    assert!(replaced.typed().is_empty());
}

fn waiting_for_screen() -> (World, RequestId) {
    let mut world = World::new(AGENTS);
    world.core.tools_disconnected("t2", world.now_ms);
    let id = world.ask("t1", "worker", "Build it").unwrap();
    world.typed();
    world.core.answer_later(&World::agent("t1"), id).unwrap();
    world.works("t2");
    world.stops("t2");
    world.pass(2_000);
    assert!(world.reads_screen());
    (world, id)
}

#[test]
fn a_real_answer_replaces_the_queued_screen_once() {
    let (mut world, id) = waiting_for_screen();
    world.works("t1");
    world.core.screen_read("t2", "screen".into(), world.now_ms);
    world.reply("t2", id, "Real answer").unwrap();
    world.stops("t1");
    let answer = world.typed_text();
    assert!(answer.contains("Real answer") && answer.contains("Build it"));
    assert!(!answer.contains("screen"));
    world.pass(60_000);
    assert!(world.typed().is_empty());
}

#[test]
fn an_acknowledgement_of_the_screen_does_not_consume_the_new_answer() {
    let (mut world, id) = waiting_for_screen();
    world.core.screen_read("t2", "screen".into(), world.now_ms);
    assert!(
        world
            .core
            .take_effects(world.now_ms)
            .iter()
            .any(|effect| matches!(effect, Effect::Send { text, .. } if text.contains("screen")))
    );
    world.reply("t2", id, "Real answer").unwrap();
    world.core.sent("t1", Sent::In { turn: 3 }, world.now_ms);
    assert_eq!(world.core.requests[&id].delivery, Delivery::Later);
    world.works("t1");
    world.stops("t1");
    assert!(world.typed_text().contains("Real answer"));
    assert_eq!(world.core.requests[&id].delivery, Delivery::None);
}

#[test]
fn an_unconfirmed_answer_can_be_read_after_restart_without_typing_it_again() {
    for sent in [Sent::Unknown, Sent::Refused("gone".into())] {
        let mut world = World::new(AGENTS);
        let id = world.ask("t1", "worker", "Build it").unwrap();
        world.typed();
        let asker = World::agent("t1");
        world.core.answer_later(&asker, id).unwrap();
        world.reply("t2", id, "Done").unwrap();
        assert!(
            world
                .core
                .take_effects(world.now_ms)
                .iter()
                .any(|effect| matches!(effect, Effect::Send { .. }))
        );
        world.core.sent("t1", sent, world.now_ms);
        world.pass(60_000);
        assert!(world.typed().is_empty());
        assert!(world.my_work("t1").contains("check_request with id 1"));
        let saved = serde_json::to_value(&world.core.requests[&id]).unwrap();
        assert_eq!(saved["answer_later"], true);
        let mut resumed =
            World::with_requests(AGENTS, vec![serde_json::from_value(saved).unwrap()]);
        assert!(resumed.typed().is_empty());
        assert!(resumed.my_work("t1").contains("check_request with id 1"));
        let answer = resumed.core.request_of(&asker, id).unwrap().report();
        assert!(answer.contains("Done") && !answer.contains("Build it"));
        resumed.core.looked_at(id);
        assert!(!resumed.my_work("t1").contains("check_request"));
    }
}

#[test]
fn a_late_send_result_cannot_acknowledge_a_reused_address() {
    let mut world = World::new(AGENTS);
    world.ask("t1", "worker", "Old").unwrap();
    let old = world
        .core
        .take_effects(world.now_ms)
        .into_iter()
        .find_map(|effect| match effect {
            Effect::Send { terminal, .. } => Some(terminal),
            _ => None,
        })
        .unwrap();
    world.core.terminal_ended("t2", End::Finished, world.now_ms);
    let mut replacement = claude("t2", "worker");
    replacement.created_ms = world.now_ms;
    world.core.terminal_changed(replacement, world.now_ms);
    let next = world.ask("t1", "worker", "New").unwrap();
    world
        .core
        .sent_to(&old, Sent::Refused("gone".into()), world.now_ms);
    assert_eq!(world.outcome(next), Outcome::Waiting);
    assert!(world.typed_text().contains("New"));
    assert_eq!(world.outcome(next), Outcome::Working);
}

#[test]
fn the_recipient_is_checked_again_after_reading_cited_files() {
    let mut world = World::new(AGENTS);
    let id = world.ask("t1", "worker", "Where?").unwrap();
    world.typed();
    let caller = World::agent("t2");
    let reply = Reply {
        id: id.into(),
        text: "Here".into(),
        places: vec!["src/main.rs".into()],
        ..Default::default()
    };
    world.core.reply_folder(&caller, &reply.id).unwrap();
    world.update("t2", |record| record.created_ms += 1);
    assert!(world.core.reply(&caller, reply, world.now_ms).is_err());
    assert!(matches!(world.outcome(id), Outcome::Failed { .. }));
}

fn waiting_for_worker() -> (World, RequestId) {
    let mut world = World::new(AGENTS);
    let id = world.ask("t1", "worker", "Build it").unwrap();
    world.core.wait_broke(id, world.now_ms);
    world.typed();
    world.works("t2");
    world.core.wait_started(id);
    world.pass(60_000);
    (world, id)
}

#[test]
fn a_broken_wait_brings_the_answer_once_after_thirty_seconds() {
    let (mut world, id) = waiting_for_worker();
    world.core.wait_broke(id, world.now_ms);
    world.pass(5_000);
    world.reply("t2", id, "Built").unwrap();
    world.pass(24_999);
    assert!(world.typed().is_empty());
    assert_eq!(world.core.wake_ms(), Some(world.now_ms + 1));
    world.pass(1);
    assert!(world.typed_text().contains("Built"));
    world.pass(60_000);
    assert!(world.typed().is_empty());
}

#[test]
fn a_wait_that_returns_after_five_or_forty_seconds_gets_the_only_answer() {
    for gap in [5_000, 40_000] {
        let (mut world, id) = waiting_for_worker();
        world.core.wait_broke(id, world.now_ms);
        world.pass(gap);
        if gap > 30_000 {
            assert_eq!(world.core.requests[&id].delivery, Delivery::Later);
        }
        world.core.wait_started(id);
        world.pass(60_000);
        world.reply("t2", id, "Built").unwrap();
        let answer = world.core.request_of(&World::agent("t1"), id).unwrap();
        assert!(answer.report().contains("Built"));
        world.core.looked_at(id);
        world.pass(60_000);
        assert!(world.typed().is_empty());
    }
}

#[test]
fn a_returning_wait_takes_an_answer_out_of_the_queue() {
    let (mut world, id) = waiting_for_worker();
    world.works("t1");
    world.core.wait_broke(id, world.now_ms);
    world.reply("t2", id, "Built").unwrap();
    world.pass(40_000);
    assert_eq!(world.core.requests[&id].delivery, Delivery::Later);
    world.core.wait_started(id);
    world.stops("t1");
    assert!(world.typed().is_empty());
    world.core.looked_at(id);
    world.pass(60_000);
    assert!(world.typed().is_empty());
}

#[test]
fn a_new_hub_gives_an_open_request_time_to_find_its_waiter() {
    let mut world = World::new(AGENTS);
    let id = world.ask("t1", "worker", "Build it").unwrap();
    world.typed();
    let saved = world.core.requests[&id].clone();
    assert_eq!(saved.delivery, Delivery::None);
    let mut resumed = World::with_requests(AGENTS, vec![saved]);
    resumed.core.resume_waits(resumed.now_ms);
    resumed.works("t2");
    resumed.pass(30_000);
    resumed.reply("t2", id, "Built").unwrap();
    assert!(resumed.typed_text().contains("Built"));
}

#[test]
fn a_finished_answer_survives_a_failed_write_and_a_restart() {
    let (mut world, id) = waiting_for_worker();
    world.reply("t2", id, "Built").unwrap();
    assert!(world.typed().is_empty());
    world.core.wait_broke(id, world.now_ms);
    let saved = serde_json::to_value(&world.core.requests[&id]).unwrap();
    assert_eq!(saved["answer_later"], true);
    let mut resumed = World::with_requests(AGENTS, vec![serde_json::from_value(saved).unwrap()]);
    resumed.core.resume_waits(resumed.now_ms);
    resumed.pass(29_999);
    assert!(resumed.typed().is_empty());
    resumed.pass(1);
    assert!(resumed.typed_text().contains("Built"));
}
