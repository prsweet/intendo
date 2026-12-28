use agent_hub_client::{
    Agent, AgentChoice, AgentStatus, BranchState, BranchWait, FileProblem, Need, OpenPoint, Party,
    Permission, PlanChange, PlanId, PlanState, PointAuthor, PointId, PointState, ProjectState,
    Seat, Step, StepDraft, StepId, StepKind, StepState, Tool, Waiting, WaitingItem, WaitsFor,
};
use gpui::{Focusable, Modifiers, TestAppContext, UpdateGlobal, VisualTestContext};
use intendo_modes::Mode;
use settings::SettingsStore;

use super::*;
use crate::agent_panel::herdr::{
    Place,
    test_project::{TestPanel, project_with_branches},
};

fn needs(address: &str, need: Need) -> Agent {
    Agent {
        name: "June".into(),
        address: address.into(),
        status: AgentStatus::NeedsUser(need),
        ..Agent::default()
    }
}

fn permission() -> Need {
    Need::Permission(Permission {
        id: 7,
        tool: "Bash".into(),
        detail: "git status".into(),
    })
}

fn rows(project: &ProjectState) -> Vec<Row> {
    project
        .waiting()
        .into_iter()
        .map(|item| Row::describe(project, item))
        .collect()
}

#[test]
fn an_agent_opens_its_own_terminal_unless_permission_can_be_answered_here() {
    let mut state = project_with_branches(&[]);
    for (need, text) in [
        (Need::Start, "Asks something in its terminal"),
        (Need::Screen, "Asks something in its terminal"),
        (Need::Unfinished, "Stopped before handing in the work"),
        (Need::ModelLimit, "Reached the model’s usage limit"),
    ] {
        state.agents = vec![needs("t1", need)];
        let row = rows(&state).pop().unwrap();
        assert_eq!(row.what, text);
        assert_eq!(row.action, RowAction::Terminal("t1".into()));
        assert_eq!(row::terminal_label(&row.who), "Open June’s terminal");
        assert!(row.since.is_none());
    }
    state.agents = vec![needs(
        "t1",
        Need::Answer {
            question: "Which store?".into(),
        },
    )];
    let row = rows(&state).pop().unwrap();
    assert_eq!(row.what, "Which store?");
    assert_eq!(row.action, RowAction::Question("t1".into()));
    state.agents[0].status = AgentStatus::Error;
    assert_eq!(rows(&state)[0].what, "Stopped with an error");

    state.agents = vec![needs("t9", permission())];
    let row = rows(&state).pop().unwrap();
    assert!(row.what.contains("Bash"));
    assert_eq!(
        row.action,
        RowAction::Permission {
            id: 7,
            detail: "git status".into(),
            allow_label: "Allow once",
        }
    );
    for change in [Tool::NameAgent, Tool::LeadProject] {
        state.agents = vec![needs(
            "t9",
            Need::Permission(Permission {
                id: 8,
                tool: change.name().into(),
                detail: "June".into(),
            }),
        )];
        assert!(matches!(
            rows(&state)[0].action,
            RowAction::Permission {
                allow_label: "Allow",
                ..
            }
        ));
    }
}

#[test]
fn plans_and_changes_name_the_proposer_and_open_the_same_map() {
    let mut state = project_with_branches(&["api"]);
    let row = rows(&state).pop().unwrap();
    assert_eq!(row.who, "manager");
    assert!(row.what.contains("Shop"));
    assert_eq!(row.action, RowAction::Plan(PlanId(3)));

    let plan = &mut state.plans[0];
    plan.state = PlanState::Running;
    plan.change = Some(PlanChange {
        number: 1,
        by: Party {
            name: "Eli".into(),
            address: None,
        },
        why: "Add a check".into(),
        branches: Vec::new(),
        proposed_ms: 1,
    });
    let row = rows(&state).pop().unwrap();
    assert_eq!(row.who, "Eli");
    assert!(row.what.contains("changes"));
    assert_eq!(row.action, RowAction::Plan(PlanId(3)));
}

#[test]
fn every_branch_leads_to_its_result_for_review() {
    let state = project_with_branches(&["api"]);
    let branch = &state.plans[0].branches[0].id;
    for (reason, words) in [
        (BranchWait::Read, "Read the result"),
        (BranchWait::Merge, "before merging"),
        (BranchWait::Refused, "could not be merged"),
        (BranchWait::Failed, "failed"),
    ] {
        let item = Waiting {
            what: WaitingItem::Branch(PlanId(3), branch, reason),
            since_ms: None,
        };
        let row = Row::describe(&state, item);
        assert_eq!(row.action, RowAction::Branch(PlanId(3), branch.clone()));
        assert!(row.what.contains(words));
        assert!(row.since.is_none());
    }
}

#[test]
fn the_point_has_its_author_and_the_file_has_its_problem() {
    let mut state = project_with_branches(&[]);
    state.points.push(OpenPoint {
        id: PointId(1),
        text: "Decide on tax rates".into(),
        added_by: PointAuthor::Chat("Mira".into()),
        at_ms: 1,
        state: PointState::Open {
            waits_for: WaitsFor::User,
        },
    });
    state.problems.push(FileProblem {
        path: "agents/worker/agent.md".into(),
        problem: "Choose a command".into(),
    });
    let rows = rows(&state);
    assert_eq!(rows[0].who, "Mira");
    assert_eq!(rows[0].since.unwrap().timestamp_millis(), 1);
    assert!(rows[0].what.contains("Decide on tax rates"));
    assert_eq!(rows[0].action, RowAction::Point(PointId(1)));
    assert_eq!(rows[1].who, "agent.md");
    assert_eq!(rows[1].what, "Choose a command");
    assert_eq!(
        rows[1].action,
        RowAction::File(state.problems[0].path.clone())
    );
}

#[test]
fn twenty_entries_keep_their_order_and_long_names_keep_their_address() {
    let mut state = project_with_branches(&[]);
    state.agents = (1..=20)
        .rev()
        .map(|number| Agent {
            name: "インド".repeat(16),
            needs_user_since_ms: (number != 20).then_some(number * 60_000),
            ..needs(&format!("t{number}"), Need::Screen)
        })
        .collect();
    let rows = rows(&state);
    assert_eq!(rows.len(), 20);
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(row.who, "インド".repeat(16));
        assert!(row::terminal_label(&row.who).contains("…"));
        assert_eq!(row.action, RowAction::Terminal(format!("t{}", index + 1)));
        assert_eq!(row.since.is_some(), index < 19);
    }
}

fn set_overview(value: Option<bool>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        SettingsStore::update_global(cx, |store, cx| {
            store.update_user_settings(cx, |content| {
                content.terminal.get_or_insert_default().agent_work_overview = value;
            });
        });
    });
    cx.run_until_parked();
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx.debug_bounds(selector).unwrap();
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

fn press_enter(cx: &mut VisualTestContext) {
    // GPUI clicks a focused button on release. simulate_keystrokes only sends the press.
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
}

#[gpui::test]
async fn the_original_cards_are_the_default(cx: &mut TestAppContext) {
    let (test, mut cx) = TestPanel::open(cx).await;
    let mut state = project_with_branches(&["api"]);
    state.agents.push(needs("t1", Need::Screen));
    test.set(state, &mut cx);
    assert!(cx.debug_bounds("card-t1").is_some());
    assert!(cx.debug_bounds("waiting-list").is_none());
}

#[gpui::test]
async fn switching_an_open_panel_keeps_a_failed_permission_answer(cx: &mut TestAppContext) {
    let (test, mut cx) = TestPanel::open(cx).await;
    let mut state = project_with_branches(&[]);
    state.agents.push(needs("t1", permission()));
    test.set(state.clone(), &mut cx);
    assert!(cx.debug_bounds("Allow-7").is_some());
    set_overview(Some(true), &mut cx);
    assert!(cx.debug_bounds("card-t1").is_none());
    click("Allow once-7", &mut cx);
    assert!(cx.debug_bounds("waiting-error").is_some());
    set_overview(None, &mut cx);
    assert!(cx.debug_bounds("Allow-7").is_some());
    set_overview(Some(true), &mut cx);
    assert!(cx.debug_bounds("waiting-error").is_some());
    state.agents.clear();
    test.set(state, &mut cx);
    assert!(cx.debug_bounds("waiting-list").is_none());
}

#[gpui::test]
async fn an_open_request_labels_the_existing_swarm_terminal(cx: &mut TestAppContext) {
    use agent_hub_client::{Outcome, Request, RequestId};

    let (test, mut cx) = TestPanel::open(cx).await;
    let mut state = project_with_branches(&[]);
    state.agents.push(test.run_agent("june", &mut cx));
    state.requests.push(Request {
        id: RequestId(5),
        project: state.project.clone(),
        from: Party {
            name: "Captain".into(),
            address: None,
        },
        to: Party {
            name: "June".into(),
            address: Some("june".into()),
        },
        task: "Review the cart".into(),
        asked_ms: 1,
        finished_ms: None,
        outcome: Outcome::Working,
    });
    test.set(state.clone(), &mut cx);
    test.show(Page::Own, &mut cx);
    let terminal = test.terminal("june", &cx);
    assert!(cx.debug_bounds("requester-june").is_none());
    set_overview(Some(true), &mut cx);
    click("requester-june", &mut cx);
    assert_eq!(
        test.panel
            .read_with(&cx, |panel, _| panel.active_terminal_id()),
        Some(terminal)
    );
    set_overview(None, &mut cx);
    assert!(cx.debug_bounds("requester-june").is_none());
    set_overview(Some(true), &mut cx);
    assert!(cx.debug_bounds("requester-june").is_some());
    state.requests[0].outcome = Outcome::NoReply {
        screen: String::new(),
    };
    test.set(state, &mut cx);
    assert!(cx.debug_bounds("requester-june").is_none());
    assert_eq!(test.tiles(&Page::Own, &cx), [terminal]);
}

#[gpui::test]
async fn a_point_opens_the_manager_or_can_be_closed_even_without_one(cx: &mut TestAppContext) {
    use agent_hub_client::{Call, OpenPoints, UserPoints};
    use agent_hub_store::test_hub::TestHub;

    let (test, mut cx) = TestPanel::open(cx).await;
    set_overview(Some(true), &mut cx);
    let mut state = project_with_branches(&[]);
    state.agents.push(Agent {
        seat: Some(Seat::ProjectManager),
        ..test.run_agent("captain", &mut cx)
    });
    state.agents.push(test.run_agent("june", &mut cx));
    state.points.push(OpenPoint {
        id: PointId(7),
        text: "Which store?".into(),
        added_by: PointAuthor::Chat("June".into()),
        at_ms: 1,
        state: PointState::Open {
            waits_for: WaitsFor::User,
        },
    });
    test.set(state.clone(), &mut cx);
    test.show(Page::Own, &mut cx);
    cx.dispatch_action(FocusWaitingList);
    cx.dispatch_action(menu::SelectNext);
    press_enter(&mut cx);
    assert_eq!(test.place(&cx), Place::Manager);
    assert!(cx.debug_bounds("waiting-point-7").is_some());

    state.agents.remove(0);
    test.set(state.clone(), &mut cx);
    test.show(Page::Own, &mut cx);
    let hub = cx.update(|_, cx| TestHub::init(cx));
    cx.dispatch_action(FocusWaitingList);
    cx.dispatch_action(menu::SelectNext);
    press_enter(&mut cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("waiting-error").is_some());
    hub.answer(|_| Ok(serde_json::json!([])));
    click("done-point-7", &mut cx);
    assert!(cx.debug_bounds("waiting-error").is_none());
    // A second click before the project update must not send the same answer twice.
    click("done-point-7", &mut cx);
    let calls = hub
        .take_calls()
        .into_iter()
        .filter(|(method, _)| *method == UserPoints::METHOD)
        .map(|(_, value)| serde_json::from_value::<UserPoints>(value).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(calls.len(), 2);
    for call in calls {
        assert!(matches!(call.action, OpenPoints::Close {
            id: PointId(7), result, users_words: None
        } if result == "Done by the user"));
    }
    state.points[0].state = PointState::Done {
        by: PointAuthor::User,
        at_ms: 2,
        result: "Done by the user".into(),
        users_words: None,
    };
    test.set(state, &mut cx);
    assert!(cx.debug_bounds("waiting-list").is_none());
}

#[gpui::test]
async fn the_terminal_keeps_its_text_and_focus_as_the_list_changes(cx: &mut TestAppContext) {
    let (test, mut cx) = TestPanel::open(cx).await;
    set_overview(Some(true), &mut cx);
    let mut state = project_with_branches(&[]);
    state.agents.push(Agent {
        name: "Captain".into(),
        address: "t1".into(),
        seat: Some(Seat::ProjectManager),
        ..Agent::default()
    });
    test.set(state.clone(), &mut cx);
    let terminal = test.panel.update_in(&mut cx, |panel, window, cx| {
        let id = panel
            .show_test_agent("t1", "Still here", window, cx)
            .unwrap();
        panel.show_manager(window, cx);
        id
    });
    cx.run_until_parked();
    let check = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let panel = test.panel.read(cx);
            assert_eq!(panel.active_terminal_id(), Some(terminal));
            let view = &panel.terminals[&terminal].view;
            assert!(view.focus_handle(cx).contains_focused(window, cx));
            assert!(
                view.read(cx)
                    .terminal()
                    .read(cx)
                    .get_content()
                    .contains("Still here")
            );
        });
    };
    check(&mut cx);
    state
        .agents
        .extend((2..=21).map(|index| needs(&format!("t{index}"), Need::Screen)));
    test.set(state.clone(), &mut cx);
    check(&mut cx);
    assert!(cx.debug_bounds("waiting-agent-t4").is_some());
    assert!(cx.debug_bounds("waiting-agent-t5").is_none());
    click("more-waiting", &mut cx);
    assert!(cx.debug_bounds("waiting-agent-t5").is_some());
    let panel = cx.debug_bounds("work-overview").unwrap();
    let strip = cx.debug_bounds("waiting-list").unwrap();
    assert!(strip.size.height <= panel.size.height / 3. + px(1.));
    check(&mut cx);
    cx.dispatch_action(FocusWaitingList);
    press_enter(&mut cx);
    assert!(cx.debug_bounds("waiting-agent-t2").is_none());
    check(&mut cx);
    let saved = test.panel.read_with(&cx, |panel, _| panel.herdr.to_save());
    assert!(saved.waiting_folded);
    click("fold-waiting", &mut cx);
    check(&mut cx);
    state.agents.truncate(2);
    test.set(state.clone(), &mut cx);
    check(&mut cx);
    test.panel.update(&mut cx, |panel, cx| {
        panel.restore_layout(saved, cx);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("waiting-agent-t2").is_none());
    test.panel
        .update_in(&mut cx, |panel, window, cx| panel.show_waiting(window, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("waiting-agent-t2").is_some());
    cx.update(|window, cx| {
        let panel = test.panel.read(cx);
        assert!(panel.herdr.waiting_list.heading.is_focused(window));
        assert!(!panel.herdr.to_save().waiting_folded);
    });
    cx.dispatch_action(menu::Cancel);
    check(&mut cx);
    state.agents.truncate(1);
    test.set(state, &mut cx);
    assert!(cx.debug_bounds("waiting-list").is_none());
    check(&mut cx);
}

#[gpui::test]
async fn the_keyboard_opens_details_and_the_named_terminal(cx: &mut TestAppContext) {
    let (test, mut cx) = TestPanel::open(cx).await;
    set_overview(Some(true), &mut cx);
    let mut state = project_with_branches(&[]);
    state.agents.push(Agent {
        seat: Some(Seat::ProjectManager),
        ..test.run_agent("captain", &mut cx)
    });
    state.agents.push(Agent {
        status: AgentStatus::NeedsUser(Need::Answer {
            question: "Which store?".into(),
        }),
        ..test.run_agent("june", &mut cx)
    });
    test.set(state, &mut cx);
    test.panel
        .update_in(&mut cx, |panel, window, cx| panel.show_manager(window, cx));
    cx.run_until_parked();
    cx.dispatch_action(FocusWaitingList);
    cx.dispatch_action(menu::SelectNext);
    press_enter(&mut cx);
    assert!(cx.debug_bounds("waiting-detail").is_some());
    cx.dispatch_action(menu::Cancel);
    cx.update(|window, cx| {
        assert!(
            test.panel
                .read(cx)
                .activation_focus_handle(cx)
                .contains_focused(window, cx)
        );
    });
    cx.dispatch_action(FocusWaitingList);
    cx.dispatch_action(menu::SelectNext);
    cx.dispatch_action(menu::SelectNext);
    press_enter(&mut cx);
    let june = test.terminal("june", &cx);
    cx.update(|window, cx| {
        let panel = test.panel.read(cx);
        assert_eq!(panel.active_terminal_id(), Some(june));
        assert!(
            panel
                .activation_focus_handle(cx)
                .contains_focused(window, cx)
        );
    });
}

#[gpui::test]
async fn view_changes_shows_the_branch_beside_the_same_terminal(cx: &mut TestAppContext) {
    let (test, mut cx) = TestPanel::open(cx).await;
    set_overview(Some(true), &mut cx);
    cx.simulate_resize(gpui::size(px(1600.), px(900.)));
    let mut state = project_with_branches(&["api"]);
    state.agents.push(Agent {
        seat: Some(Seat::ProjectManager),
        ..test.run_agent("captain", &mut cx)
    });
    let plan = &mut state.plans[0];
    plan.state = PlanState::Running;
    let branch = &mut plan.branches[0];
    let page = Page::Branch(plan.id, branch.id.clone());
    branch.state = BranchState::ready("Updated the API");
    let mut step = Step::new(StepDraft {
        id: StepId("write".into()),
        title: "Update the API".into(),
        task: "Keep callers working".into(),
        advice: None,
        who: AgentChoice::saved("developer"),
        kind: StepKind::Write { check: None },
        after: Vec::new(),
    });
    step.state = StepState::done("Updated the API");
    branch.steps.push(step);
    test.set(state, &mut cx);
    let workspace = test
        .panel
        .read_with(&cx, |panel, _| panel.workspace.clone());
    workspace
        .update_in(&mut cx, |workspace, window, cx| {
            intendo_modes::set_mode(workspace, Mode::Ai, window, cx)
        })
        .unwrap();
    cx.run_until_parked();
    cx.update(|window, cx| window.simulate_next_frame(cx));
    let terminal = test.terminal("captain", &cx);
    click("view-changes", &mut cx);
    let review = cx.debug_bounds("finished-branch").unwrap();
    let manager = cx.debug_bounds("project-manager-terminal").unwrap();
    assert!(manager.right() <= review.left());
    assert!(cx.debug_bounds("changed-files").is_some());
    assert_eq!(test.place(&cx), Place::Page(page));
    assert_eq!(test.terminal("captain", &cx), terminal);
    assert_eq!(
        test.panel
            .read_with(&cx, |panel, _| panel.active_terminal_id()),
        Some(terminal)
    );
}
