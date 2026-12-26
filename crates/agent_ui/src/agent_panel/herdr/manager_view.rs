//! Manager: the project manager in its terminal and the chart of what it plans, or
//! how to start one.

use std::{cell::Cell, ops::RangeInclusive, rc::Rc};

use agent_files::PROJECT_MANAGER;
use agent_hub_client::{AgentChoice, NewAgent, PlanState, Role, StartManager};
use agent_picker::{AgentOptions, AgentPicker};
use gpui::{DragMoveEvent, canvas, relative};

use super::*;

/// Narrower than this, the chart is over the terminal instead of beside it.
const ROOM_FOR_BOTH: Pixels = px(900.);
/// Both can still be used at the end of what the user can drag.
const CHART_SHARE: RangeInclusive<f32> = 0.25..=0.75;

struct DraggedEdge;

impl Render for DraggedEdge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

#[derive(Default)]
pub(super) struct ManagerView {
    /// What the user chose, before that the saved manager or a CLI that is suited.
    chosen: Option<AgentChoice>,
    /// Whether the user is about to replace the one that runs.
    is_replacing: bool,
    start: Start,
    chart: Chart,
    width: Rc<Cell<Pixels>>,
}

#[derive(Default)]
enum Start {
    #[default]
    NotAsked,
    OnItsWay,
    Failed(SharedString),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Chart {
    /// Shown as long as there is a plan to decide about or to follow.
    #[default]
    WhenThereIsAPlan,
    Opened,
    Closed,
}

impl Chart {
    fn is_shown(self, project: &ProjectState) -> bool {
        match self {
            Self::WhenThereIsAPlan => project.plans.iter().any(|plan| plan.state.is_open()),
            Self::Opened => !project.plans.is_empty(),
            Self::Closed => false,
        }
    }
}

fn waits_for_approval(project: &ProjectState) -> bool {
    let mut open_plans = project.plans.iter().filter(|plan| plan.state.is_open());
    open_plans.any(|plan| plan.state == PlanState::Proposed || plan.change.is_some())
}

/// Who plans if the user chooses nobody else. `None` if nothing installed can.
fn default_manager(project: &ProjectState) -> Option<AgentChoice> {
    let mut suited = project
        .clis
        .iter()
        .filter(|cli| cli.roles.contains(&Role::ProjectManager));
    let saved = project.saved.iter().find(|it| it.name == PROJECT_MANAGER);
    if let Some(saved) = saved
        && suited
            .clone()
            .any(|cli| Some(&cli.id) == saved.cli.as_ref())
    {
        return Some(AgentChoice::Saved {
            name: saved.name.clone(),
            model: None,
            effort: None,
        });
    }
    suited.next().map(|cli| {
        AgentChoice::New(NewAgent {
            name: PROJECT_MANAGER.into(),
            cli: cli.id.clone(),
            model: None,
            effort: None,
            instructions: String::new(),
            why: String::new(),
        })
    })
}

/// The first one that is made is what the project has from then on.
fn as_manager(mut choice: AgentChoice, project: &ProjectState) -> AgentChoice {
    if let AgentChoice::New(agent) = &mut choice
        && !project.saved.iter().any(|it| it.name == PROJECT_MANAGER)
    {
        agent.name = PROJECT_MANAGER.into();
    }
    choice
}

impl AgentPanel {
    pub(super) fn manager_terminal(&self, cx: &App) -> Option<TerminalId> {
        let manager = self.herdr.project_state(cx)?.project_manager()?;
        self.terminal_at(&manager.address, cx)
    }

    pub(super) fn open_manager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.herdr.project_state(cx);
        let manager = project.and_then(|project| project.project_manager());
        if let Some(address) = manager.map(|manager| manager.address.clone()) {
            self.open_agent(&address, window, cx);
        }
    }

    /// Has the user see this plan when they look at Manager.
    pub(super) fn reveal_plan(&mut self, plan: PlanId, cx: &mut Context<Self>) {
        self.herdr.manager.chart = Chart::WhenThereIsAPlan;
        if let Some(project) = &self.herdr.project {
            project.plan_view.update(cx, |view, cx| view.show(plan, cx));
        }
        cx.notify();
    }

    /// The branches of a plan start without what is not committed yet.
    pub(super) fn tell_chart_of_changes(&self, cx: &mut Context<Self>) {
        let Some(project) = &self.herdr.project else {
            return;
        };
        let has_changes = self
            .manager_terminal(cx)
            .and_then(|terminal_id| self.herdr.tracked.get(&terminal_id))
            .and_then(|folder| self.herdr.changes.read(cx).summary(folder))
            .is_some_and(|summary| !summary.files.is_empty());
        project.plan_view.update(cx, |view, cx| {
            view.set_has_uncommitted_changes(has_changes, cx)
        });
    }

    pub(super) fn begin_replacing_manager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.herdr.manager.is_replacing = true;
        self.show_manager(window, cx);
    }

    fn keep_manager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.herdr.manager.is_replacing = false;
        self.herdr.manager.start = Start::NotAsked;
        self.show_manager(window, cx);
    }

    fn start_manager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = &self.herdr.project else {
            return;
        };
        let Some(who) = project.agents.read(cx).state().and_then(|state| {
            let chosen = self.herdr.manager.chosen.clone();
            chosen.or_else(|| default_manager(state))
        }) else {
            return;
        };
        let agents = project.agents.clone();
        let name = who.name().to_owned();
        let directory = agents.update(cx, |agents, _| {
            agents.begin_saving(&name);
            agents.directory().to_path_buf()
        });
        self.herdr.manager.start = Start::OnItsWay;
        let started = agent_hub_store::call(StartManager { directory, who }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let started = started.await;
            this.update_in(cx, |this, window, cx| {
                match started {
                    Ok(_) => {
                        this.herdr.manager = ManagerView {
                            chart: this.herdr.manager.chart,
                            ..ManagerView::default()
                        };
                        this.show_manager(window, cx);
                    }
                    Err(error) => {
                        agents.update(cx, |agents, _| agents.saving_failed(&name));
                        this.herdr.manager.start = Start::Failed(format!("{error:#}").into());
                    }
                }
                cx.notify();
            })
        })
        .detach_and_log_err(cx);
        cx.notify();
    }

    pub(super) fn open_planning_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = self.project_files(cx) else {
            return;
        };
        let path = cx.background_spawn(async move { files.await?.manager_notes_to_edit() });
        self.open_file_at(path, window, cx);
    }

    pub(super) fn open_project_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = self.project_files(cx) else {
            return;
        };
        let path = cx.background_spawn(async move { files.await?.project_memory_to_edit() });
        self.open_file_at(path, window, cx);
    }

    fn close_chart(&mut self, _: &menu::Cancel, window: &mut Window, cx: &mut Context<Self>) {
        self.herdr.manager.chart = Chart::Closed;
        self.show_manager(window, cx);
    }

    /// `None` if there is no plan to show.
    pub(super) fn render_chart_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let project = self.herdr.project_state(cx)?;
        let is_shown = self.herdr.manager.chart.is_shown(project);
        let (label, next) = match is_shown {
            true => ("Hide plan", Chart::Closed),
            false => ("Show plan", Chart::Opened),
        };
        (!project.plans.is_empty()).then(|| {
            div().debug_selector(|| "toggle-plan".into()).child(
                Button::new("toggle-plan", label)
                    .tab_index(0_isize)
                    .label_size(LabelSize::Small)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.herdr.manager.chart = next;
                        cx.notify();
                    })),
            )
        })
    }

    pub(super) fn render_manager(&self, cx: &mut Context<Self>) -> AnyElement {
        let (Some(project), Some(state)) = (&self.herdr.project, self.herdr.project_state(cx))
        else {
            return self.render_waking(cx).into_any_element();
        };
        let view = &self.herdr.manager;
        let has_chart = view.chart.is_shown(state);
        let has_room = view.width.get() >= ROOM_FOR_BOTH;
        // What is to be decided gets more of the window.
        let chart_share = self.herdr.swarm.chart_share.unwrap_or({
            match waits_for_approval(state) {
                true => 0.6,
                false => 0.55,
            }
        });
        let chart = has_chart.then(|| project.plan_view.clone());
        let main = match self.manager_terminal(cx).filter(|_| !view.is_replacing) {
            Some(terminal_id) => self.render_terminal(terminal_id, cx),
            None => self.render_start_page(cx),
        };
        let width = view.width.clone();
        let border = cx.theme().colors().border;
        h_flex()
            .relative()
            .size_full()
            .child(
                canvas(
                    move |bounds, window, _| {
                        let had_room = width.replace(bounds.size.width) >= ROOM_FOR_BOTH;
                        if had_room != (bounds.size.width >= ROOM_FOR_BOTH) {
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(div().h_full().flex_1().min_w_0().child(main))
            .children(chart.map(|chart| {
                div()
                    .debug_selector(|| "chart".into())
                    .map(|this| match has_room {
                        true => this
                            .relative()
                            .flex_none()
                            .h_full()
                            .w(relative(chart_share))
                            .border_l_1()
                            .border_color(border),
                        false => this
                            .absolute()
                            .inset_0()
                            .occlude()
                            .bg(cx.theme().colors().panel_background),
                    })
                    .on_action(cx.listener(Self::close_chart))
                    .child(chart)
                    .when(has_room, |this| this.child(Self::render_chart_edge(cx)))
            }))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedEdge>, _, cx| {
                    let width = event.bounds.right() - event.event.position.x;
                    let share = width / event.bounds.size.width;
                    let share = share.clamp(*CHART_SHARE.start(), *CHART_SHARE.end());
                    this.herdr.swarm.chart_share = Some(share);
                    this.serialize(cx);
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    /// Drags the chart wider or narrower. A double click gives it its usual share back.
    fn render_chart_edge(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        resize_edge("chart-edge", cx)
            .on_drag(DraggedEdge, |_, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| DraggedEdge)
            })
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    this.herdr.swarm.chart_share = None;
                    this.serialize(cx);
                    cx.notify();
                }
            }))
    }

    fn render_start_page(&self, cx: &mut Context<Self>) -> Div {
        let view = &self.herdr.manager;
        let project = self.herdr.project_state(cx);
        let choice = view.chosen.clone().or_else(|| default_manager(project?));
        let options = project.map(AgentOptions::of).unwrap_or_default();
        let is_on_its_way = matches!(view.start, Start::OnItsWay);
        let explanation = match view.is_replacing {
            true => "This begins a new conversation in place of the one that runs. The plans stay.",
            false => {
                "Tell it what you want to build. It draws a plan of who does what, \
                 and nothing starts before you approve it."
            }
        };
        let page = v_flex()
            .size_full()
            .p_4()
            .items_center()
            .justify_center()
            .gap_4()
            .child(
                v_flex()
                    .max_w(rems(28.))
                    .items_center()
                    .gap_1()
                    .child(Headline::new("Start a project manager").size(HeadlineSize::Medium))
                    .child(
                        div()
                            .text_center()
                            .text_ui(cx)
                            .text_color(cx.theme().colors().text_muted)
                            .child(explanation),
                    ),
            );
        let Some(choice) = choice else {
            let missing = "No agent that can plan is installed. Install Claude Code or Codex, \
                           then open the project again.";
            return page.child(Label::new(missing).size(LabelSize::Small));
        };
        let panel = cx.weak_entity();
        let picker = AgentPicker::new(
            "choose-manager",
            Role::ProjectManager,
            choice,
            Rc::new(options),
            move |choice, _, cx| {
                panel
                    .update(cx, |panel, cx| {
                        let project = panel.herdr.project_state(cx);
                        let choice = project.map(|project| as_manager(choice, project));
                        panel.herdr.manager.chosen = choice;
                        cx.notify();
                    })
                    .log_err();
            },
        )
        .tab_index(0)
        .disabled(is_on_its_way);
        let label = match is_on_its_way {
            true => "Starting…",
            false => "Start",
        };
        let start = cx.weak_entity();
        page.child(picker)
            .child(
                h_flex()
                    .gap_2()
                    .when(view.is_replacing, |row| {
                        row.child(
                            Button::new("keep-manager", "Cancel")
                                .tab_index(0_isize)
                                .disabled(is_on_its_way)
                                .on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.keep_manager(window, cx)
                                    }),
                                ),
                        )
                    })
                    .child(div().debug_selector(|| "start-manager".into()).child(
                        plan_view::primary_button(
                            "start-manager",
                            label,
                            is_on_its_way,
                            is_on_its_way,
                            move |window, cx| {
                                start
                                    .update(cx, |this, cx| this.start_manager(window, cx))
                                    .log_err();
                            },
                            cx,
                        ),
                    )),
            )
            .when_some(
                match &view.start {
                    Start::Failed(error) => Some(error.clone()),
                    Start::NotAsked | Start::OnItsWay => None,
                },
                |page, error| {
                    page.child(Label::new(error).size(LabelSize::Small).color(Color::Error))
                },
            )
    }
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{Agent, Seat};
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point};

    use super::{super::test_project::*, *};

    #[test]
    fn the_saved_manager_goes_first_if_it_can_plan() {
        let mut project = project_with_branches(&[]);
        assert_eq!(default_manager(&project), None, "nothing is installed");

        project.clis = vec![
            installed("reader", &[Role::Reader]),
            installed("codex", &[Role::ProjectManager]),
            installed("claude", &[Role::ProjectManager]),
        ];
        let Some(AgentChoice::New(new)) = default_manager(&project) else {
            panic!("the first suited one");
        };
        assert_eq!((new.name.as_str(), new.cli.as_str()), ("manager", "codex"));

        project.saved = vec![saved("manager", Some("claude"))];
        let default = default_manager(&project).unwrap();
        assert!(matches!(&default, AgentChoice::Saved { name, .. } if name == "manager"));
        project.saved = vec![saved("manager", Some("reader"))];
        let default = default_manager(&project).unwrap();
        assert!(matches!(default, AgentChoice::New(_)));
    }

    #[test]
    fn the_first_manager_becomes_the_one_of_the_project() {
        let mut project = project_with_branches(&[]);
        project.clis = vec![installed("claude", &[Role::ProjectManager])];
        let Some(AgentChoice::New(mut new)) = default_manager(&project) else {
            panic!("a new one");
        };
        new.name = "claude-project-manager".into();
        let choice = AgentChoice::New(new);
        assert_eq!(as_manager(choice.clone(), &project).name(), "manager");
        project.saved = vec![saved("manager", Some("claude"))];
        assert_eq!(as_manager(choice.clone(), &project), choice);
    }

    fn click(selector: &'static str, cx: &mut VisualTestContext) {
        let bounds = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }

    /// The user chooses what the project manager runs on, and sees why it did not start.
    #[gpui::test]
    async fn a_manager_is_started_with_what_the_user_chose(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let mut state = project_with_branches(&[]);
        state.clis = vec![installed("claude", &[Role::ProjectManager])];
        test.set(state, &mut cx);
        assert!(cx.debug_bounds("start-manager").is_some());

        click("start-manager", &mut cx);
        test.panel.read_with(&cx, |panel, _| {
            let Start::Failed(error) = &panel.herdr.manager.start else {
                panic!("starting fails without a socket");
            };
            assert!(error.contains("hc socket"), "{error}");
            assert_eq!(panel.active_terminal_id(), None);
        });
    }

    #[gpui::test]
    async fn a_window_that_an_update_left_behind_offers_to_reopen(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        test.set(project_with_branches(&["api"]), &mut cx);
        assert!(cx.debug_bounds("reopen").is_none());
        cx.update(|_, cx| {
            AgentHubStore::fail_test(agent_hub_client::Rejected::HubIsNewer.into(), cx)
        });
        cx.run_until_parked();
        let restarted = cx.expect_restart();
        click("reopen", &mut cx);
        cx.run_until_parked();
        assert!(restarted.now_or_never().is_some_and(|it| it.is_ok()));
    }

    /// The chart is as wide as the user drags it, and stays so.
    #[gpui::test]
    async fn the_chart_is_as_wide_as_the_user_drags_it(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        cx.simulate_resize(gpui::size(px(1600.), px(900.)));
        test.set(project_with_branches(&["api"]), &mut cx);
        let workspace = test
            .panel
            .read_with(&cx, |panel, _| panel.workspace.clone());
        workspace
            .update_in(&mut cx, |workspace, window, cx| {
                intendo_modes::set_mode(workspace, Mode::Ai, window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        // How much room there is, it knows only after it was drawn once.
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        let drag = |by: Pixels, cx: &mut VisualTestContext| {
            let chart = cx.debug_bounds("chart").unwrap();
            // At the line itself.
            let from = point(chart.left(), chart.center().y);
            cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
            // The first move begins to drag, and only the next one is where to.
            for share in [0.5, 1.] {
                let to = from + point(by * share, px(0.));
                cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
            }
            let to = from + point(by, px(0.));
            cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
        };
        let width = |cx: &mut VisualTestContext| cx.debug_bounds("chart").unwrap().size.width;

        let before = width(&mut cx);
        drag(px(200.), &mut cx);
        let narrower = width(&mut cx);
        assert!((before - narrower - px(200.)).abs() < px(6.), "{narrower}");
        test.panel.read_with(&cx, |panel, _| {
            let saved = Swarm::restore(panel.herdr.swarm.to_save());
            assert_eq!(saved.chart_share, panel.herdr.swarm.chart_share);
        });
        // The manager can still be typed to.
        drag(px(-5000.), &mut cx);
        assert!(width(&mut cx) < px(1300.));
    }

    /// A plan is shown beside the manager, can be closed, and returns for a new one.
    #[gpui::test]
    async fn the_chart_is_beside_the_manager_and_returns_for_a_new_plan(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let mut state = project_with_branches(&["api"]);
        let plans = std::mem::take(&mut state.plans);
        state.agents = vec![Agent {
            seat: Some(Seat::ProjectManager),
            ..test.run_agent("t1", &mut cx)
        }];
        test.set(state.clone(), &mut cx);
        let manager = test.terminal("t1", &cx);
        test.panel.read_with(&cx, |panel, _| {
            assert_eq!(panel.active_terminal_id(), Some(manager));
        });
        assert!(cx.debug_bounds("chart").is_none(), "there is no plan yet");

        state.plans = plans;
        test.set(state.clone(), &mut cx);
        assert!(cx.debug_bounds("chart").is_some());
        test.panel.read_with(&cx, |panel, cx| {
            assert_eq!(panel.shown_agents(cx), Some(ShownAgents::Manager));
        });
        click("toggle-plan", &mut cx);
        assert!(cx.debug_bounds("chart").is_none());
        click("toggle-plan", &mut cx);
        assert!(cx.debug_bounds("chart").is_some());
        click("toggle-plan", &mut cx);

        let mut next = state.plans[0].clone();
        next.id = PlanId(9);
        state.plans[0].state = PlanState::Done;
        state.plans.push(next);
        test.set(state, &mut cx);
        assert!(cx.debug_bounds("chart").is_some(), "another plan waits");
    }
}
