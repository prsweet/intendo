//! Chats of a CLI that runs all of them in one service, so that no call says from which
//! terminal it comes.

use agent_hub_client::{AnswerPermission, Chat, RequestNumber, Seat};

use super::*;

/// `t1` has tools of its own. The service answers for the others.
fn world() -> World {
    let mut world = World::new(&[("t1", "orc"), ("t2", "maker"), ("t3", "tester")]);
    for address in ["t2", "t3"] {
        world.core.tools_disconnected(address, world.now_ms);
    }
    world
}

fn chat(conversation: Option<&str>) -> Chat {
    Chat {
        program: "service".into(),
        conversation: conversation.map(str::to_owned),
    }
}

impl World {
    /// Who the hub takes the caller for.
    fn known_as(&self, conversation: &str) -> Caller {
        let service = Caller::Assistant {
            name: "claude-code".into(),
            directory: PROJECT.into(),
            chat: None,
        };
        self.core
            .caller_of_chat(service, Some(chat(Some(conversation))))
    }

    fn is_unknown(&self, conversation: &str) -> bool {
        matches!(self.known_as(conversation), Caller::Assistant { .. })
    }

    /// Answers as the hub lets a chat of the service do it.
    fn reply_from(&mut self, conversation: &str, number: &str) -> Result<Request> {
        let number = number.parse::<RequestNumber>()?;
        let caller = self.known_as(conversation);
        let shown = chat(Some(conversation));
        self.core.recognise(&caller, &shown, &number);
        let caller = self.known_as(conversation);
        self.core.reply(
            &caller,
            Reply {
                id: number,
                text: "Done".into(),
                ..Default::default()
            },
            self.now_ms,
        )
    }

    fn ask_from(&mut self, conversation: &str, agent: &str) -> RequestId {
        let ask = Ask {
            agent: agent.into(),
            task: "Look".into(),
        };
        let caller = self.known_as(conversation);
        self.core.ask(&caller, ask, self.now_ms).unwrap().id
    }

    /// Has it asked once it is done with the last request, and returns the number that was
    /// typed into its terminal.
    fn number_typed_to(&mut self, address: &str) -> String {
        self.works(address);
        self.stops(address);
        self.core.take_effects(self.now_ms);
        self.ask("t1", address, "Build it").unwrap();
        let text = self.typed_text();
        let (_, number) = text.split_once("(Request ").unwrap();
        let (number, _) = number.split_once(' ').unwrap();
        number.to_owned()
    }
}

#[test]
fn only_the_chat_that_got_the_message_is_known_by_its_answer() {
    let mut world = world();
    let to_maker = world.number_typed_to("t2");
    let to_tester = world.number_typed_to("t3");
    let (id, letters) = to_maker.split_once('-').unwrap();
    let (_, others) = to_tester.split_once('-').unwrap();
    // Everybody can see the number in `list_agents`.
    for wrong in [id.to_owned(), format!("{id}-{others}"), "9-abcd".into()] {
        assert!(world.reply_from("one", &wrong).is_err(), "{wrong}");
        assert!(world.is_unknown("one"));
    }
    assert_ne!(letters, others);

    let answered = world.reply_from("one", &to_maker).unwrap();
    assert!(matches!(answered.outcome, Outcome::Answered { .. }));
    assert_eq!(world.known_as("one"), World::agent("t2"));
    assert!(world.is_unknown("two"));
    let id = world.ask_from("one", "orc");
    let request = world.core.request(id).unwrap();
    assert_eq!(request.from.name, "maker");
    assert_eq!(request.from.address.as_deref(), Some("t2"));
    world.reply("t1", id, "Fine").unwrap();

    // It says who it is itself, but the letters stay, in case another chat is opened there.
    world.core.tools_connected("t2", world.now_ms);
    let next = world.number_typed_to("t2");
    assert!(next.contains('-'), "{next}");
    let (plain, _) = next.split_once('-').unwrap();
    world.reply_from("one", plain).unwrap();
}

#[test]
fn a_chat_without_a_conversation_can_answer_but_stays_unknown() {
    let mut world = world();
    let number = world.number_typed_to("t2");
    let number = number.parse::<RequestNumber>().unwrap();
    let service = |cli: &str| Caller::Assistant {
        name: cli.into(),
        directory: "/elsewhere".into(),
        chat: Some(chat(None)),
    };
    let caller = service("claude-code");
    world.core.recognise(&caller, &chat(None), &number);
    assert!(world.core.hub.chats.is_empty());
    let mut reply = |cli: &str| {
        let number = number.clone();
        let caller = service(cli);
        world.core.reply(
            &caller,
            Reply {
                id: number,
                text: "Done".into(),
                ..Default::default()
            },
            world.now_ms,
        )
    };
    assert!(reply("OpenCode").is_err());
    assert!(reply("claude-code").is_ok());
}

#[test]
fn an_answer_can_come_before_the_message_is_known_to_have_arrived() {
    let mut world = world();
    let id = world.ask("t1", "maker", "Build it").unwrap();
    let number = world.core.number_for("t2", id).unwrap().to_string();
    assert_eq!(world.outcome(id), Outcome::Waiting);
    world.reply_from("one", &number).unwrap();
    assert_eq!(world.known_as("one"), World::agent("t2"));
    // Whoever repeats it before that is known is not the chat.
    assert!(world.reply_from("two", &number).is_err());
    assert_eq!(world.known_as("one"), World::agent("t2"));
}

#[test]
fn what_a_chat_asked_before_it_was_known_is_its_own() {
    let mut world = world();
    let asked = world.ask_from("one", "orc");
    let one = world.known_as("one");
    assert!(world.core.request_of(&one, asked).is_ok());
    let two = world.known_as("two");
    assert!(world.core.request_of(&two, asked).is_err());

    let number = world.number_typed_to("t2");
    world.reply_from("one", &number).unwrap();
    let one = world.known_as("one");
    assert!(world.core.request_of(&one, asked).is_ok());
    assert!(world.core.request_of(&two, asked).is_err());
    // From now on there is a terminal that the answer can be brought to.
    world.works("t2");
    world.stops("t2");
    world.core.take_effects(world.now_ms);
    world.reply("t1", asked, "Fine").unwrap();
    assert!(world.typed().iter().any(|typed| {
        typed.address == "t2" && typed.text.contains(&format!("answered request {asked}"))
    }));
}

#[test]
fn a_broken_wait_without_a_terminal_leaves_the_answer_for_its_number() {
    let mut world = world();
    let id = world.ask_from("one", "orc");
    world.typed();
    world.core.wait_started(id);
    world.reply("t1", id, "Fine").unwrap();
    world.core.wait_broke(id, world.now_ms);
    world.pass(40_000);
    assert!(world.typed().is_empty());
    assert_eq!(world.core.requests[&id].delivery, Delivery::None);
    let caller = world.known_as("one");
    assert!(
        world
            .core
            .request_of(&caller, id)
            .unwrap()
            .report()
            .contains("Fine")
    );
}

#[test]
fn finding_the_chat_of_a_waiting_asker_does_not_send_a_second_answer() {
    let mut world = world();
    let id = world.ask_from("one", "orc");
    world.core.wait_started(id);
    let number = world.number_typed_to("t2");
    world.reply_from("one", &number).unwrap();
    world.works("t2");
    world.stops("t2");
    world.typed();
    world.reply("t1", id, "Fine").unwrap();
    assert!(world.typed().is_empty());
    let caller = world.known_as("one");
    assert!(
        world
            .core
            .request_of(&caller, id)
            .unwrap()
            .report()
            .contains("Fine")
    );
}

#[test]
fn another_chat_opened_in_a_terminal_takes_its_place() {
    let mut world = world();
    let number = world.number_typed_to("t2");
    world.reply_from("one", &number).unwrap();
    let number = world.number_typed_to("t2");
    world.reply_from("two", &number).unwrap();
    assert_eq!(world.known_as("two"), World::agent("t2"));
    assert!(world.is_unknown("one"));

    // A late answer only shows which chat was there once.
    let late = world.number_typed_to("t2");
    world.works("t2");
    world.stops("t2");
    world.pass(2_000);
    assert!(world.reads_screen());
    let screen = "Nothing yet".to_owned();
    world.core.screen_read("t2", screen, world.now_ms);
    let next = world.number_typed_to("t2");
    world.reply_from("three", &next).unwrap();
    assert!(world.reply_from("two", &late).is_ok());
    assert_eq!(world.known_as("three"), World::agent("t2"));

    // The user goes on with the second one in the other terminal.
    let number = world.number_typed_to("t3");
    world.reply_from("two", &number).unwrap();
    assert_eq!(world.known_as("two"), World::agent("t3"));

    // It answers in the new terminal what it was asked in the old one.
    let before = world.number_typed_to("t2");
    let number = world.number_typed_to("t3");
    world.reply_from("two", &number).unwrap();
    assert!(world.reply_from("two", &before).is_ok());

    // Another CLI runs there now, and the service goes on without a terminal.
    let number = world.number_typed_to("t2");
    world.reply_from("three", &number).unwrap();
    let codex = |record: &mut TerminalRecord| {
        record.foreground.as_mut().unwrap().name = "codex".into();
    };
    world.update("t2", codex);
    assert!(world.is_unknown("three"));

    world.update("t3", |record| record.created_ms += 1);
    assert!(world.is_unknown("two"));
    let records = vec![claude("t1", "orc"), claude("t2", "maker")];
    world.core.herdr_connected(records, world.now_ms);
    let shown_in = world.core.hub.chats.keys().collect::<Vec<_>>();
    assert_eq!(shown_in, ["t2"]);
}

#[test]
fn an_answer_never_changes_which_chat_leads() {
    let mut world = world();
    let number = world.number_typed_to("t2");
    world.reply_from("one", &number).unwrap();
    world.core.tools_connected("t2", world.now_ms);
    let caller = world.known_as("one");
    let call = LeadProject::default();
    let lead = world.core.lead_project(&caller, &call, world.now_ms);
    // Only the user can say for certain which chat they look at.
    assert!(lead.unwrap().unwrap().contains("do not lead yet"));
    let id = *world.core.permissions.keys().next().unwrap();
    let yes = AnswerPermission { id, allow: true };
    world.core.answer_permission(yes, world.now_ms).unwrap();
    assert_eq!(world.core.seat_of("t2"), Some(Seat::ProjectManager));

    let number = world.number_typed_to("t2");
    assert!(world.reply_from("two", &number).is_ok());
    assert!(world.is_unknown("two"));
    let number = world.number_typed_to("t3");
    assert!(world.reply_from("one", &number).is_ok());
    assert_eq!(world.known_as("one"), World::agent("t2"));

    // Nor does it where a chat with tools of its own led, and has ended.
    world.core.speaks_for_itself("t2");
    world.core.tools_disconnected("t2", world.now_ms);
    let number = world.number_typed_to("t2");
    assert!(world.reply_from("two", &number).is_ok());
    assert!(world.is_unknown("two"));
}
