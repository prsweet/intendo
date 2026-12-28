use std::cell::RefCell;
use std::path::Path;

use agent_hub_client::{Attempt, BranchState, Merging, ProjectState, Refusal, StepId, StepState};
use agent_hub_store::{
    AgentHubStore, Unfinished, UnfinishedWork, branch_terminal_labels, test_hub::TestHub,
};
use anyhow::anyhow;
use gpui::{
    Bounds, KeyBinding, KeyUpEvent, Keystroke, Modifiers, PinchEvent, ScrollDelta, ScrollEvent,
    TestAppContext, TouchPhase, VisualTestContext, point, px, size,
};
use hc_terminal::{HcTerminals, TerminalRecord};
use serde_json::{Value, json};

use super::*;

struct Test<'a> {
    project: Entity<ProjectAgents>,
    view: Entity<PlanView>,
    hub: TestHub,
    cx: &'a mut VisualTestContext,
}

impl<'a> Test<'a> {
    fn of(example: Example, cx: &'a mut TestAppContext) -> Self {
        Self::new(example_project(example), cx)
    }

    fn new(state: ProjectState, cx: &'a mut TestAppContext) -> Self {
        let (hub, project) = cx.update(|cx| {
            let settings = settings::SettingsStore::test(cx);
            cx.set_global(settings);
            release_channel::init(semver::Version::new(0, 0, 0), cx);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
            editor::init(cx);
            // As in the default keymap, where Tab and Down are the same action.
            cx.bind_keys([
                KeyBinding::new("enter", menu::Confirm, None),
                KeyBinding::new("escape", menu::Cancel, None),
                KeyBinding::new("tab", menu::SelectNext, None),
                KeyBinding::new("down", menu::SelectNext, None),
                KeyBinding::new("shift-tab", menu::SelectPrevious, None),
                KeyBinding::new("up", menu::SelectPrevious, None),
            ]);
            hc_terminal::init_with_socket(None, cx);
            AgentHubStore::init_test(cx);
            let store = AgentHubStore::try_global(cx).unwrap();
            let project = store.update(cx, |store, cx| store.project(Path::new("/shop"), cx));
            project.update(cx, |project, cx| project.set_state(Some(state), cx));
            (TestHub::init(cx), project)
        });
        let (view, cx) = cx.add_window_view({
            let project = project.clone();
            |window, cx| PlanView::new(project, window, cx)
        });
        cx.simulate_resize(size(px(1400.), px(900.)));
        // The pointer starts in a corner of the window, which counts as being over it.
        cx.simulate_mouse_move(point(px(-10.), px(-10.)), None, Modifiers::default());
        view.update_in(cx, |view, window, cx| window.focus(&view.focus_handle, cx));
        cx.run_until_parked();
        let test = Self {
            project,
            view,
            hub,
            cx,
        };
        test.accept_everything();
        test
    }

    /// Any plan will do as the answer, as the view waits for the project to change.
    fn accept_everything(&self) {
        let plan = example_project(Example::Proposed).plans.remove(0);
        let plan = serde_json::to_value(plan).unwrap();
        self.hub.answer(move |_| Ok(plan.clone()));
    }

    fn refuse_everything(&self, error: &'static str) {
        self.hub.answer(move |_| Err(anyhow!(error)));
    }

    fn change(&mut self, change: impl FnOnce(&mut ProjectState)) {
        self.project.update(self.cx, |project, cx| {
            let mut state = project.state().unwrap().clone();
            change(&mut state);
            project.set_state(Some(state), cx);
        });
        self.cx.run_until_parked();
    }

    fn set_merging(&mut self, phase: Merging) {
        self.change(|state| {
            if let BranchState::Ready { merging, .. } = &mut state.plans[0].branches[0].state {
                *merging = Some(phase);
            }
        });
    }

    /// What was decided about branches since the last time.
    fn decisions(&self) -> Vec<Value> {
        let calls = self.hub.take_calls().into_iter();
        let calls = calls.filter(|(method, _)| *method == "plan.decide_branch");
        calls.map(|(_, call)| call["decision"].clone()).collect()
    }

    fn is_shown(&mut self, selector: &'static str) -> bool {
        self.cx.debug_bounds(selector).is_some()
    }

    fn at(&mut self, selector: &'static str) -> Bounds<Pixels> {
        let bounds = self.cx.debug_bounds(selector);
        bounds.unwrap_or_else(|| panic!("{selector} is not shown"))
    }

    fn click(&mut self, selector: &'static str) {
        let at = self.at(selector).center();
        self.cx.simulate_click(at, Modifiers::default());
        // A menu takes the focus some frames after the one it opens in.
        for _ in 0..3 {
            self.cx.update(|window, cx| window.simulate_next_frame(cx));
            self.cx.run_until_parked();
        }
    }

    /// On its title, as its agent is chosen further down.
    fn open(&mut self, card: &'static str) {
        let bounds = self.at(card);
        let at = point(bounds.center().x, bounds.top() + px(14.));
        self.cx.simulate_click(at, Modifiers::default());
        self.cx.run_until_parked();
    }

    fn move_pointer(&mut self, to: gpui::Point<Pixels>) {
        self.cx.simulate_mouse_move(to, None, Modifiers::default());
        self.cx.run_until_parked();
    }

    fn press(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.cx.run_until_parked();
    }

    /// A button is clicked by Enter when the key comes up again.
    fn press_enter_on_button(&mut self) {
        self.press("enter");
        self.cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse("enter").unwrap(),
        });
        self.cx.run_until_parked();
    }

    fn scroll(&mut self, x: f32, y: f32) {
        let position = self.at("plan-chart").center();
        for delta in [point(px(x), px(0.)), point(px(0.), px(y))] {
            self.cx.simulate_event(ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(delta),
                ..ScrollEvent::default()
            });
            self.cx.run_until_parked();
        }
    }

    fn shown_plan(&mut self) -> Option<u64> {
        self.view.read_with(self.cx, |view, _| {
            view.tree.as_ref().map(|tree| tree.plan.id.0)
        })
    }

    fn selected(&mut self) -> String {
        self.view
            .read_with(self.cx, |view, _| match &view.selected {
                Some(Spot::ProjectManager) => "project manager".into(),
                Some(Spot::At(place) | Spot::ToBePlanned(place)) => place.to_string(),
                None => "nothing".into(),
            })
    }

    fn zoom(&mut self) -> String {
        self.view.read_with(self.cx, |view, _| view.chart.percent())
    }

    /// Has the user have a terminal in the folder of a branch.
    fn open_terminal(&mut self, branch: &str) {
        self.cx.update(|_, cx| {
            let branch = BranchId(branch.into());
            let mut labels = branch_terminal_labels(PlanId(4), &branch, None);
            labels.insert(hc_terminal::KEY_LABEL.into(), "key".into());
            let record = TerminalRecord {
                address: "t9".into(),
                state: "live".into(),
                labels: labels.into_iter().collect(),
                ..TerminalRecord::default()
            };
            let terminals = HcTerminals::try_global(cx).unwrap();
            terminals.update(cx, |terminals, cx| terminals.add_test_record(record, cx));
        });
        self.cx.run_until_parked();
    }

    fn events(&mut self) -> Rc<RefCell<Vec<PlanViewEvent>>> {
        let events = Rc::<RefCell<Vec<_>>>::default();
        let view = self.view.clone();
        self.cx.update(|_, cx| {
            let events = events.clone();
            cx.subscribe(&view, move |_, event: &PlanViewEvent, _| {
                events.borrow_mut().push(event.clone())
            })
            .detach();
        });
        events
    }
}

fn decides(about: Value, decision: Value) -> Vec<(&'static str, Value)> {
    vec![(
        "plan.decide",
        json!({"id": 4, "about": about, "decision": decision}),
    )]
}

#[gpui::test]
fn approving_sends_what_the_user_changed(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Proposed, cx);
    test.open("sessions");
    test.click("more of sessions");
    test.click("more of sessions");
    test.open("cart");
    test.click("fewer of cart");
    test.press("escape");
    test.click("agent of cart/cart");
    // From "writer" to "reviewer", which is above it.
    test.press("up enter escape");
    test.click("approve");
    assert_eq!(
        test.hub.take_calls(),
        decides(
            json!("plan"),
            json!({
                "decision": "approve",
                "choices": [{
                    "branch": "cart",
                    "step": "cart",
                    "who": serde_json::to_value(AgentChoice::saved("reviewer"))
                    .unwrap(),
                }],
                "limits": {"sessions": 5, "cart": 1},
            })
        )
    );
}

#[gpui::test]
fn who_does_what_can_be_changed_in_a_running_plan(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Running, cx);
    test.click("agent of cart/cart");
    assert!(!test.is_shown("agent-menu"), "its work is being looked at");
    // It is at work, so the choice alone ends nobody.
    test.click("agent of sessions/docs");
    test.press("home down enter");
    assert_eq!(test.hub.take_calls(), []);
    test.click("hand-over");
    let calls = test.hub.take_calls();
    let (method, call) = calls.first().unwrap();
    assert_eq!(*method, "plan.choose_agent");
    assert_eq!(call["chosen"]["step"], "docs");

    test.click("agent of cart/address");
    // From "form-expert", which is new, to the first of those that are saved.
    test.press("home enter escape");
    let calls = test.hub.take_calls();
    let (method, call) = calls.first().unwrap();
    assert_eq!(*method, "plan.choose_agent");
    assert_eq!(call["plan"], 4);
    assert_eq!(call["chosen"]["branch"], "cart");
    assert_eq!(call["chosen"]["step"], "address");
}

#[gpui::test]
fn it_says_what_goes_on_and_what_it_will_use(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Proposed, cx);
    assert!(!test.is_shown("expected"));
    test.click("usage-details");
    for shown in ["plan-now", "why", "expected", "budget"] {
        assert!(test.is_shown(shown), "{shown}");
    }
}

#[gpui::test]
fn each_step_shows_only_its_own_changes(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Running, cx);
    let events = test.events();
    test.change(|state| {
        let step = &mut state.plans[0].branches[0].steps[3];
        step.folder = Some("/intendo/sessions.docs".into());
    });
    test.open("sessions/docs");
    test.click("step-changes");
    test.change(|state| {
        let step = &mut state.plans[0].branches[0].steps[3];
        step.attempts = vec![Attempt {
            commit: Some("a1b2c3d".into()),
            ..Attempt::default()
        }];
    });
    test.click("step-changes");
    assert_eq!(
        *events.borrow(),
        [
            PlanViewEvent::ReviewChanges {
                folder: "/intendo/sessions.docs".into(),
                since: "intendo/sessions".into(),
            },
            PlanViewEvent::ShowCommit {
                commit: "a1b2c3d".into(),
            },
        ]
    );
    test.open("sessions/review-visit");
    assert!(!test.is_shown("step-changes"), "it only reads");
}

#[gpui::test]
fn navigating_between_answers_changes_which_commit_is_reviewed(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Ready, cx);
    let events = test.events();
    test.open("sessions/visit");
    assert!(!test.is_shown("step-feedback"));
    test.change(|state| {
        if let Some(step) = state
            .plans
            .first_mut()
            .and_then(|plan| plan.branches.first_mut())
            .and_then(|branch| branch.steps.first_mut())
        {
            step.sent_comments
                .push("Keep the old sessions valid.".into());
        }
    });
    assert!(test.is_shown("step-feedback"));
    test.click("step-changes");
    test.click("next-step");
    assert!(!test.is_shown("step-feedback"));
    assert!(!test.is_shown("step-changes"));
    test.click("next-step");
    test.click("step-changes");
    test.click("previous-step");
    assert!(!test.is_shown("step-changes"));
    assert_eq!(
        *events.borrow(),
        [
            PlanViewEvent::ShowCommit {
                commit: "a1b2c30".into()
            },
            PlanViewEvent::ShowCommit {
                commit: "a1b2c32".into()
            },
        ]
    );
    assert!(test.decisions().is_empty());
}

#[gpui::test]
fn a_merged_branch_can_still_be_reviewed(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Merged, cx);
    let events = test.events();
    test.open("sessions");
    assert!(!test.is_shown("run-branch"), "its folder is gone");
    test.click("review-branch");
    let commit = "9c1b7e2".into();
    assert_eq!(*events.borrow(), [PlanViewEvent::ShowCommit { commit }]);
}

fn terminal_with(command: Option<&str>) -> PlanViewEvent {
    PlanViewEvent::OpenTerminal {
        plan: PlanId(4),
        branch: BranchId("sessions".into()),
        command: command.map(Into::into),
    }
}

#[gpui::test]
fn what_run_starts_is_asked_once(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Ready, cx);
    let events = test.events();
    test.open("sessions");
    test.click("open-terminal");
    assert_eq!(events.take(), [terminal_with(None)]);

    test.click("run-branch");
    assert_eq!(events.take(), [], "nothing runs that the user has not seen");
    test.hub.answer(|_| Ok(Value::Null));
    // As it was guessed.
    test.press("enter");
    let save = json!({"directory": "/shop", "command": "npm run dev"});
    assert_eq!(test.hub.take_calls(), [("project.save_run", save)]);
    assert_eq!(events.take(), [terminal_with(Some("npm run dev"))]);
    assert!(!test.is_shown("note"));

    test.change(|state| state.run.saved = Some("npm start".into()));
    test.click("run-branch");
    assert_eq!(events.take(), [terminal_with(Some("npm start"))]);
    test.click("change-command");
    assert!(test.is_shown("note"));
}

#[gpui::test]
fn it_asks_before_a_terminal_of_the_user_is_closed(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Ready, cx);
    test.open_terminal("sessions");
    test.open("sessions");
    test.click("merge-branch");
    assert_eq!(test.hub.take_calls(), []);
    assert!(test.is_shown("confirm"));
}

#[gpui::test]
fn two_fingers_zoom_the_chart_around_them(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Biggest, cx);
    let before = test.zoom();
    let card = test.at("branch-0/s0");
    test.cx.simulate_event(PinchEvent {
        position: card.origin,
        delta: 0.2,
        phase: TouchPhase::Moved,
        ..PinchEvent::default()
    });
    test.cx.run_until_parked();
    assert_ne!(test.zoom(), before);
    let zoomed = test.at("branch-0/s0");
    assert!(zoomed.size.width > card.size.width);
    let moved = zoomed.origin - card.origin;
    assert!(
        moved.x.abs() < px(1.) && moved.y.abs() < px(1.),
        "{moved:?}"
    );
}

#[gpui::test]
fn what_a_plan_may_use_can_be_changed_before_it_runs_and_while_it_does(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Proposed, cx);
    let set = |previous: u64, at_once: u32, tokens: u64| {
        let before = json!({"at_once": 6, "tokens": previous});
        let budget = json!({"at_once": at_once, "tokens": tokens});
        vec![(
            "plan.set_budget",
            json!({"plan": 4, "before": before, "budget": budget}),
        )]
    };
    test.change(|state| state.plans[0].budget.tokens = Some(2_000_000));
    assert!(!test.is_shown("budget-warning"));
    test.click("more-agents");
    assert_eq!(test.hub.take_calls(), set(2_000_000, 7, 2_000_000));
    test.click("fewer-tokens");
    assert_eq!(test.hub.take_calls(), set(2_000_000, 6, 1_500_000));

    test.change(|state| state.plans[0].budget.tokens = Some(10_000));
    assert!(test.is_shown("budget-warning"), "it needs more than that");
    test.click("fewer-tokens");
    assert_eq!(test.hub.take_calls(), []);

    let mut running = example_project(Example::Running);
    running.plans[0].budget.tokens = Some(0);
    test.change(|state| *state = running);
    assert!(test.is_shown("budget-warning"), "they are used up");
    test.click("more-tokens");
    assert_eq!(test.hub.take_calls(), set(0, 6, 10_000));
}

#[gpui::test]
fn a_branch_says_what_keeps_it_from_beginning(cx: &mut TestAppContext) {
    let mut state = example_project(Example::Running);
    let last = state.plans[0].branches.len() - 1;
    let waiting = &mut state.plans[0].branches[last];
    waiting.state = BranchState::Waiting;
    waiting.after.clear();
    let mut test = Test::new(state, cx);
    let says = |test: &mut Test| {
        test.view.read_with(test.cx, |view, _| {
            let branch = &view.tree.as_ref().unwrap().branches[last];
            view.held_back(branch, 1_000)
        })
    };
    assert_eq!(says(&mut test), None);

    test.change(|state| state.plans[0].budget.at_once = 1);
    assert_eq!(
        says(&mut test).as_deref(),
        Some("Waits until others are done")
    );

    test.change(|state| {
        for cli in &mut state.clis {
            for limit in cli.account.iter_mut().flat_map(|it| &mut it.limits) {
                limit.used_percent = 100;
                limit.resets_ms = Some(1_000 + 5 * 60 * 60 * 1_000);
            }
        }
    });
    let used_up = says(&mut test).unwrap();
    assert!(used_up.ends_with("is used up, new in 5 h"), "{used_up}");

    test.change(|state| state.plans[0].budget.tokens = Some(0));
    let more = Some("Waits until you allow more tokens");
    assert_eq!(says(&mut test).as_deref(), more);
}

#[gpui::test]
fn a_change_is_decided_with_the_same_buttons(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Changing, cx);
    test.click("cancel");
    assert_eq!(
        test.hub.take_calls(),
        decides(
            json!({"change": {"number": 1}}),
            json!({"decision": "cancel"})
        )
    );
}

#[gpui::test]
fn a_note_keeps_the_change_that_was_open_when_it_began(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Changing, cx);
    test.click("ask-for-changes");
    test.cx.simulate_input("Smaller steps");
    test.change(|state| state.plans[0].change.as_mut().unwrap().number += 1);
    test.press("enter");
    assert_eq!(
        test.hub.take_calls(),
        decides(
            json!({"change":{"number":1}}),
            json!({"decision":"ask_for_changes","note":"Smaller steps"})
        )
    );
}

#[gpui::test]
fn a_note_stays_until_it_has_arrived(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Proposed, cx);
    test.refuse_everything("The agents can't be reached.");
    test.click("ask-for-changes");
    test.cx.simulate_input("Smaller steps");
    test.change(|state| state.plans[0].branches[0].title = "Longer sessions".into());
    test.press("enter");
    assert!(test.is_shown("failure"));
    assert!(test.is_shown("note"));
    test.hub.take_calls();

    test.accept_everything();
    test.press("enter");
    assert_eq!(
        test.hub.take_calls(),
        decides(
            json!("plan"),
            json!({"decision": "ask_for_changes", "note": "Smaller steps"})
        )
    );
    assert!(!test.is_shown("failure"));
    assert!(!test.is_shown("note"));
}

#[gpui::test]
fn what_the_user_chose_is_still_there_in_the_next_proposal(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Proposed, cx);
    test.open("sessions");
    test.click("more of sessions");
    test.press("escape");
    test.change(|state| {
        let mut next = state.plans[0].clone();
        next.id = PlanId(5);
        next.proposed_ms = 5;
        next.branches[1].title = "Pay as a guest".into();
        state.plans[0].state = PlanState::ChangesWanted {
            note: "Another title".into(),
        };
        state.plans.push(next);
    });
    assert_eq!(test.shown_plan(), Some(5));
    test.click("approve");
    let calls = test.hub.take_calls();
    assert_eq!(calls[0].1["id"], 5);
    assert_eq!(calls[0].1["decision"]["limits"], json!({"sessions": 4}));
}

#[gpui::test]
fn a_cancelled_plan_can_be_opened_explicitly_beside_an_active_one(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Proposed, cx);
    test.change(|state| {
        let mut active = state.plans[0].clone();
        active.id = PlanId(5);
        state.plans[0].state = PlanState::Cancelled;
        state.plans.push(active);
    });
    assert_eq!(test.shown_plan(), Some(5));
    test.view.update_in(test.cx, |view, window, cx| {
        view.show_explicitly(PlanId(4), cx);
        view.show_branch_details(&BranchId("sessions".into()), window, cx);
        assert!(view.detail.is_some());
    });
    test.change(|state| state.plans[1].title = "Another plan".into());
    assert_eq!(test.shown_plan(), Some(4));
    test.view
        .update(test.cx, |view, cx| view.show(PlanId(5), cx));
    assert_eq!(test.shown_plan(), Some(5));
}

#[gpui::test]
fn another_plan_does_not_replace_the_one_in_use(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Proposed, cx);
    let propose = |id: u64| {
        move |state: &mut ProjectState| {
            let mut next = state.plans[0].clone();
            next.id = PlanId(id);
            next.proposed_ms = id;
            state.plans.push(next);
        }
    };
    test.change(propose(5));
    assert_eq!(test.shown_plan(), Some(5));

    test.open("sessions/visit");
    test.change(propose(6));
    assert_eq!(test.shown_plan(), Some(5));
    test.click("waiting-plan");
    assert_eq!(test.shown_plan(), Some(6));
}

#[gpui::test]
fn nothing_moves_under_the_pointer(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Proposed, cx);
    let before = test.at("cart/cart");
    test.move_pointer(before.center());
    test.change(|state| {
        let branch = &mut state.plans[0].branches[0];
        for id in ["a", "b", "c"] {
            let mut step = branch.steps[0].clone();
            step.draft.id = StepId(id.into());
            branch.steps.push(step);
        }
    });
    assert_eq!(test.at("cart/cart"), before);
    assert!(!test.is_shown("sessions"));
}

#[gpui::test]
fn everything_can_be_reached_with_the_keyboard(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Proposed, cx);
    test.press("right");
    assert_eq!(test.selected(), "project manager");
    test.press("right right right");
    assert_eq!(test.selected(), "sessions/review-visit");
    test.press("enter");
    assert!(test.is_shown("plan-detail"));
    test.press("escape");
    assert!(!test.is_shown("plan-detail"));

    test.press("shift-tab");
    test.press_enter_on_button();
    let calls = test.hub.take_calls();
    assert_eq!(calls[0].1["decision"]["decision"], "approve");
}

#[gpui::test]
fn a_step_that_failed_can_be_sent_back_or_accepted(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Failed, cx);
    test.open("cart/cart");
    test.click("send-step-back");
    test.cx.simulate_input("Sum up again");
    test.press("enter");
    test.click("accept-step");
    let decides = |decision: Value| {
        let step = json!({"plan": 4, "branch": "cart", "revision": 0, "step": "cart", "decision": decision});
        ("plan.decide_step", step)
    };
    assert_eq!(
        test.hub.take_calls(),
        [
            decides(json!({"decision": "send_back", "note": "Sum up again"})),
            decides(json!({"decision": "accept"})),
        ]
    );
}

#[gpui::test]
fn a_branch_manager_deals_with_a_failed_step_itself(cx: &mut TestAppContext) {
    let mut state = example_project(Example::Running);
    state.plans[0].branches[0].steps[1].state = StepState::Failed {
        reason: "It ended without an answer.".into(),
    };
    let mut test = Test::new(state, cx);
    test.open("sessions/review-visit");
    assert!(test.is_shown("plan-detail"));
    assert!(!test.is_shown("accept-step"));
}

#[gpui::test]
fn a_merge_can_be_stopped_or_sent_back_while_it_is_checked_or_refused(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Ready, cx);
    let events = test.events();
    test.open("sessions");
    test.click("review-branch");
    assert_eq!(
        *events.borrow(),
        [PlanViewEvent::ReviewChanges {
            folder: "/intendo/sessions".into(),
            since: "3f2a91c".into(),
        }]
    );

    test.click("merge-branch");
    assert_eq!(test.decisions(), [json!({"decision": "merge"})]);

    test.set_merging(Merging::Checking);
    assert!(!test.is_shown("merge-branch"));
    test.click("stop-merge");
    test.click("merge-unchecked");
    let decided = ["stop_merge", "merge_unchecked"];
    assert_eq!(test.decisions(), decided.map(|it| json!({"decision": it})));

    test.set_merging(Merging::Refused(Refusal {
        reason: "both changed the same lines in src/session.rs".into(),
        printed: None,
    }));
    assert!(test.is_shown("failure"));
    assert!(!test.is_shown("merge-unchecked"), "it can't be merged");
    test.click("send-refusal-back");
    test.press("enter");
    let decisions = test.decisions();
    assert_eq!(decisions[0]["decision"], "send_back");
}

#[gpui::test]
fn the_user_can_merge_in_spite_of_a_check(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::NotMerged, cx);
    test.open("sessions");
    assert!(test.is_shown("failure"));
    test.click("merge-unchecked");
    assert_eq!(test.decisions(), [json!({"decision": "merge_unchecked"})]);
}

#[gpui::test]
fn a_branch_that_changed_nothing_is_only_closed(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::ToRead, cx);
    test.open("sessions");
    for button in [
        "merge-branch",
        "push-branch",
        "review-branch",
        "discard-branch",
    ] {
        assert!(!test.is_shown(button), "{button}");
    }
    assert!(test.is_shown("send-branch-back"));
    test.click("close-branch");
    assert_eq!(test.decisions(), [json!({"decision": "close"})]);
}

#[gpui::test]
fn as_a_toolbar_it_is_only_what_can_be_done(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Ready, cx);
    test.open("sessions");
    let actions = test.view.read_with(test.cx, |view, _| {
        let actions = view.detail.as_ref().unwrap().actions.clone();
        actions.downcast::<BranchActions>().unwrap()
    });
    let as_toolbar = |of, test: &mut Test| {
        actions.update(test.cx, |actions, cx| actions.show_as_toolbar(of, cx));
        test.cx.run_until_parked();
    };
    as_toolbar(ToolbarOf::Files, &mut test);
    for button in ["run-branch", "review-branch", "merge-branch"] {
        assert!(test.is_shown(button), "{button}");
    }
    assert!(!test.is_shown("discard-branch"));
    as_toolbar(ToolbarOf::Changes, &mut test);
    assert!(!test.is_shown("review-branch"));

    // Whoever writes them is in another window, maybe.
    test.cx.update(|_, cx| {
        let work = UnfinishedWork::global(cx);
        let comments = Unfinished {
            comments: 2,
            files: 0,
        };
        let branch = BranchId("sessions".into());
        work.update(cx, |work, cx| {
            work.set(PlanId(4), &branch, None, comments, cx)
        });
    });
    test.cx.run_until_parked();
    test.click("merge-branch");
    assert_eq!(test.hub.take_calls(), []);
    test.click("confirm");
    assert_eq!(test.decisions(), [json!({"decision": "merge"})]);
}

#[gpui::test]
async fn it_says_when_a_merge_does_not_reach_the_project(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    for (is_on, is_said) in [("main", false), ("cleanup", true)] {
        let root = tempfile::tempdir().unwrap();
        let git = root.path().join(".git");
        for folder in ["objects", "refs"] {
            std::fs::create_dir_all(git.join(folder)).unwrap();
        }
        std::fs::write(git.join("HEAD"), format!("ref: refs/heads/{is_on}\n")).unwrap();

        // The window shows another folder, as it does for the files of a branch.
        let mut state = example_project(Example::Ready);
        state.root = root.path().to_owned();
        let mut test = Test::new(state, cx);
        test.open("sessions");
        let actions = test.view.read_with(test.cx, |view, _| {
            let actions = view.detail.as_ref().unwrap().actions.clone();
            actions.downcast::<BranchActions>().unwrap()
        });
        test.cx
            .condition(&actions, |actions, _| actions.project_is_on().is_some())
            .await;
        test.cx.run_until_parked();
        assert_eq!(test.is_shown("goes-elsewhere"), is_said, "{is_on}");
    }
}

#[gpui::test]
fn it_asks_before_something_is_lost_or_stopped(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Running, cx);
    test.open("cart");
    test.click("discard-branch");
    test.click("stop-plan");
    assert_eq!(test.hub.take_calls(), []);
    test.click("confirm");
    let calls = test.hub.take_calls();
    assert_eq!(calls[0].1["decision"], json!({"decision": "drop"}));
    test.click("confirm-stop");
    assert_eq!(
        test.hub.take_calls(),
        decides(json!("plan"), json!({"decision": "stop"}))
    );
}

#[gpui::test]
fn uncommitted_changes_are_warned_about(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Proposed, cx);
    assert!(!test.is_shown("uncommitted-changes"));
    test.view.update(test.cx, |view, cx| {
        view.set_has_uncommitted_changes(true, cx)
    });
    test.cx.run_until_parked();
    assert!(test.is_shown("uncommitted-changes"));
}

#[gpui::test]
fn only_what_is_seen_of_a_big_plan_is_drawn(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Biggest, cx);
    assert!(test.is_shown("branch-0/s0"));
    assert!(!test.is_shown("branch-11/s19"));

    test.scroll(-50000., -50000.);
    assert!(test.is_shown("branch-11/s19"));
    assert!(!test.is_shown("branch-0/s0"));
}

#[gpui::test]
fn zooming_to_fit_shows_the_whole_plan(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Running, cx);
    test.cx.simulate_resize(size(px(560.), px(500.)));
    test.cx.run_until_parked();
    assert!(!test.is_shown("sessions/tests"));
    test.click("zoom-to-fit");
    for card in ["project-manager", "sessions/tests", "search"] {
        assert!(test.is_shown(card), "{card}");
    }
}

#[gpui::test]
fn a_new_plan_opens_with_its_width_in_view_while_cards_can_be_read(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Empty, cx);
    test.cx.simulate_resize(size(px(1000.), px(900.)));
    test.change(|state| state.plans = example_project(Example::Proposed).plans);
    test.cx.update(|window, cx| window.simulate_next_frame(cx));
    test.cx.run_until_parked();
    assert!(test.at("sessions/tests").right() <= px(1000.));
    assert_ne!(test.zoom(), "100 %");
}

#[gpui::test]
fn a_plan_that_gets_its_steps_is_zoomed_to_its_new_width(cx: &mut TestAppContext) {
    let mut planned = example_project(Example::Running);
    let mut unplanned = planned.clone();
    for branch in &mut unplanned.plans[0].branches {
        branch.steps.clear();
        branch.manager = planned.plans[0].branches[0].manager.clone();
    }
    planned.plans[0].branches.truncate(1);
    unplanned.plans[0].branches.truncate(1);
    let mut test = Test::new(unplanned, cx);
    test.cx.simulate_resize(size(px(800.), px(900.)));
    let on_the_chart = test.at("plan-chart").center();
    test.move_pointer(on_the_chart);
    test.cx.update(|window, cx| window.simulate_next_frame(cx));
    test.cx.run_until_parked();
    assert_eq!(test.zoom(), "100 %");

    test.change(|state| state.plans = planned.plans);
    test.cx.update(|window, cx| window.simulate_next_frame(cx));
    test.cx.run_until_parked();
    assert_eq!(test.zoom(), "100 %", "nothing moves under the pointer");

    // Where the pointer is after the plan was approved.
    let below = test.at("stop-plan").center();
    test.move_pointer(below);
    test.cx.update(|window, cx| window.simulate_next_frame(cx));
    test.cx.run_until_parked();
    assert_ne!(test.zoom(), "100 %");
}

#[gpui::test]
fn zoomed_far_out_a_card_only_says_what_it_is(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Proposed, cx);
    assert!(test.is_shown("agent of cart/cart"));
    for _ in 0..3 {
        test.click("zoom-out");
    }
    assert!(test.is_shown("cart/cart"));
    assert!(!test.is_shown("agent of cart/cart"));
    test.click("cart/cart");
    assert!(test.is_shown("plan-detail"));
}

#[gpui::test]
fn the_board_holds_still_under_the_pointer(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Running, cx);
    test.view.update(test.cx, |view, cx| {
        view.shows = Layouts::Board;
        cx.notify();
    });
    test.cx.run_until_parked();
    let before = test.at("board cart/cart");
    test.move_pointer(before.center());
    test.change(|state| state.plans[0].branches[1].steps[0].state = StepState::done("Added"));
    assert_eq!(test.at("board cart/cart"), before);
    test.move_pointer(point(px(1.), px(1.)));
    assert!(test.at("board cart/cart").left() > before.right());
}

#[gpui::test]
fn without_a_plan_it_says_what_to_do(cx: &mut TestAppContext) {
    let mut test = Test::of(Example::Empty, cx);
    assert!(test.is_shown("no-plan"));
    test.change(|state| state.plans = example_project(Example::Proposed).plans);
    assert!(test.is_shown("approve"));
}
