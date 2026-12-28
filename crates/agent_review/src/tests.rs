use std::path::Path;
use std::sync::Arc;

use agent_hub_client::{
    BranchState, Party, ProjectState, Role, Seat, Spent, Standing, StepId, StepState, Used,
};
use agent_hub_store::{UnfinishedWork, test_hub::TestHub};
use db::kvp::KeyValueStore;
use git::Oid;
use git::blame::{Blame, BlameEntry};
use git::repository::repo_path;
use gpui::{Focusable as _, KeyBinding, Modifiers, TestAppContext, VisualTestContext, px, size};
use plan_view::{Example, example_project};
use project::{FakeFs, Fs, Project};
use serde_json::{Value, json};
use settings::SettingsStore;
use util::{path, rel_path::rel_path};

use super::*;
use crate::comments::{BranchComments, Chosen, Opened, Sending, look_for_saved};
use crate::open_branch::comments_in;

const FOLDER: &str = path!("/intendo/sessions");
const BEFORE: &str = "one\nthree\nfour\n";
const NOW: &str = "one\ntwo\nthree\nfour\n";

struct Test<'a> {
    fs: Arc<FakeFs>,
    workspace: Entity<Workspace>,
    agents: Entity<ProjectAgents>,
    hub: TestHub,
    cx: &'a mut VisualTestContext,
}

/// Whoever did the first step wrote the second line, and nobody in the branch the others.
fn written_by(sha: Oid) -> Blame {
    let entry = |sha, range| BlameEntry {
        sha,
        range,
        original_line_number: 1,
        author: None,
        author_mail: None,
        author_time: None,
        author_tz: None,
        committer_name: None,
        committer_email: None,
        committer_time: None,
        committer_tz: None,
        summary: None,
        previous: None,
        filename: "session.rs".into(),
        boundary: false,
    };
    let before = Oid::from_bytes(&[9; 20]).unwrap();
    Blame {
        entries: vec![entry(before, 0..1), entry(sha, 1..2), entry(before, 2..4)],
        ..Blame::default()
    }
}

fn ready_project() -> ProjectState {
    let mut state = example_project(Example::Ready);
    state.root = path!("/shop").into();
    let branch = &mut state.plans[0].branches[0];
    branch.place.as_mut().unwrap().folder = FOLDER.into();
    for (number, step) in branch.steps.iter_mut().enumerate() {
        for attempt in &mut step.attempts {
            attempt.commit = Some(commit_of(number).to_string());
            attempt.done_ms = number as u64 + 1;
        }
    }
    state
}

fn commit_of(step: usize) -> Oid {
    Oid::from_bytes(&[step as u8 + 1; 20]).unwrap()
}

impl<'a> Test<'a> {
    async fn new(cx: &'a mut TestAppContext) -> Self {
        let fs = FakeFs::new(cx.executor());
        let folder = json!({ ".git": {}, "session.rs": NOW, "other.rs": "the same\n" });
        fs.insert_tree(FOLDER, folder).await;
        let git = Path::new(FOLDER).join(".git");
        fs.set_merge_base_content_for_repo(
            &git,
            &[
                ("session.rs", BEFORE.to_string()),
                ("other.rs", "the same\n".to_string()),
            ],
        );
        let blame = written_by(commit_of(0));
        fs.set_blame_for_repo(&git, vec![(repo_path("session.rs"), blame)]);
        Self::with_files(cx, fs).await
    }

    async fn with_files(cx: &'a mut TestAppContext, fs: Arc<FakeFs>) -> Self {
        let hub = cx.update(|cx| {
            let settings = SettingsStore::test(cx);
            cx.set_global(settings);
            // Every test has a branch of the same name.
            cx.set_global(db::AppDatabase::test_new());
            theme_settings::init(theme::LoadThemes::JustBase, cx);
            editor::init(cx);
            intendo_modes::init(cx);
            AgentHubStore::init_test(cx);
            init(cx);
            cx.bind_keys([
                KeyBinding::new("enter", menu::Confirm, None),
                KeyBinding::new("escape", menu::Cancel, None),
            ]);
            let hub = TestHub::init(cx);
            hub.answer(|_| Ok(serde_json::to_value(&ready_project().plans[0])?));
            hub
        });
        let project = Project::test(fs.clone(), [FOLDER.as_ref()], cx).await;
        let (multi_workspace, cx) =
            cx.add_window_view(|window, cx| MultiWorkspace::test_new(project, window, cx));
        cx.simulate_resize(size(px(1400.), px(900.)));
        let workspace = multi_workspace.read_with(cx, |it, _| it.workspace().clone());
        let agents = cx.update(|_, cx| {
            let store = AgentHubStore::try_global(cx).unwrap();
            store.update(cx, |store, cx| store.project(FOLDER.as_ref(), cx))
        });
        agents.update(cx, |agents, cx| agents.set_state(Some(ready_project()), cx));
        cx.run_until_parked();
        Self {
            fs,
            workspace,
            agents,
            hub,
            cx,
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut ProjectState)) {
        self.agents.update(self.cx, |agents, cx| {
            let mut state = agents.state().unwrap().clone();
            change(&mut state);
            agents.set_state(Some(state), cx);
        });
        self.cx.run_until_parked();
    }

    async fn open(&mut self, file: &str) -> Entity<Editor> {
        let path = Path::new(FOLDER).join(file);
        let opened = self.workspace.update_in(self.cx, |workspace, window, cx| {
            workspace.open_abs_path(path, OpenOptions::default(), window, cx)
        });
        let editor = opened.await.unwrap().downcast::<Editor>().unwrap();
        self.cx.run_until_parked();
        editor
    }

    fn comments(&self) -> Entity<BranchComments> {
        self.workspace
            .read_with(self.cx, |workspace, cx| comments_in(workspace, cx).unwrap())
    }

    /// Selects the lines, counted from 1, and says that they are to be commented on.
    fn comment_on(&mut self, editor: &Entity<Editor>, lines: std::ops::RangeInclusive<u32>) {
        editor.update_in(self.cx, |editor, window, cx| {
            let start = language::Point::new(lines.start() - 1, 0);
            let end = language::Point::new(lines.end() - 1, 1);
            editor.change_selections(Default::default(), window, cx, |selections| {
                selections.select_ranges([start..end])
            });
            window.focus(&editor.focus_handle(cx), cx);
        });
        self.cx.dispatch_action(comments_panel::CommentOnLines);
        self.cx.run_until_parked();
    }

    fn type_and_add(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.cx.simulate_keystrokes("enter");
        self.cx.run_until_parked();
    }

    fn is_shown(&mut self, selector: &'static str) -> bool {
        self.cx.debug_bounds(selector).is_some()
    }

    fn click(&mut self, selector: &'static str) {
        let bounds = self.cx.debug_bounds(selector);
        let bounds = bounds.unwrap_or_else(|| panic!("{selector} is not shown"));
        self.cx.simulate_click(bounds.center(), Modifiers::none());
        self.cx.run_until_parked();
    }

    /// The comments on the same folder in the next Intendo.
    fn opened_again(&mut self) -> Entity<BranchComments> {
        self.cx
            .executor()
            .advance_clock(std::time::Duration::from_secs(1));
        self.cx.run_until_parked();
        let project = self
            .workspace
            .read_with(self.cx, |it, _| it.project().clone());
        let agents = self.agents.clone();
        let again = self.cx.update(|_, cx| {
            let opened = Opened::in_folder(FOLDER.as_ref(), agents.read(cx).plans()).unwrap();
            cx.new(|cx| BranchComments::new(agents, opened, Path::new(FOLDER).into(), project, cx))
        });
        self.cx.run_until_parked();
        again
    }

    fn is_in_git(&self, file: &str) -> bool {
        let git = Path::new(FOLDER).join(".git");
        let known = self.fs.with_git_state(&git, false, |state| {
            state.index_contents.contains_key(&repo_path(file))
        });
        known.unwrap()
    }

    fn send(&mut self, comments: &Entity<BranchComments>) {
        comments.update(self.cx, |comments, cx| comments.send(cx));
        self.cx.run_until_parked();
    }

    /// The ids of those that were sent since the last time.
    fn sent_ids(&self) -> Vec<String> {
        let calls = self.hub.take_calls().into_iter();
        let comments = calls.flat_map(|(_, call)| call["comments"].as_array().unwrap().clone());
        comments
            .map(|it| it["id"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Those that the agents get, as `(step, text, first line, moved)`.
    fn sent(&self) -> Vec<(String, String, u64, bool)> {
        let calls = self.hub.take_calls();
        let sent = calls
            .iter()
            .filter(|(method, _)| *method == "plan.send_comments");
        let comments = sent.flat_map(|(_, call)| call["comments"].as_array().unwrap());
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        let comments = comments.map(|it| {
            (
                text(&it["step"]),
                text(&it["text"]),
                it["about"]["first"].as_u64().unwrap(),
                it["is_moved"].as_bool().unwrap(),
            )
        });
        comments.collect()
    }
}

#[gpui::test]
async fn a_comment_goes_to_whoever_wrote_the_line(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let editor = test.open("session.rs").await;
    test.comment_on(&editor, 2..=2);
    assert!(test.is_shown("comment-box"));
    test.type_and_add("Say why");
    assert!(!test.is_shown("comment-box"));
    assert!(
        test.is_shown("comment-1"),
        "the list opens with the first one"
    );

    test.comment_on(&editor, 4..=4);
    test.type_and_add("Not this one");
    test.click("send-comments");
    let first = "visit".to_owned();
    assert_eq!(
        test.sent(),
        [
            (first.clone(), "Say why".into(), 2, false),
            (first, "Not this one".into(), 4, false),
        ]
    );
    assert!(!test.is_shown("comment-1"));
}

#[gpui::test]
async fn somebody_else_can_be_asked_instead(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let editor = test.open("session.rs").await;
    test.comment_on(&editor, 2..=3);
    test.type_and_add("Say why");
    test.comments().update(test.cx, |comments, cx| {
        let ids = comments.by_agent(cx)[0].ids();
        comments.give_to(&ids, &StepId("docs".into()), cx);
    });
    test.cx.run_until_parked();
    test.click("send-comments");
    assert_eq!(test.sent(), [("docs".into(), "Say why".into(), 2, true)]);
}

#[gpui::test]
async fn whoever_did_it_goes_on_unless_the_user_wants_somebody_new(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let editor = test.open("session.rs").await;
    test.change(|state| {
        let plan = &mut state.plans[0];
        let branch = &mut plan.branches[0];
        let step = &mut branch.steps[0];
        step.attempts.last_mut().unwrap().start = Some(7);
        plan.used.push(Used {
            seat: Seat::Employee {
                plan: plan.id,
                branch: branch.id.clone(),
                step: step.draft.id.clone(),
            },
            start: 7,
            role: Role::Writer,
            cli: "claude".into(),
            who: None,
            model: None,
            spent: Spent::default(),
            conversation: Some("the chat".into()),
            context: Some(100_000),
            window: None,
        });
    });
    fn chats(
        test: &mut Test,
        editor: &Entity<Editor>,
        clicks: &[&'static str],
    ) -> serde_json::Value {
        test.comment_on(editor, 2..=2);
        test.type_and_add("Say why");
        for click in clicks {
            test.click(click);
        }
        test.click("send-comments");
        let calls = test.hub.take_calls().into_iter();
        let mut calls = calls.map(|(_, call)| call["chats"].clone());
        calls.next().expect("it was sent")
    }
    assert_eq!(chats(&mut test, &editor, &[]), json!({}));
    let choose = &["choose-chat", "MENU_ITEM-New chat, ~80k"];
    assert_eq!(chats(&mut test, &editor, choose), json!({"visit": "new"}));
    // Nobody has begun with it, so this goes along.
    assert_eq!(chats(&mut test, &editor, &[]), json!({"visit": "new"}));
    let change_their_mind = &["choose-chat", "MENU_ITEM-Same chat, ~225k"];
    let same = json!({"visit": "same"});
    assert_eq!(chats(&mut test, &editor, change_their_mind), same);

    // It was for that one time.
    test.change(|state| {
        let step = &mut state.plans[0].branches[0].steps[0];
        let last = step.attempts.last().unwrap().clone();
        step.attempts.push(last);
    });
    assert_eq!(chats(&mut test, &editor, &[]), json!({}));

    // Whoever is still there gets it, so there is nothing to choose.
    test.comment_on(&editor, 2..=2);
    test.type_and_add("Say why");
    assert!(test.is_shown("choose-chat"));
    test.change(|state| {
        let step = &mut state.plans[0].branches[0].steps[0];
        step.agent = Some(Party {
            address: Some("t1".into()),
            name: "visit".into(),
        });
        step.state = StepState::Checking;
    });
    assert!(!test.is_shown("choose-chat"));
}

#[gpui::test]
async fn escape_takes_back_what_was_typed(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let editor = test.open("session.rs").await;
    test.comment_on(&editor, 2..=2);
    test.cx.simulate_input("Say");
    test.cx.simulate_keystrokes("escape");
    test.cx.run_until_parked();
    assert!(!test.is_shown("comment-box"));
    assert!(!test.is_shown("comment-1"));
    let is_focused = editor.update_in(test.cx, |editor, window, cx| {
        editor.focus_handle(cx).is_focused(window)
    });
    assert!(is_focused, "the user goes on where they were");

    test.comment_on(&editor, 2..=2);
    test.type_and_add("Say why");
    let id = test
        .comments()
        .read_with(test.cx, |it, cx| it.by_agent(cx)[0].ids()[0]);
    test.cx.update(|_, cx| in_editor::edit(&editor, id, cx));
    test.cx.run_until_parked();
    test.cx.simulate_input(" not");
    test.cx.simulate_keystrokes("escape");
    test.cx.run_until_parked();
    test.click("send-comments");
    assert_eq!(test.sent()[0].1, "Say why");
}

#[gpui::test]
async fn nothing_is_lost_when_it_can_not_be_sent_or_intendo_is_closed(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    test.hub.answer(|_| Err(anyhow!("the hub is gone")));
    let editor = test.open("session.rs").await;
    test.comment_on(&editor, 2..=2);
    test.type_and_add("Say why");
    test.click("send-comments");
    assert_eq!(test.sent().len(), 1);
    assert!(test.is_shown("comment-1"));

    test.comment_on(&editor, 3..=3);
    test.cx.simulate_input("Half a sen");
    editor.update_in(test.cx, |editor, window, cx| {
        editor.edit(
            [(language::Point::zero()..language::Point::zero(), "zero\n")],
            cx,
        );
        window.focus(&editor.focus_handle(cx), cx);
    });
    // More of the project was brought into the branch.
    test.change(|state| {
        let place = state.plans[0].branches[0].place.as_mut();
        place.unwrap().started_from = "another".into();
    });
    let again = test.opened_again();
    let found = again.read_with(test.cx, |comments, cx| {
        let by_agent = comments.by_agent(cx);
        let comments = by_agent.iter().flat_map(|it| &it.comments);
        let found =
            comments.map(|(_, it)| (it.text.clone(), it.position(cx).2, it.is_outdated(cx)));
        found.collect::<Vec<_>>()
    });
    let expected = [("Say why", 3, false), ("Half a sen", 4, false)];
    assert_eq!(
        found,
        expected.map(|(text, line, old)| (text.to_owned(), line, old))
    );
}

#[gpui::test]
async fn a_comment_says_so_when_its_code_has_changed(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let editor = test.open("session.rs").await;
    test.comment_on(&editor, 2..=2);
    test.type_and_add("Say why");
    let is_outdated = |test: &mut Test| {
        test.comments().read_with(test.cx, |comments, cx| {
            comments.by_agent(cx)[0].comments[0].1.is_outdated(cx)
        })
    };
    assert!(!is_outdated(&mut test));
    editor.update(test.cx, |editor, cx| {
        let second = language::Point::new(1, 0)..language::Point::new(1, 3);
        editor.edit([(second, "2")], cx);
    });
    test.cx.run_until_parked();
    assert!(is_outdated(&mut test));

    test.click("send-comments");
    let is_dirty = editor.read_with(test.cx, |it, cx| it.buffer().read(cx).is_dirty(cx));
    assert!(!is_dirty, "the agent gets to see the edit");
}

#[gpui::test]
async fn what_is_being_written_is_sent_as_well(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let editor = test.open("session.rs").await;
    test.comment_on(&editor, 2..=2);
    test.type_and_add("Say why");
    test.comment_on(&editor, 3..=3);
    test.cx.simulate_input("And here");
    test.cx.run_until_parked();
    test.click("send-comments");
    let texts = test.sent().into_iter().map(|(_, text, ..)| text);
    assert_eq!(texts.collect::<Vec<_>>(), ["Say why", "And here"]);
    assert!(!test.is_shown("comment-box"));
}

#[gpui::test]
async fn a_failed_draft_write_sends_nothing_and_the_reopened_comment_goes_once(
    cx: &mut TestAppContext,
) {
    let mut test = Test::new(cx).await;
    let editor = test.open("session.rs").await;
    test.comment_on(&editor, 2..=2);
    test.type_and_add("Say why");
    let comments = test.opened_again();
    let store = test.cx.update(|_, cx| KeyValueStore::global(cx));
    store
        .write(|connection| {
            connection.exec(
                "CREATE TRIGGER refuse_comments BEFORE INSERT ON kv_store
                 WHEN NEW.key LIKE 'comments on plan %'
                 BEGIN SELECT RAISE(ABORT, 'draft write failed'); END;",
            )?()
        })
        .await
        .unwrap();
    test.send(&comments);
    assert!(test.sent().is_empty());
    comments.read_with(test.cx, |comments, _| {
        assert!(matches!(comments.sending(), Sending::Failed(reason) if reason.contains("saving your comments")));
        assert_eq!(comments.written(), 1);
    });
    store
        .write(|connection| connection.exec("DROP TRIGGER refuse_comments")?())
        .await
        .unwrap();
    let again = test.opened_again();
    test.send(&again);
    assert_eq!(test.sent(), [("visit".into(), "Say why".into(), 2, false)]);
    let last = test.opened_again();
    assert_eq!(last.read_with(test.cx, |comments, _| comments.written()), 0);
}

#[gpui::test]
async fn a_comment_that_may_have_arrived_is_sent_as_the_same_one(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    test.hub.answer(|_| Err(anyhow!("nobody answered")));
    let editor = test.open("session.rs").await;
    test.comment_on(&editor, 2..=2);
    test.type_and_add("Say why");
    test.click("send-comments");
    let first = test.sent_ids();
    assert!(!first[0].is_empty());

    let again = test.opened_again();
    test.send(&again);
    assert_eq!(test.sent_ids(), first);

    // It had arrived the first time, and was done meanwhile.
    test.change(|state| {
        let step = &mut state.plans[0].branches[0].steps[0];
        step.sent_comments = vec!["Say why".into()];
        step.attempts.push(step.attempts[0].clone());
    });
    let plan = ready_project().plans.remove(0);
    test.hub.answer(move |_| Ok(serde_json::to_value(&plan)?));
    let last = test.opened_again();
    test.send(&last);
    assert_eq!(test.sent_ids(), first);
    let standing = last.read_with(test.cx, |it, cx| it.sent(cx)[0].standing);
    assert_eq!(standing, Standing::Done);
    test.hub.answer(|_| Err(anyhow!("nobody answered")));

    let id = again.read_with(test.cx, |it, cx| it.by_agent(cx)[0].ids()[0]);
    again.update(test.cx, |it, cx| {
        it.edit(id, cx.entity_id(), cx);
        it.set_text(id, "Say it".into(), cx);
        it.cancel(cx);
        it.give_to(&[id], &StepId("visit".into()), cx);
    });
    test.send(&again);
    assert_eq!(test.sent_ids(), first, "nothing of it is different");

    again.update(test.cx, |it, cx| {
        it.set_text(id, "Say it better".into(), cx)
    });
    test.send(&again);
    let changed = test.sent_ids();
    assert_ne!(changed, first, "it is not what was sent before");

    // Until the answer is there, nobody knows which words the agent has.
    again.update(test.cx, |it, cx| {
        it.send(cx);
        it.edit(id, cx.entity_id(), cx);
        assert_eq!(it.written_in(cx.entity_id()), None);
        it.remove(id, cx);
        assert_eq!(it.written(), 1);
    });
}

#[gpui::test]
async fn a_new_file_goes_along_when_the_comments_are_sent(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let path = Path::new(FOLDER).join("new.rs");
    test.fs.insert_file(&path, b"new\n".to_vec()).await;
    test.cx.run_until_parked();
    let editor = test.open("new.rs").await;
    let write = |test: &mut Test| {
        editor.update(test.cx, |editor, cx| {
            let start = language::Point::zero()..language::Point::zero();
            editor.edit([(start, "really ")], cx);
        });
        test.cx.run_until_parked();
    };
    write(&mut test);
    test.comment_on(&editor, 1..=1);
    test.type_and_add("Use this");
    assert!(
        !test.is_in_git("new.rs"),
        "a program may have left it there"
    );
    test.click("send-comments");
    assert_eq!(test.sent().len(), 1);
    assert!(test.is_in_git("new.rs"));
}

#[gpui::test]
async fn a_new_file_waits_for_its_repository_before_comments_go_out(cx: &mut TestAppContext) {
    let fs = FakeFs::new(cx.executor());
    fs.insert_tree(FOLDER, json!({ "new.rs": "new\n" })).await;
    let mut test = Test::with_files(cx, fs).await;
    let editor = test.open("new.rs").await;
    editor.update(test.cx, |editor, cx| {
        let start = language::Point::zero();
        editor.edit([(start..start, "really ")], cx);
    });
    test.comment_on(&editor, 1..=1);
    test.type_and_add("Use this");
    let comments = test.comments();
    comments.update(test.cx, |comments, cx| {
        let ids = comments.by_agent(cx)[0].ids();
        comments.give_to(&ids, &StepId("visit".into()), cx);
    });
    test.send(&comments);
    assert!(test.sent().is_empty());
    comments.read_with(test.cx, |comments, _| {
        assert!(matches!(comments.sending(), Sending::Failed(reason) if reason.contains("new.rs")));
        assert_eq!(comments.written(), 1);
    });
    test.fs.insert_tree(FOLDER, json!({ ".git": {} })).await;
    test.cx.run_until_parked();
    test.send(&comments);
    assert!(test.is_in_git("new.rs"));
    assert_eq!(test.sent().len(), 1);
}

#[gpui::test]
async fn a_new_file_is_in_the_branch_however_it_is_saved(cx: &mut TestAppContext) {
    let test = Test::new(cx).await;
    let project = test
        .workspace
        .read_with(test.cx, |it, _| it.project().clone());
    let new = project.update(test.cx, |project, cx| {
        let path = Path::new(FOLDER).join("new.rs");
        let path = project.find_project_path(path, cx).unwrap();
        (project.create_buffer(None, true, cx), path)
    });
    let (untitled, path) = (new.0.await.unwrap(), new.1);
    untitled.update(test.cx, |file, cx| file.set_text("new", cx));
    let saved = project.update(test.cx, |project, cx| {
        project.save_buffer_as(untitled.clone(), path, cx)
    });
    saved.await.unwrap();
    test.cx.run_until_parked();
    assert!(test.is_in_git("new.rs"));
}

#[gpui::test]
async fn every_window_knows_what_is_not_sent_yet(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let (plan, branch) = test
        .comments()
        .read_with(test.cx, |it, _| (it.plan, it.branch.clone()));
    let unfinished = |test: &mut Test| {
        test.cx.update(|_, cx| {
            let work = UnfinishedWork::global(cx);
            let unfinished = work.read(cx).of(plan, &branch);
            (unfinished.comments, unfinished.files)
        })
    };
    assert_eq!(unfinished(&mut test), (0, 0));
    let editor = test.open("session.rs").await;
    test.comment_on(&editor, 2..=2);
    test.type_and_add("Say why");
    editor.update(test.cx, |editor, cx| {
        editor.edit(
            [(language::Point::zero()..language::Point::zero(), "0\n")],
            cx,
        );
    });
    test.cx.run_until_parked();
    assert_eq!(unfinished(&mut test), (1, 1));

    // The next Intendo, in which only the project itself is open.
    test.opened_again();
    let agents = test.agents.clone();
    let forget = |test: &mut Test| {
        test.cx.update(|_, cx| {
            UnfinishedWork::global(cx).update(cx, |work, _| *work = Default::default())
        })
    };
    forget(&mut test);
    test.cx.update(|_, cx| look_for_saved(&agents, cx));
    assert_eq!(unfinished(&mut test), (1, 0));

    // Nobody will ever send them once the branch is closed.
    test.agents.update(test.cx, |agents, cx| {
        let mut state = agents.state().unwrap().clone();
        state.plans[0].branches[0].state = BranchState::Dropped;
        agents.set_state(Some(state), cx);
    });
    test.cx.update(|_, cx| look_for_saved(&agents, cx));
    assert_eq!(unfinished(&mut test), (0, 0));
}

#[gpui::test]
async fn what_was_written_about_a_step_is_about_the_branch_once_that_is_done(
    cx: &mut TestAppContext,
) {
    let mut test = Test::new(cx).await;
    test.change(|state| {
        let step = &mut state.plans[0].branches[0].steps[0];
        step.folder = Some(path!("/intendo/step").into());
    });
    let project = test
        .workspace
        .read_with(test.cx, |it, _| it.project().clone());
    let agents = test.agents.clone();
    // Its files are the same ones here, as only the names matter.
    let about_step = test.cx.update(|_, cx| {
        let folder = Path::new(path!("/intendo/step"));
        let opened = Opened::in_folder(folder, agents.read(cx).plans()).unwrap();
        cx.new(|cx| BranchComments::new(agents, opened, Path::new(FOLDER).into(), project, cx))
    });
    let editor = test.open("session.rs").await;
    let chosen = editor.read_with(test.cx, |editor, cx| Chosen {
        buffer: editor.buffer().read(cx).as_singleton().unwrap(),
        rows: 1..2,
    });
    about_step.update(test.cx, |comments, cx| {
        comments.begin(chosen, cx.entity_id(), cx);
        let id = comments.written_in(cx.entity_id()).unwrap();
        comments.set_text(id, "Say why".into(), cx);
        comments.finish(cx);
    });
    // Closed at once, before it would have been saved by itself.
    test.cx.update(|_, _| drop(about_step));
    test.cx.run_until_parked();

    assert_eq!(test.comments().read_with(test.cx, |it, _| it.written()), 0);
    test.cx.update(|_, cx| {
        UnfinishedWork::global(cx).update(cx, |work, _| *work = Default::default())
    });
    test.change(|state| state.plans[0].branches[0].steps[0].folder = None);
    assert_eq!(test.comments().read_with(test.cx, |it, _| it.written()), 1);

    // If Intendo ends right now, it is still there the next time, and there once.
    let agents = test.agents.clone();
    let unfinished = test.cx.update(|_, cx| {
        let work = UnfinishedWork::global(cx);
        work.update(cx, |work, _| *work = Default::default());
        look_for_saved(&agents, cx);
        let plan = &agents.read(cx).plans()[0];
        work.read(cx).of(plan.id, &plan.branches[0].id)
    });
    assert_eq!(unfinished.comments, 1);
    test.click("send-comments");
    assert_eq!(test.sent()[0].1, "Say why");
}

#[gpui::test]
async fn files_can_be_edited_only_while_nobody_works_on_them(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let editor = test.open("session.rs").await;
    let is_read_only = |test: &mut Test| editor.read_with(test.cx, |it, cx| it.read_only(cx));
    assert!(!is_read_only(&mut test));
    test.change(|state| state.plans[0].branches[0].state = BranchState::Working);
    assert!(is_read_only(&mut test));
    test.comment_on(&editor, 2..=2);
    assert!(test.is_shown("comment-box"), "it can be commented on still");
    test.change(|state| *state = ready_project());
    assert!(!is_read_only(&mut test));
}

#[gpui::test]
async fn above_each_file_is_what_can_be_done_with_the_branch(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let editor = test.open("session.rs").await;
    for shown in [
        "back-to-branch",
        "run-branch",
        "review-branch",
        "merge-branch",
    ] {
        assert!(test.is_shown(shown), "{shown}");
    }
    test.comment_on(&editor, 2..=2);
    test.type_and_add("Say why");
    test.click("merge-branch");
    assert_eq!(test.hub.take_calls(), [], "a comment is not sent yet");
    test.click("confirm");
    assert_eq!(test.hub.take_calls()[0].0, "plan.decide_branch");

    test.click("review-branch");
    assert!(test.is_shown("merge-branch"));
    assert!(!test.is_shown("review-branch"));
    let title = test.workspace.read_with(test.cx, |workspace, cx| {
        let item = workspace.active_item(cx).unwrap();
        item.tab_content_text(0, cx)
    });
    assert_eq!(title, "Changes of Sessions last 30 days");
}

impl Test<'_> {
    fn shown_project(&mut self) -> (std::path::PathBuf, usize, usize) {
        self.cx.update(|window, cx| {
            let root = window.root::<MultiWorkspace>().flatten().unwrap();
            let root = root.read(cx);
            let folders = root.workspace().read(cx).root_paths(cx);
            let groups = root.project_group_keys().len();
            (folders[0].to_path_buf(), root.workspaces().count(), groups)
        })
    }

    async fn merge_while_editing(&mut self, editor: &Entity<Editor>) {
        self.fs
            .insert_tree(path!("/shop"), json!({ ".git": {} }))
            .await;
        let fs = self.fs.clone();
        self.cx.update(|_, cx| <dyn Fs>::set_global(fs, cx));
        editor.update_in(self.cx, |editor, window, cx| {
            editor.insert("mine", window, cx)
        });
        let merged = BranchState::Merged {
            summary: String::new(),
            into: Some("main".into()),
            commit: None,
        };
        let removed = path!("/intendo/removed/90543-2");
        self.fs
            .create_dir(Path::new(removed).parent().unwrap())
            .await
            .unwrap();
        self.fs
            .rename(FOLDER.as_ref(), removed.as_ref(), Default::default())
            .await
            .unwrap();
        self.cx.run_until_parked();
        // The next one of this name may be there before the plans say what became of this one.
        let next = json!({ ".git": {}, "session.rs": BEFORE });
        self.fs.insert_tree(FOLDER, next).await;
        self.change(|state| state.plans[0].branches[0].state = merged);
        assert_ne!(
            self.shown_project().0,
            Path::new(path!("/shop")),
            "it is not saved"
        );
    }
}

#[gpui::test]
async fn saving_the_last_edit_closes_a_merged_branch(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let editor = test.open("session.rs").await;
    test.merge_while_editing(&editor).await;
    let buffer = editor
        .read_with(test.cx, |it, cx| it.buffer().read(cx).as_singleton())
        .unwrap();
    let project = test
        .comments()
        .read_with(test.cx, |comments, _| comments.project().clone());
    project
        .update(test.cx, |project, cx| project.save_buffer(buffer, cx))
        .await
        .unwrap();
    test.cx.run_until_parked();
    assert_eq!(test.shown_project(), (path!("/shop").into(), 1, 1));
}

#[gpui::test]
async fn discarding_the_last_edit_closes_a_merged_branch(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let editor = test.open("session.rs").await;
    test.merge_while_editing(&editor).await;
    let buffer = editor
        .read_with(test.cx, |it, cx| it.buffer().read(cx).as_singleton())
        .unwrap();
    buffer
        .update(test.cx, |buffer, cx| buffer.reload(cx))
        .await
        .unwrap();
    test.cx.run_until_parked();
    assert_eq!(test.shown_project(), (path!("/shop").into(), 1, 1));
}

#[gpui::test]
async fn closing_the_last_comment_box_closes_a_merged_branch(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let editor = test.open("session.rs").await;
    test.comment_on(&editor, 2..=2);
    test.cx.simulate_input("Say why");
    test.merge_while_editing(&editor).await;
    let buffer = editor.read_with(test.cx, |it, cx| it.buffer().read(cx).as_singleton());
    let given_up = buffer
        .unwrap()
        .update(test.cx, |buffer, cx| buffer.reload(cx));
    given_up.await.unwrap();
    test.cx.run_until_parked();
    assert_ne!(
        test.shown_project().0,
        Path::new(path!("/shop")),
        "a comment is being written"
    );

    test.cx.simulate_keystrokes("escape");
    test.cx.run_until_parked();
    assert_eq!(test.shown_project(), (path!("/shop").into(), 1, 1));
}

#[gpui::test]
async fn the_button_above_a_file_comments_on_what_is_selected(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let editor = test.open("session.rs").await;
    editor.update_in(test.cx, |editor, window, cx| {
        let lines = language::Point::new(1, 0)..language::Point::new(2, 1);
        editor.change_selections(Default::default(), window, cx, |selections| {
            selections.select_ranges([lines])
        });
    });
    test.click("comment-on-lines");
    test.type_and_add("Say why");
    test.click("send-comments");
    assert_eq!(test.sent()[0].2, 2);
}

#[gpui::test]
async fn sent_comments_follow_their_step_after_reopening(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    test.change(|state| {
        let step = &mut state.plans[0].branches[0].steps[0];
        step.sent_comments = vec!["Say why".into()];
        step.state = StepState::Working;
    });
    let again = test.opened_again();
    again.read_with(test.cx, |comments, cx| {
        assert_eq!(comments.written(), 0);
        let sent = comments.sent(cx);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].texts, ["Say why"]);
        assert_eq!(sent[0].standing, Standing::Working);
    });
    test.change(|state| {
        let step = &mut state.plans[0].branches[0].steps[0];
        step.state = StepState::done("It says why");
        step.attempts.push(step.attempts[0].clone());
    });
    let standing = again.read_with(test.cx, |comments, cx| comments.sent(cx)[0].standing);
    assert_eq!(standing, Standing::Done);
}

#[gpui::test]
async fn the_user_sees_what_became_of_what_they_sent(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    let editor = test.open("session.rs").await;
    let send = |test: &mut Test, text: &str| {
        test.comment_on(&editor, 2..=2);
        test.type_and_add(text);
        test.click("send-comments");
        let texts = test.sent().into_iter().map(|(_, text, ..)| text).collect();
        test.change(|state| {
            let step = &mut state.plans[0].branches[0].steps[0];
            step.sent_comments = texts;
            step.state = StepState::Waiting;
        });
    };
    send(&mut test, "Say why");
    assert!(test.is_shown("sent-comments"));
    let sent = |test: &mut Test| {
        test.comments().read_with(test.cx, |comments, cx| {
            let sent = comments.sent(cx);
            let sent = sent.iter().map(|it| (it.standing, it.texts.join(", ")));
            sent.collect::<Vec<_>>()
        })
    };
    assert_eq!(sent(&mut test), [(Standing::Waiting, "Say why".into())]);

    test.change(|state| state.plans[0].branches[0].steps[0].state = StepState::Working);
    assert_eq!(sent(&mut test), [(Standing::Working, "Say why".into())]);
    test.change(|state| {
        let step = &mut state.plans[0].branches[0].steps[0];
        step.state = StepState::done("It says why".to_owned());
        step.attempts.push(step.attempts[0].clone());
    });
    assert_eq!(sent(&mut test), [(Standing::Done, "Say why".into())]);

    send(&mut test, "Say it better");
    let next = [(Standing::Waiting, "Say it better".into())];
    assert_eq!(sent(&mut test), next, "what is done makes room");
}

#[gpui::test]
async fn a_program_says_so_if_the_code_is_newer(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    test.workspace.update_in(test.cx, |workspace, window, cx| {
        show_test_program(workspace, "shop status", "0.00\n", window, cx)
    });
    test.cx.run_until_parked();
    assert!(!test.is_shown("old-program"));
    test.change(|state| {
        let step = &mut state.plans[0].branches[0].steps[0];
        let mut attempt = step.attempts[0].clone();
        attempt.done_ms = agent_hub_client::now_ms() + 60_000;
        step.attempts.push(attempt);
    });
    assert!(test.is_shown("old-program"));
}

#[gpui::test]
async fn the_user_marks_what_they_mean_on_a_screen(cx: &mut TestAppContext) {
    let mut test = Test::new(cx).await;
    test.workspace.update_in(test.cx, |workspace, window, cx| {
        let output = "Session of ada\n30 days left\n";
        show_test_program(workspace, "shop status", output, window, cx)
    });
    test.cx.run_until_parked();
    test.click("comment-on-program");
    test.cx.simulate_keystrokes("escape");
    test.cx.run_until_parked();
    assert!(!test.is_shown("choose-on-screen"));

    test.click("comment-on-program");
    let screen = test.cx.debug_bounds("choose-on-screen").unwrap();
    let first_line = screen.origin + gpui::point(px(40.), px(8.));
    test.cx.simulate_click(first_line, Modifiers::none());
    test.cx.run_until_parked();
    test.type_and_add("Say whose it is");
    assert!(!test.is_shown("comment-box"));
    assert!(test.is_shown("comment-1"));

    test.click("edit-comment");
    assert!(test.is_shown("comment-box"));
    test.type_and_add(", please");
    assert!(test.is_shown("comment-1"));
    assert!(!test.is_shown("comment-box"));

    // Nothing in the branch says who wrote that, and two could have.
    test.click("send-comments");
    assert_eq!(test.hub.take_calls(), []);
    test.comments().update(test.cx, |comments, cx| {
        let ids = comments.by_agent(cx)[0].ids();
        comments.give_to(&ids, &StepId("docs".into()), cx);
    });
    test.cx.run_until_parked();
    test.click("send-comments");
    let calls = test.hub.take_calls();
    let comment = &calls[0].1["comments"][0];
    assert_eq!(comment["step"], "docs");
    assert_eq!(comment["about"]["subject"], "screen");
    assert_eq!(comment["about"]["command"], "shop status");
    assert_eq!(comment["about"]["text"], "Session of ada");
    assert_eq!(comment["text"], "Say whose it is, please");
}

#[test]
fn the_tab_says_what_is_looked_at_and_no_long_hash() {
    let hash = "1057b00420ee52d9078a78527c5878bae10c5c68";
    assert_eq!(title_of(Some("Search"), hash), "Changes of Search");
    assert_eq!(title_of(None, hash), "Changes since 1057b00");
    assert_eq!(title_of(None, "main"), "Changes since main");
}

#[test]
fn a_review_reads_like_a_numbered_list() {
    assert_eq!(review_message(&[]), None);
    let comment = |path: &str, first_line, last_line, code: &str, comment: &str| ReviewComment {
        path: rel_path(path).into(),
        first_line,
        last_line,
        code: code.into(),
        comment: comment.into(),
    };
    let message = review_message(&[
        comment("src/main.rs", 4, 4, "    let x = 1;", "Name this better"),
        comment("src/lib.rs", 10, 11, "a\nb", "Two lines.\nWhy both?"),
    ]);
    assert_eq!(
        message.as_deref(),
        Some(
            "I read your changes. Please go through these comments:\n\
             \n1. src/main.rs:4\n   >     let x = 1;\n   Name this better\n\
             \n2. src/lib.rs:10-11\n   > a\n   > b\n   Two lines.\n   Why both?"
        )
    );
}
