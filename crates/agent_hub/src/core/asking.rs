//! What the user's own agents ask each other, seen through calls and events with a
//! made-up clock.

use std::path::Path;

use agent_hub_client::{
    AgentProgram, Ask, LeadProject, Need, Outcome, Reply, Request, RequestId, StartAgent, Sure,
};
use hc_client::{Foreground, TerminalRecord};

use super::*;

const PROJECT: &str = "/projects/app";

/// Plays Herdr and the clock.
struct World {
    core: Core,
    now_ms: u64,
}

#[derive(Debug, PartialEq, Eq)]
struct Typed {
    address: String,
    text: String,
}

impl World {
    fn new(agents: &[(&str, &str)]) -> Self {
        Self::with_requests(agents, vec![])
    }

    fn with_requests(agents: &[(&str, &str)], requests: Vec<SavedRequest>) -> Self {
        let records = agents
            .iter()
            .map(|(address, name)| claude(address, name))
            .collect();
        Self::with_records(records, requests)
    }

    fn with_records(records: Vec<TerminalRecord>, requests: Vec<SavedRequest>) -> Self {
        let mut world = Self {
            core: Core::new(Saved {
                last_request: requests
                    .iter()
                    .map(|saved| saved.request.id.0)
                    .max()
                    .unwrap_or_default(),
                requests,
                hub: SavedHub::new("hub".into()),
                ..Default::default()
            }),
            now_ms: 1_000_000,
        };
        for record in &records {
            world.core.tools_connected(&record.address, world.now_ms);
        }
        world.core.herdr_connected(records, world.now_ms);
        world.pass(10_000);
        world
    }

    fn restart_reusing(&self, address: &str) -> Self {
        let records = self
            .core
            .terminals
            .values()
            .map(|terminal| {
                let mut record = terminal.record.clone();
                if record.address == address {
                    record.created_ms = self.now_ms;
                }
                record
            })
            .collect();
        Self::with_records(records, self.core.requests.values().cloned().collect())
    }

    fn pass(&mut self, ms: u64) {
        self.now_ms += ms;
        self.core.advance(self.now_ms);
    }

    fn agent(address: &str) -> Caller {
        Caller::Agent(address.into())
    }

    fn ask(&mut self, from: &str, to: &str, task: &str) -> Result<RequestId> {
        let ask = Ask {
            agent: to.into(),
            task: task.into(),
        };
        let request = self.core.ask(&Self::agent(from), ask, self.now_ms)?;
        Ok(request.id)
    }

    fn reply(&mut self, from: &str, id: RequestId, text: &str) -> Result<Request> {
        self.core.reply(
            &Self::agent(from),
            Reply {
                id: id.into(),
                text: text.into(),
                ..Default::default()
            },
            self.now_ms,
        )
    }

    fn outcome(&self, id: RequestId) -> Outcome {
        self.core.request(id).expect("request").outcome.clone()
    }

    fn update(&mut self, address: &str, update: impl FnOnce(&mut TerminalRecord)) {
        self.core.terminal_updated(address, self.now_ms, update);
    }

    fn works(&mut self, address: &str) {
        let now_ms = self.now_ms;
        self.update(address, |record| {
            record.status = Some("working".into());
            record.status_ms = Some(now_ms);
        });
    }

    fn stops(&mut self, address: &str) {
        let now_ms = self.now_ms;
        self.update(address, |record| {
            record.status = Some("idle".into());
            record.status_ms = Some(now_ms);
            record.turn = Some(record.turn.unwrap_or(0) + 1);
        });
    }

    /// Types what the core wants typed, and returns it.
    fn typed(&mut self) -> Vec<Typed> {
        let sends = self
            .core
            .take_effects(self.now_ms)
            .into_iter()
            .filter_map(|effect| match effect {
                Effect::Send { terminal, text, .. } => Some(Typed {
                    address: terminal.address,
                    text,
                }),
                _ => None,
            })
            .collect::<Vec<_>>();
        for typed in &sends {
            let turn = self.core.terminals[&typed.address].record.turn;
            let turn = turn.unwrap_or(0);
            self.core
                .sent(&typed.address, Sent::In { turn }, self.now_ms);
        }
        sends
    }

    fn typed_text(&mut self) -> String {
        match self.typed().as_slice() {
            [typed] => typed.text.clone(),
            other => panic!("expected one message, got {other:?}"),
        }
    }

    fn reads_screen(&mut self) -> bool {
        self.core
            .take_effects(self.now_ms)
            .iter()
            .any(|effect| matches!(effect, Effect::ReadScreen(_)))
    }

    fn launches(&mut self) -> Vec<(Ticket, Launch)> {
        self.core
            .take_effects(self.now_ms)
            .into_iter()
            .filter_map(|effect| match effect {
                Effect::Launch(id, launch) => Some((id, launch)),
                _ => None,
            })
            .collect()
    }

    /// Runs what the core wants started. It has not reported anything yet.
    fn launch(&mut self, address: &str) -> Launch {
        let mut launches = self.launches();
        assert_eq!(launches.len(), 1);
        let (id, launch) = launches.remove(0);
        let mut record = claude(address, launch.name.as_deref().unwrap_or(address));
        record.status = None;
        record.created_ms = self.now_ms;
        record.parent = launch.parent.clone();
        record.labels = launch.labels.clone().into_iter().collect();
        let launched = Launched {
            record,
            has_message: launch.message.is_some(),
            resumed: launch.goes_on_with.is_some(),
        };
        self.core.launched(id, Ok(launched), self.now_ms);
        launch
    }

    /// One that runs a command of the user's own, so its instructions are typed.
    fn save_agent(&mut self, name: &str, instructions: &str) {
        let agent = AgentFile {
            name: name.into(),
            description: String::new(),
            program: agent_files::Program::Command("claude".into()),
            instructions: instructions.into(),
            for_all_projects: true,
        };
        let project = Project::of(Path::new(PROJECT)).id().to_owned();
        self.core.set_files(
            project,
            Files {
                agents: vec![agent],
                ..Files::default()
            },
        );
    }
}

mod answers;
mod membership;
mod names;
mod same_files;
mod services;
mod starting;

fn claude(address: &str, name: &str) -> TerminalRecord {
    TerminalRecord {
        address: address.into(),
        name: Some(name.into()),
        cwd: PROJECT.into(),
        state: "live".into(),
        status: Some("idle".into()),
        turn: Some(3),
        foreground: Some(Foreground {
            name: "claude".into(),
            argv: vec!["claude".into()],
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn a_task_is_typed_once_and_answered_with_the_reply_tool() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker")]);
    let id = world.ask("t1", "worker", "Build it").unwrap();
    let text = world.typed_text();
    assert!(
        text.starts_with("Build it\n\n(Request 1 from orc."),
        "{text}"
    );
    assert!(text.contains("`reply` tool"), "{text}");
    assert_eq!(world.outcome(id), Outcome::Working);

    world.works("t2");
    world.pass(600_000);
    world.reply("t2", id, "Done").unwrap();
    world.stops("t2");
    world.pass(600_000);
    let text = "Done".to_owned();
    assert_eq!(
        world.outcome(id),
        Outcome::Answered {
            text,
            places: Vec::new(),
            sure: None
        }
    );
    assert_eq!(world.typed(), []);
    assert!(!world.core.is_needed());
}

#[test]
fn a_reply_reports_checked_files_and_certainty() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker")]);
    let id = world.ask("t1", "worker", "Where?").unwrap();
    world.typed();
    let reply = Reply {
        id: id.into(),
        text: "Here".into(),
        places: vec!["src/main.rs:12".into()],
        sure: Some(Sure::Likely),
    };
    world
        .core
        .reply(&World::agent("t2"), reply, world.now_ms)
        .unwrap();
    let request = world.core.request_of(&World::agent("t1"), id).unwrap();
    assert!(
        request
            .report()
            .contains("Here\nPlaces: src/main.rs:12\nSure: likely\n")
    );
    assert_eq!(
        request.outcome,
        Outcome::Answered {
            text: "Here".into(),
            places: vec!["src/main.rs:12".into()],
            sure: Some(Sure::Likely),
        }
    );
}

#[test]
fn an_answer_between_others_waits_for_the_leaders_next_news() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker"), ("t3", "other")]);
    let leader = World::agent("t1");
    world
        .core
        .lead_project(&leader, &LeadProject::default(), world.now_ms)
        .unwrap();
    let id = world.ask("t3", "worker", "Which\nfile?").unwrap();
    world.typed();
    world.reply("t2", id, "Private answer").unwrap();
    assert_eq!(world.typed(), []);
    assert!(
        world
            .core
            .hear_user(&World::agent("t3"))
            .unwrap()
            .is_empty()
    );
    let write = agent_hub_client::WriteToManager {
        directory: PROJECT.into(),
        with: agent_hub_client::Seat::ProjectManager,
        text: "What happened?".into(),
        id: "first".into(),
    };
    world.core.write_to_manager(write, world.now_ms).unwrap();
    let text = world.typed_text();
    assert!(
        text.contains("Since you last heard: worker answered other"),
        "{text}"
    );
    assert!(text.contains(&format!("Which file?\" (history answer-{id})")));
    assert!(text.contains("What happened?"));
    assert!(!text.contains("Private answer"));
    assert!(world.core.hear_user(&leader).unwrap().is_empty());
}

#[test]
fn the_leader_is_not_notified_about_its_own_requests_or_replies() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker")]);
    let leader = World::agent("t1");
    world
        .core
        .lead_project(&leader, &LeadProject::default(), world.now_ms)
        .unwrap();
    for (from, to) in [("t1", "t2"), ("t2", "t1")] {
        let id = world.ask(from, to, "Which file?").unwrap();
        world.typed();
        world.reply(to, id, "Here").unwrap();
    }
    assert!(world.core.hear_user(&leader).unwrap().is_empty());
}

#[test]
fn a_busy_agent_gets_one_task_after_the_other() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker"), ("t3", "other")]);
    world.works("t2");
    let first = world.ask("t1", "worker", "First").unwrap();
    let second = world.ask("t3", "worker", "Second").unwrap();
    assert_eq!(world.typed(), []);
    assert_eq!(world.outcome(first), Outcome::Waiting);

    world.stops("t2");
    assert!(world.typed_text().starts_with("First"));
    // It replies and goes on for a while, which the next task must not disturb.
    world.works("t2");
    world.reply("t2", first, "ok").unwrap();
    assert_eq!(world.typed(), []);
    world.stops("t2");
    assert!(world.typed_text().starts_with("Second"));
    assert_eq!(world.outcome(second), Outcome::Working);
}

#[test]
fn an_agent_that_stops_without_replying_is_reminded_once() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker")]);
    let id = world.ask("t1", "worker", "Build it").unwrap();
    world.typed();
    world.works("t2");
    world.stops("t2");
    assert_eq!(world.typed(), []);
    world.pass(2_000);
    assert!(world.typed_text().contains("still open"));

    world.works("t2");
    world.stops("t2");
    world.pass(2_000);
    assert!(world.reads_screen());
    let screen = "It is built".to_owned();
    world.core.screen_read("t2", screen.clone(), world.now_ms);
    assert_eq!(world.outcome(id), Outcome::NoReply { screen });

    let mut replacement = world.restart_reusing("t2");
    assert!(replacement.reply("t2", id, "Not mine").is_err());

    // Better late than never.
    world.reply("t2", id, "Built").unwrap();
    assert!(matches!(world.outcome(id), Outcome::Answered { .. }));
    assert!(world.reply("t2", id, "Again").is_err());
}

#[test]
fn without_tools_the_screen_is_the_answer() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker")]);
    world.core.tools_disconnected("t2", world.now_ms);
    let id = world.ask("t1", "worker", "Build it").unwrap();
    assert!(world.typed_text().contains("read from your screen"));
    world.works("t2");
    world.stops("t2");
    world.pass(2_000);
    assert!(world.reads_screen());
    // It went on by itself while the screen was read.
    world.works("t2");
    world.core.screen_read("t2", "half".into(), world.now_ms);
    assert_eq!(world.outcome(id), Outcome::Working);
    world.stops("t2");
    world.pass(2_000);
    assert!(world.reads_screen());
}

#[test]
fn an_agent_that_waits_for_the_user_or_another_agent_is_left_alone() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker"), ("t3", "helper")]);
    let outer = world.ask("t1", "worker", "Build it").unwrap();
    world.typed();
    world.works("t2");
    world.update("t2", |record| {
        record.status = Some("blocked".into());
        record.turn = Some(4);
    });
    world.pass(3_600_000);
    assert_eq!(world.typed(), []);
    let request = world.core.request(outer).unwrap().clone();
    assert_eq!(
        world.core.note(&request, world.now_ms),
        "worker is waiting for the user"
    );

    world.works("t2");
    let inner = world.ask("t2", "helper", "Look it up").unwrap();
    assert!(world.typed_text().starts_with("Look it up"));
    world.works("t3");
    world.stops("t2");
    world.pass(3_600_000);
    assert_eq!(world.typed(), []);
    assert_eq!(world.outcome(outer), Outcome::Working);

    world.reply("t3", inner, "Found").unwrap();
    world.pass(1_000);
    assert_eq!(world.typed(), []);
    world.pass(1_000);
    assert!(
        world
            .typed_text()
            .contains("Request 1 from orc is still open")
    );
}

#[test]
fn nobody_can_wait_for_itself() {
    let mut world = World::new(&[("t1", "a"), ("t2", "b"), ("t3", "c")]);
    assert!(world.ask("t1", "a", "Me").is_err());
    world.ask("t1", "b", "Task").unwrap();
    world.ask("t2", "c", "Task").unwrap();
    let error = world.ask("t3", "a", "Task").unwrap_err().to_string();
    assert!(error.contains("both would wait"), "{error}");
    // Two askers of the same agent are no circle.
    world.ask("t1", "c", "Task").unwrap();
}

#[test]
fn agents_only_reach_their_own_project() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker")]);
    world.update("t2", |record| record.cwd = "/projects/other".into());
    let error = world.ask("t1", "worker", "Task").unwrap_err().to_string();
    assert!(
        error.contains("no agent in this project is called worker"),
        "{error}"
    );
    let state = world.core.project_state(Path::new(PROJECT));
    assert_eq!(state.agents.len(), 1);
}

#[test]
fn an_agent_that_ends_fails_its_requests() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker"), ("t3", "other")]);
    let ended = world.ask("t1", "worker", "Task").unwrap();
    world.typed();
    world.core.terminal_ended("t2", End::Finished, world.now_ms);
    let reason = "worker ended before it answered".to_owned();
    assert_eq!(world.outcome(ended), Outcome::Failed { reason });

    // Its program ended, but the shell it was started from is still there.
    world.works("t3");
    let left = world.ask("t1", "other", "Task").unwrap();
    world.update("t3", |record| {
        record.status = None;
        record.foreground = Some(Foreground {
            name: "fish".into(),
            ..Default::default()
        });
    });
    assert_eq!(world.typed(), []);
    assert_eq!(world.outcome(left), Outcome::Waiting);
    world.pass(2_000);
    assert_eq!(world.typed(), []);
    assert!(matches!(world.outcome(left), Outcome::Failed { .. }));
}

#[test]
fn an_agent_that_herdr_brings_back_is_told_what_it_was_doing() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker")]);
    let id = world.ask("t1", "worker", "Task").unwrap();
    world.typed();
    world.works("t2");
    world.core.terminal_lost("t2", world.now_ms);
    world.pass(30_000);
    assert_eq!(world.outcome(id), Outcome::Working);
    let mut record = claude("t2", "worker");
    record.turn = Some(0);
    world.core.terminal_changed(record, world.now_ms);
    assert!(
        world
            .typed_text()
            .contains("Request 1 from orc is still open: Task")
    );

    world.core.terminal_lost("t2", world.now_ms);
    world.pass(1);
    world.pass(60_000);
    assert!(matches!(world.outcome(id), Outcome::Failed { .. }));
}

#[test]
fn nothing_is_typed_twice() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker")]);
    let id = world.ask("t1", "worker", "Task").unwrap();
    world.core.take_effects(world.now_ms);
    world.core.sent("t2", Sent::NotNow, world.now_ms);
    assert_eq!(world.outcome(id), Outcome::Waiting);
    assert_eq!(world.typed(), []);
    world.pass(1_000);
    let sends = world.core.take_effects(world.now_ms);
    assert!(matches!(
        sends.as_slice(),
        [Effect::Send {
            only_if_idle: true,
            ..
        }]
    ));
    // The connection broke: it may have arrived.
    world.core.sent("t2", Sent::Unknown, world.now_ms);
    world.pass(20_000);
    assert_eq!(world.typed(), []);
    assert_eq!(world.outcome(id), Outcome::Working);
    world.pass(10_000);
    assert!(world.reads_screen());

    let id = world.ask("t1", "worker", "Other").unwrap();
    world.core.screen_read("t2", String::new(), world.now_ms);
    world.pass(30_000);
    world.core.take_effects(world.now_ms);
    let reason = "no such terminal".to_owned();
    world
        .core
        .sent("t2", Sent::Refused(reason.clone()), world.now_ms);
    assert_eq!(world.outcome(id), Outcome::Failed { reason });
}

#[test]
fn an_answer_that_nobody_waits_for_is_told_once() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker")]);
    let id = world.ask("t1", "worker", "Task").unwrap();
    world.typed();
    let orc = World::agent("t1");
    world.core.answer_later(&orc, id).unwrap();
    world.works("t1");
    world.reply("t2", id, "The answer").unwrap();
    assert_eq!(world.typed(), []);
    assert!(world.core.is_needed());
    world.stops("t1");
    assert!(world.typed_text().contains("The answer"));
    assert!(!world.core.is_needed());

    world.stops("t2");
    let id = world.ask("t1", "worker", "Task").unwrap();
    world.typed();
    world.core.answer_later(&orc, id).unwrap();
    world.works("t1");
    world.reply("t2", id, "The answer").unwrap();
    // It looked by itself before it could be told.
    world.core.looked_at(id);
    world.stops("t1");
    assert_eq!(world.typed(), []);
}

#[test]
fn whoever_forgot_it_hears_what_they_asked_and_what_waits_for_them() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker"), ("t3", "other")]);
    let recall = |world: &World, address: &str| {
        let parts = world.core.recall(&World::agent(address), world.now_ms);
        parts.unwrap().join("\n\n")
    };
    assert_eq!(recall(&world, "t1"), "");
    let first = world.ask("t1", "worker", "Fix the\n  footer").unwrap();
    let second = world.ask("t3", "worker", "Check the header").unwrap();
    world.typed();
    world.works("t2");

    let asker = recall(&world, "t1");
    let its = format!("- Request {first}: \"Fix the footer\" (worker is working on it)");
    assert!(asker.contains(&its), "{asker}");
    assert!(!asker.contains("header"), "{asker}");
    let worker = recall(&world, "t2");
    assert!(worker.starts_with("Fix the\n  footer"), "{worker}");
    let next = format!("- Request {second} from other: \"Check the header\"");
    assert!(worker.contains(&next), "{worker}");
    assert!(!worker.contains(&format!("- Request {first}")), "{worker}");

    world.reply("t2", first, "ok").unwrap();
    assert_eq!(recall(&world, "t1"), "");
}

#[test]
fn whoever_leads_sees_the_answers_to_others_and_takes_none_away() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker"), ("t3", "other")]);
    let (orc, other) = (World::agent("t1"), World::agent("t3"));
    let id = world.ask("t3", "worker", "Task").unwrap();
    world.typed();
    world.core.answer_later(&other, id).unwrap();
    assert!(world.core.request_to_show(&orc, id, world.now_ms).is_err());

    // Nobody led before, so the user is not asked.
    let asked = world
        .core
        .lead_project(&orc, &LeadProject::default(), world.now_ms)
        .unwrap();
    assert_eq!(asked, None);
    let shown = |world: &World, who| world.core.request_to_show(who, id, world.now_ms);
    let open = shown(&world, &orc).unwrap_err().to_string();
    assert!(open.contains("of other has no answer yet"), "{open}");
    assert_eq!(shown(&world, &other).unwrap(), Shown::ToAsker);
    world.works("t3");
    world.reply("t2", id, "The answer").unwrap();
    assert_eq!(shown(&world, &orc).unwrap(), Shown::ToLeader);
    // Only the asker can put it off.
    assert!(world.core.answer_later(&orc, id).is_err());
    world.stops("t3");
    assert!(world.typed_text().contains("The answer"));
}

#[test]
fn a_new_hub_goes_on_with_the_requests_of_the_last_one() {
    let agents = [("t1", "orc"), ("t2", "worker"), ("t3", "other")];
    let mut world = World::new(&agents);
    let working = world.ask("t1", "worker", "Working").unwrap();
    let waiting = world.ask("t1", "worker", "Waiting").unwrap();
    world.typed();
    world.works("t2");
    let mut requests = world.core.requests.values().cloned().collect::<Vec<_>>();
    let mut starting = requests[1].clone();
    starting.request.id = RequestId(9);
    starting.request.to.address = None;
    requests.push(starting);

    let mut world = World::with_requests(&agents, requests);
    assert!(matches!(
        world.outcome(RequestId(9)),
        Outcome::Failed { .. }
    ));
    assert_eq!(world.typed(), []);
    world.reply("t2", working, "ok").unwrap();
    assert!(world.typed_text().starts_with("Waiting"));
    assert_eq!(world.outcome(waiting), Outcome::Working);
    assert_eq!(world.ask("t3", "orc", "New").unwrap(), RequestId(10));
}

#[test]
fn a_reused_terminal_gets_neither_the_current_task_nor_the_queue() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker")]);
    let working = world.ask("t1", "worker", "Working").unwrap();
    world.typed();
    let waiting = world.ask("t1", "worker", "Waiting").unwrap();
    world
        .core
        .answer_later(&World::agent("t1"), working)
        .unwrap();

    let mut world = world.restart_reusing("t2");
    let sent = world.typed();
    assert!(
        matches!(sent.as_slice(), [message] if message.address == "t1" && message.text.contains("list_agents"))
    );
    assert!(world.core.terminals["t2"].current.is_none());
    assert!(
        world
            .core
            .recall(&World::agent("t2"), world.now_ms)
            .unwrap()
            .is_empty()
    );
    for id in [working, waiting] {
        assert!(matches!(world.outcome(id), Outcome::Failed { .. }));
        assert!(world.reply("t2", id, "mine").is_err());
    }
}

#[test]
fn a_reused_asker_gets_neither_a_saved_answer_nor_a_later_one() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker"), ("t3", "other")]);
    let asker = World::agent("t1");
    let answered = world.ask("t1", "worker", "First").unwrap();
    let open = world.ask("t1", "other", "Second").unwrap();
    world.typed();
    world.works("t1");
    for id in [answered, open] {
        world.core.answer_later(&asker, id).unwrap();
    }
    world.reply("t2", answered, "First answer").unwrap();

    let mut world = world.restart_reusing("t1");
    world.stops("t1");
    assert!(world.core.recall(&asker, world.now_ms).unwrap().is_empty());
    assert!(world.core.answer_later(&asker, open).is_err());
    world.reply("t3", open, "Second answer").unwrap();
    assert_eq!(world.typed(), []);
    for id in [answered, open] {
        assert_eq!(world.core.requests[&id].delivery, Delivery::None);
        assert!(world.core.request_of(&asker, id).is_err());
        assert!(matches!(world.outcome(id), Outcome::Answered { .. }));
    }
    let leader = World::agent("t2");
    world
        .core
        .lead_project(&leader, &LeadProject::default(), world.now_ms)
        .unwrap();
    assert_eq!(
        world
            .core
            .request_to_show(&leader, answered, world.now_ms)
            .unwrap(),
        Shown::ToLeader
    );
}

#[test]
fn a_running_hub_discards_old_messages_when_herdr_reuses_an_address() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker"), ("t3", "other")]);
    let current = world.ask("t1", "worker", "Working").unwrap();
    world.typed();
    world.works("t2");
    let queued = world.ask("t1", "worker", "Next").unwrap();
    let asked = world.ask("t2", "other", "Look").unwrap();
    world.typed();
    world.core.answer_later(&World::agent("t2"), asked).unwrap();
    world.reply("t3", asked, "Private answer").unwrap();

    world.core.herdr_disconnected();
    let mut worker = claude("t2", "worker");
    worker.created_ms = world.now_ms;
    let records = vec![claude("t1", "orc"), worker, claude("t3", "other")];
    world.core.herdr_connected(records, world.now_ms);
    assert_eq!(world.typed(), []);
    for id in [current, queued] {
        assert!(matches!(world.outcome(id), Outcome::Failed { .. }));
    }
    assert_eq!(world.core.requests[&asked].delivery, Delivery::None);
    assert!(matches!(world.outcome(asked), Outcome::Answered { .. }));
}

#[test]
fn only_the_starter_or_the_user_stops_an_agent() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker"), ("t3", "other")]);
    world.update("t2", |record| record.parent = Some("t1".into()));
    assert!(world.core.stop(&World::agent("t3"), "worker").is_err());
    world.core.stop(&World::agent("t1"), "worker").unwrap();
    world.core.stop(&Caller::Editor, "t2").unwrap();
    let effects = world.core.take_effects(world.now_ms);
    let ends = effects
        .iter()
        .filter(|effect| matches!(effect, Effect::End(_)))
        .collect::<Vec<_>>();
    assert_eq!(ends, [&Effect::End("t2".into()), &Effect::End("t2".into())]);
}

#[test]
fn an_assistant_without_a_terminal_can_ask_and_look() {
    let mut world = World::new(&[("t2", "worker")]);
    let manager = Caller::Assistant {
        name: "Manager".into(),
        directory: PROJECT.into(),
        chat: None,
    };
    let ask = Ask {
        agent: "worker".into(),
        task: "Task".into(),
    };
    let id = world.core.ask(&manager, ask, world.now_ms).unwrap().id;
    assert!(world.typed_text().contains("from Manager"));
    world.reply("t2", id, "ok").unwrap();
    assert!(world.core.request_of(&manager, id).is_ok());
    assert!(world.core.request_of(&World::agent("t2"), id).is_err());
}

#[test]
fn only_recent_finished_requests_stay_in_memory() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker")]);
    world.works("t1");
    let pending = world.ask("t1", "worker", "First").unwrap();
    world.typed();
    world
        .core
        .answer_later(&World::agent("t1"), pending)
        .unwrap();
    world.works("t2");
    world.reply("t2", pending, "Kept until delivered").unwrap();
    world.stops("t2");
    for _ in 0..SavedRequest::RECENT + 3 {
        let id = world.ask("t1", "worker", "Task").unwrap();
        world.typed();
        world.works("t2");
        world.reply("t2", id, "ok").unwrap();
        world.stops("t2");
    }
    assert_eq!(world.core.requests.len(), SavedRequest::RECENT + 1);
    assert!(world.core.request(RequestId(3)).is_none());
    world.stops("t1");
    assert!(world.typed_text().contains("Kept until delivered"));
    assert_eq!(world.core.requests.len(), SavedRequest::RECENT);
    assert!(world.core.request(pending).is_none());
    let state = world.core.project_state(Path::new(PROJECT));
    assert_eq!(state.requests.len(), SavedRequest::RECENT);
}

#[test]
fn nothing_is_typed_into_a_question_and_the_user_is_needed() {
    let mut world = World::new(&[("t1", "orc"), ("t2", "worker")]);
    let id = world.ask("t1", "worker", "Task").unwrap();
    world.core.take_effects(world.now_ms);
    world.core.sent("t2", Sent::Question, world.now_ms);
    assert_eq!(world.outcome(id), Outcome::Waiting);
    assert_eq!(world.core.terminals["t2"].need, Some(Need::Screen));
    assert_eq!(world.typed(), []);
    // The user answered it, so the next look finds none.
    world.pass(3_000);
    assert!(world.typed_text().starts_with("Task"));
    assert_eq!(world.core.terminals["t2"].need, None);
}
