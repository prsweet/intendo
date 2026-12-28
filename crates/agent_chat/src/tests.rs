use std::path::Path;

use agent_hub_client::{
    Agent, BeingWritten, ChatMessage, MessageId, MessageState, Party, ProjectState, Speaker,
    WriteToManager,
};
use agent_hub_store::{AgentHubStore, test_hub::TestHub};
use editor::actions::Newline;
use gpui::{KeyBinding, ListOffset, ListState, TestAppContext, VisualTestContext, size};
use serde_json::json;

use super::*;

struct Chat<'a> {
    project: Entity<ProjectAgents>,
    view: Entity<AgentChat>,
    hub: TestHub,
    cx: &'a mut VisualTestContext,
}

impl<'a> Chat<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        let (project, hub) = cx.update(|cx| {
            let settings = settings::SettingsStore::test(cx);
            cx.set_global(settings);
            release_channel::init(semver::Version::new(0, 0, 0), cx);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
            editor::init(cx);
            cx.bind_keys([
                KeyBinding::new("enter", Confirm, None),
                KeyBinding::new("shift-enter", Newline, None),
                KeyBinding::new("up", MoveUp, None),
            ]);
            AgentHubStore::init_test(cx);
            let store = AgentHubStore::try_global(cx).unwrap();
            let project = store.update(cx, |store, cx| store.project(Path::new("/shop"), cx));
            project.update(cx, |project, cx| {
                project.set_state(Some(ProjectState::default()), cx)
            });
            (project, TestHub::init(cx))
        });
        let (view, cx) = cx.add_window_view(|window, cx| {
            AgentChat::new(project.clone(), Seat::ProjectManager, window, cx)
        });
        cx.simulate_resize(size(px(540.), px(520.)));
        view.update_in(cx, |chat, window, cx| {
            window.focus(&chat.focus_handle(cx), cx)
        });
        cx.run_until_parked();
        Self {
            project,
            view,
            hub,
            cx,
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut ProjectState)) {
        self.project.update(self.cx, |project, cx| {
            let mut state = project.state().unwrap().clone();
            change(&mut state);
            project.set_state(Some(state), cx);
        });
    }

    fn answer(&self, message: &ChatMessage) {
        let reply = json!(message);
        self.hub.answer(move |_| Ok(reply.clone()));
    }

    fn only_call(&self) -> WriteToManager {
        let calls = self.hub.take_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "chat.write");
        serde_json::from_value(calls[0].1.clone()).unwrap()
    }

    fn input(&self) -> String {
        self.view
            .read_with(self.cx, |chat, cx| chat.editor.read(cx).text(cx))
    }

    fn list(&self) -> ListState {
        self.view
            .read_with(self.cx, |chat, _| chat.transcript.list.clone())
    }

    fn row(&self, index: usize) -> Entity<markdown::Markdown> {
        self.view
            .read_with(self.cx, |chat, _| chat.transcript.text(index).clone())
    }

    fn press(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.cx.run_until_parked();
    }

    fn click_choice(&mut self, selector: &'static str) {
        let bounds = self.cx.debug_bounds(selector).unwrap();
        self.cx
            .simulate_click(bounds.center(), gpui::Modifiers::default());
        self.cx.run_until_parked();
    }
}

fn user(id: u64, text: &str) -> ChatMessage {
    ChatMessage {
        id: MessageId(id),
        with: Seat::ProjectManager,
        at_ms: id,
        text: text.into(),
        from: Speaker::User {
            state: MessageState::Given,
            is_command: is_command(text),
        },
    }
}

fn answer(id: u64, text: &str) -> ChatMessage {
    ChatMessage {
        from: Speaker::Manager {
            who: Party {
                address: Some("t1".into()),
                name: "Mira".into(),
            },
        },
        ..user(id, text)
    }
}

fn writing(text: &str) -> BeingWritten {
    BeingWritten {
        with: Seat::ProjectManager,
        text: text.into(),
    }
}

#[gpui::test]
fn the_local_message_appears_before_the_reply_and_only_once(cx: &mut TestAppContext) {
    let mut chat = Chat::new(cx);
    let sent = user(1, "Check the cart");
    chat.answer(&sent);
    chat.cx.simulate_input(&sent.text);
    chat.view.update_in(chat.cx, |chat, window, cx| {
        chat.send(window, cx);
        chat.send(window, cx);
    });
    assert_eq!(chat.list().item_count(), 1);
    let local = chat.row(0);
    assert_eq!(
        local.read_with(chat.cx, |text, _| text.source().to_string()),
        sent.text
    );
    chat.change(|state| state.chat.push(sent));
    assert_eq!(chat.list().item_count(), 1);
    chat.cx.run_until_parked();
    assert_eq!(chat.only_call().text, "Check the cart");
    assert_eq!(chat.list().item_count(), 1);
    assert_eq!(local.entity_id(), chat.row(0).entity_id());
    assert!(chat.input().is_empty());
}

#[gpui::test]
fn a_reply_before_the_watcher_and_identical_messages_keep_their_ids(cx: &mut TestAppContext) {
    let mut chat = Chat::new(cx);
    let first = user(1, "Again");
    let second = user(2, "Again");
    chat.answer(&first);
    chat.cx.simulate_input("Again");
    chat.press("enter");
    let first_call = chat.only_call();
    assert!(!first_call.id.is_empty());
    assert_eq!(chat.list().item_count(), 1);
    chat.answer(&second);
    chat.press("up");
    assert_eq!(chat.input(), "Again");
    chat.press("enter");
    assert_ne!(first_call.id, chat.only_call().id);
    assert_eq!(chat.list().item_count(), 2);
    chat.change(|state| state.chat = vec![first, second]);
    assert_eq!(chat.list().item_count(), 2);
}

#[gpui::test]
fn a_failure_restores_the_draft_and_retry_reuses_the_id(cx: &mut TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.hub.answer(|_| anyhow::bail!("Connection lost"));
    chat.cx.simulate_input("First");
    chat.press("shift-enter");
    chat.cx.simulate_input("Second");
    assert!(chat.hub.take_calls().is_empty());
    chat.press("enter");
    let failed = chat.only_call();
    assert_eq!(failed.text, "First\nSecond");
    assert_eq!(chat.input(), failed.text);
    assert_eq!(chat.list().item_count(), 0);
    assert!(chat.cx.debug_bounds("chat-send-error").is_some());
    chat.view.read_with(chat.cx, |chat, cx| {
        assert!(
            chat.draft
                .read(cx)
                .failure()
                .unwrap()
                .contains("Connection lost")
        );
    });
    chat.answer(&user(1, &failed.text));
    chat.press("enter");
    assert_eq!(chat.only_call(), failed);
    assert!(chat.cx.debug_bounds("chat-send-error").is_none());
    assert_eq!(chat.list().item_count(), 1);
}

#[gpui::test]
fn retrying_does_not_send_a_newer_draft_with_the_failed_message(cx: &mut TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.hub.answer(|_| anyhow::bail!("Connection lost"));
    chat.cx.simulate_input("Check the cart");
    chat.view
        .update_in(chat.cx, |chat, window, cx| chat.send(window, cx));
    chat.view.update_in(chat.cx, |chat, window, cx| {
        chat.set_input("And the receipt".into(), window, cx);
    });
    chat.cx.run_until_parked();
    let failed = chat.only_call();
    assert_eq!(chat.input(), failed.text);
    chat.answer(&user(1, &failed.text));
    chat.press("enter");
    assert_eq!(chat.only_call(), failed);
    assert_eq!(chat.input(), "And the receipt");
}

#[gpui::test]
fn live_text_grows_in_place_and_the_final_answer_replaces_it(cx: &mut TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.change(|state| state.writing.push(writing("Looking")));
    chat.cx.run_until_parked();
    let live = chat.row(0);
    chat.change(|state| state.writing = vec![writing("Looking at **shipping**")]);
    chat.cx.run_until_parked();
    assert_eq!(live.entity_id(), chat.row(0).entity_id());
    assert_eq!(
        live.read_with(chat.cx, |markdown, _| markdown.source().to_string()),
        "Looking at **shipping**"
    );
    chat.change(|state| state.chat.push(answer(1, "All eight checks passed.")));
    chat.cx.run_until_parked();
    assert_eq!(chat.list().item_count(), 1);
    assert_eq!(live.entity_id(), chat.row(0).entity_id());
    chat.change(|state| state.writing.clear());
    chat.cx.run_until_parked();
    assert_eq!(chat.list().item_count(), 1);
    assert_eq!(live.entity_id(), chat.row(0).entity_id());
    assert_eq!(
        live.read_with(chat.cx, |markdown, _| markdown
            .parsed_markdown_snapshot()
            .source
            .to_string()),
        "All eight checks passed."
    );
}

#[gpui::test]
fn reading_earlier_messages_pauses_following_during_a_reply(cx: &mut TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.change(|state| {
        state.chat = (1..=300)
            .map(|id| answer(id, &format!("Result {id}")))
            .collect();
        state.writing.push(writing("Starting"));
    });
    chat.cx.run_until_parked();
    let list = chat.list();
    assert_eq!(list.item_count(), 301);
    assert!(list.is_following_tail());
    let anchor = ListOffset {
        item_ix: 104,
        offset_in_item: px(3.),
    };
    list.scroll_to(anchor);
    chat.view.update(chat.cx, |_, cx| cx.notify());
    chat.cx.run_until_parked();
    assert_eq!(list.logical_scroll_top(), anchor);
    chat.change(|state| state.writing = vec![writing("Starting a longer answer")]);
    chat.cx.run_until_parked();
    assert_eq!(list.logical_scroll_top(), anchor);
    chat.change(|state| {
        state.writing.clear();
        state.chat.push(answer(301, "Done"));
        state.chat.remove(0);
    });
    chat.cx.run_until_parked();
    assert_eq!(
        list.logical_scroll_top(),
        ListOffset {
            item_ix: 103,
            ..anchor
        }
    );
    assert!(!list.is_following_tail());
}

#[gpui::test]
fn a_command_opens_the_terminal_and_a_delivery_receipt_is_not_work(cx: &mut TestAppContext) {
    let mut chat = Chat::new(cx);
    let mut events = chat.cx.events::<AgentChatEvent, _>(&chat.view);
    chat.answer(&user(1, "/model"));
    chat.cx.simulate_input("/model");
    chat.press("enter");
    assert_eq!(events.try_recv().unwrap(), AgentChatEvent::OpenTerminal);
    assert_eq!(chat.only_call().text, "/model");
    assert!(chat.cx.debug_bounds("chat-stop").is_none());
    chat.change(|state| {
        state.agents.push(Agent {
            seat: Some(Seat::ProjectManager),
            status: AgentStatus::Working,
            ..Agent::default()
        })
    });
    chat.cx.run_until_parked();
    let stop = chat.cx.debug_bounds("chat-stop").unwrap();
    chat.cx
        .simulate_click(stop.center(), gpui::Modifiers::default());
    chat.cx.run_until_parked();
    assert_eq!(events.try_recv().unwrap(), AgentChatEvent::Stop);
}

#[gpui::test]
fn a_new_view_for_the_same_manager_recovers_the_unsent_draft(cx: &mut TestAppContext) {
    let chat = Chat::new(cx);
    chat.cx.simulate_input("Keep this draft");
    let project = chat.project;
    drop(chat.view);
    chat.cx.replace_root_view(|_, _| gpui::Empty);
    chat.cx.run_until_parked();
    let next = chat
        .cx
        .replace_root_view(|window, cx| AgentChat::new(project, Seat::ProjectManager, window, cx));
    assert_eq!(
        next.read_with(chat.cx, |chat, cx| chat.editor.read(cx).text(cx)),
        "Keep this draft"
    );
}

#[gpui::test]
fn sending_while_the_manager_writes_keeps_the_live_row(cx: &mut TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.change(|state| {
        state.writing.push(writing("Checking the cart"));
        state.agents.push(Agent {
            seat: Some(Seat::ProjectManager),
            status: AgentStatus::Working,
            ..Agent::default()
        });
    });
    chat.cx.run_until_parked();
    let live = chat.row(0);
    let mut queued = user(1, "Check shipping too");
    queued.from = Speaker::User {
        state: MessageState::Waiting,
        is_command: false,
    };
    chat.answer(&queued);
    chat.cx.simulate_input(&queued.text);
    chat.press("enter");
    assert_eq!(chat.only_call().text, queued.text);
    assert_eq!(chat.list().item_count(), 2);
    assert_eq!(chat.row(1).entity_id(), live.entity_id());
    chat.change(|state| state.chat.push(queued));
    assert_eq!(chat.row(1).entity_id(), live.entity_id());
    chat.change(|state| {
        state.writing.clear();
        state.chat.push(answer(2, "The cart works."));
    });
    chat.cx.run_until_parked();
    assert_eq!(chat.list().item_count(), 2);
    assert_eq!(chat.row(1).entity_id(), live.entity_id());
}

#[gpui::test]
fn a_finished_paragraph_stays_parsed_as_the_next_one_arrives(cx: &mut TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.change(|state| state.writing.push(writing("First paragraph.")));
    chat.cx.run_until_parked();
    let first = chat.row(0);
    let parsed = first.read_with(chat.cx, |text, _| text.parsed_markdown_snapshot());
    let complete = "First paragraph.\n\nSecond paragraph.";
    chat.change(|state| state.writing = vec![writing("First paragraph.\n\nSecond")]);
    chat.cx.run_until_parked();
    chat.change(|state| state.writing = vec![writing(complete)]);
    chat.cx.run_until_parked();
    first.read_with(chat.cx, |text, _| {
        assert!(std::sync::Arc::ptr_eq(
            &parsed,
            &text.parsed_markdown_snapshot()
        ));
    });
    chat.change(|state| {
        state.writing.clear();
        state.chat.push(answer(1, complete));
    });
    chat.cx.run_until_parked();
    assert_eq!(
        first.read_with(chat.cx, |text, _| text
            .parsed_markdown_snapshot()
            .source
            .to_string()),
        complete
    );
}

const QUESTION: &str = "Use the test store?\n\n- [ ] Yes\n- [ ] Keep it local";

#[gpui::test]
fn a_choice_sends_only_its_words_and_leaves_the_draft_alone(cx: &mut TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.change(|state| state.chat.push(answer(1, QUESTION)));
    chat.cx.run_until_parked();
    assert_eq!(
        chat.row(0)
            .read_with(chat.cx, |text, _| text.source().to_string()),
        "Use the test store?"
    );
    assert!(chat.cx.debug_bounds("chat-choice-1").is_some());
    chat.cx.simulate_input("Another thought");
    chat.answer(&user(2, "Yes"));
    chat.click_choice("chat-choice-0");
    assert_eq!(chat.only_call().text, "Yes");
    assert_eq!(chat.input(), "Another thought");
    assert!(chat.cx.debug_bounds("chat-choice-0").is_none());
    assert_eq!(
        chat.row(0)
            .read_with(chat.cx, |text, _| text.source().to_string()),
        QUESTION
    );
}

#[gpui::test]
fn an_old_question_is_a_list_and_cannot_send_a_stale_choice(cx: &mut TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.change(|state| state.chat.push(answer(1, QUESTION)));
    chat.cx.run_until_parked();
    chat.change(|state| state.chat.push(answer(2, "The store is offline.")));
    chat.cx.run_until_parked();
    assert!(chat.cx.debug_bounds("chat-choice-0").is_none());
    assert_eq!(
        chat.row(0)
            .read_with(chat.cx, |text, _| text.source().to_string()),
        QUESTION
    );
    chat.change(|state| state.chat.push(answer(3, QUESTION)));
    chat.cx.run_until_parked();
    chat.view.update_in(chat.cx, |chat, window, cx| {
        chat.choose(MessageId(1), 0, window, cx);
    });
    assert!(chat.hub.take_calls().is_empty());
    chat.answer(&user(4, "Something else"));
    chat.cx.simulate_input("Something else");
    chat.press("enter");
    assert!(chat.cx.debug_bounds("chat-choice-0").is_none());
    assert_eq!(
        chat.row(2)
            .read_with(chat.cx, |text, _| text.source().to_string()),
        QUESTION
    );
}

#[gpui::test]
fn a_failed_choice_can_be_retried_with_the_same_id(cx: &mut TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.change(|state| state.chat.push(answer(1, QUESTION)));
    chat.cx.run_until_parked();
    chat.cx.simulate_input("Keep this draft");
    chat.hub.answer(|_| anyhow::bail!("Connection lost"));
    chat.click_choice("chat-choice-1");
    let failed = chat.only_call();
    assert_eq!(failed.text, "Keep it local");
    assert_eq!(chat.input(), failed.text);
    chat.answer(&user(2, &failed.text));
    chat.click_choice("chat-choice-1");
    assert_eq!(chat.only_call(), failed);
    assert_eq!(chat.input(), "Keep this draft");
    assert!(chat.cx.debug_bounds("chat-choice-1").is_none());
}
