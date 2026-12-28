use gpui::{DragMoveEvent, canvas};
use ui::prelude::*;

use super::{AgentPanel, DraggedEdge, NarrowMap, ROOM_FOR_BOTH};

const MAP_HEIGHT: Rems = rems(17.);
const MINIMUM_LINES: usize = 10;

impl AgentPanel {
    pub(in crate::agent_panel::herdr) fn narrow_map(&self, cx: &App) -> NarrowMap {
        let manager = &self.herdr.manager;
        if !self.shows_manager() || manager.is_replacing || self.manager_terminal(cx).is_none() {
            return NarrowMap::Full;
        }
        manager.narrow
    }

    pub(in crate::agent_panel::herdr) fn measure_map_space(
        &self,
        main: Div,
        narrow: NarrowMap,
        cx: &Context<Self>,
    ) -> Div {
        let manager = &self.herdr.manager;
        if !self.shows_manager()
            || manager.is_replacing
            || manager.width.get() >= ROOM_FOR_BOTH
            || !self
                .herdr
                .project_state(cx)
                .is_some_and(|state| manager.chart.is_shown(state))
        {
            return main;
        }
        let Some(terminal) = self
            .manager_terminal(cx)
            .and_then(|id| self.terminals.get(&id))
        else {
            return main;
        };
        let terminal = terminal.view.read(cx).terminal().clone();
        let panel = cx.weak_entity();
        // The terminal snaps rows to device pixels. Its grid already excludes search,
        // the manager header, the recap and everything waiting below it.
        main.on_children_prepainted(move |_, window, cx| {
            let grid = terminal.read(cx).last_content().terminal_bounds;
            let fits = match narrow {
                NarrowMap::Full => {
                    grid.height()
                        >= grid.line_height() * MINIMUM_LINES as f32
                            + MAP_HEIGHT.to_pixels(window.rem_size()).ceil()
                }
                NarrowMap::Below => grid.num_lines() >= MINIMUM_LINES,
            };
            let next = if fits {
                NarrowMap::Below
            } else {
                NarrowMap::Full
            };
            if narrow != next {
                let panel = panel.clone();
                window.defer(cx, move |_, cx| {
                    if let Some(panel) = panel.upgrade() {
                        panel.update(cx, |panel, cx| {
                            panel.herdr.manager.narrow = next;
                            cx.notify();
                        });
                    }
                });
            }
        })
    }

    pub(in crate::agent_panel::herdr) fn render_manager(
        &self,
        swarm: Option<AnyElement>,
        narrow: NarrowMap,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (Some(project), Some(state)) = (&self.herdr.project, self.herdr.project_state(cx))
        else {
            return swarm.unwrap_or_else(|| self.render_waking(cx).into_any_element());
        };
        let view = &self.herdr.manager;
        let in_swarm = swarm.is_some();
        let manager = self.manager_terminal(cx);
        let show_manager = !in_swarm || (self.shows_pinned_manager() && manager.is_some());
        let work = swarm.or_else(|| {
            view.chart.is_shown(state).then(|| {
                div()
                    .debug_selector(|| "chart".into())
                    .size_full()
                    .on_action(cx.listener(Self::close_chart))
                    .child(project.plan_view.clone())
                    .into_any_element()
            })
        });
        let split = show_manager && work.is_some() && view.width.get() >= ROOM_FOR_BOTH;
        let below = !in_swarm && !split && work.is_some() && narrow == NarrowMap::Below;
        let bottom = self.herdr.swarm.manager_below;
        let share = if bottom {
            self.herdr.swarm.bottom_share.unwrap_or(0.24)
        } else {
            self.herdr.swarm.chart_share.unwrap_or(0.65)
        };
        let width = view.width.clone();
        let panel = cx.weak_entity();
        let border = cx.theme().colors().border;
        let mut layout = div()
            .relative()
            .flex()
            .size_full()
            .when(bottom || below, |this| this.flex_col())
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let previous = width.replace(bounds.size.width);
                        if (previous >= ROOM_FOR_BOTH) != (bounds.size.width >= ROOM_FOR_BOTH) {
                            window.defer(cx, move |window, cx| {
                                if let Some(panel) = panel.upgrade() {
                                    panel.update(cx, |panel, cx| {
                                        panel.settle_focus(window, cx);
                                        panel.track_changes(cx);
                                        cx.notify();
                                    });
                                }
                            });
                        } else if previous != bounds.size.width {
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        let header = manager.map(|id| self.render_manager_header(id, state, cx));
        let main = show_manager.then(|| {
            let content = match manager.filter(|_| in_swarm || !view.is_replacing) {
                Some(id) => v_flex()
                    .debug_selector(|| "project-manager-terminal".into())
                    .size_full()
                    .children(header)
                    .child(self.render_terminal(id, cx).flex_1().min_h_0()),
                None => self.render_start_page(cx),
            };
            div()
                .relative()
                .min_w_0()
                .min_h_0()
                .child(content)
                .when(in_swarm, |this| Self::with_tile_actions(this, cx))
                .map(|this| {
                    if split && bottom {
                        this.flex_none()
                            .w_full()
                            .h(relative(share))
                            .border_t_1()
                            .border_color(border)
                            .child(Self::render_chart_edge(true, cx))
                    } else {
                        this.flex_1()
                    }
                })
        });
        let work = work.map(|work| {
            div()
                .relative()
                .min_w_0()
                .min_h_0()
                .map(|this| {
                    if split && !bottom {
                        this.flex_none()
                            .w(relative(share))
                            .h_full()
                            .border_l_1()
                            .border_color(border)
                    } else if below {
                        this.flex_none()
                            .w_full()
                            .h(MAP_HEIGHT)
                            .border_t_1()
                            .border_color(border)
                    } else if show_manager && !split {
                        this.absolute()
                            .inset_0()
                            .occlude()
                            .bg(cx.theme().colors().panel_background)
                    } else {
                        this.flex_1()
                    }
                })
                .child(work)
                .when(split && !bottom, |this| {
                    this.child(Self::render_chart_edge(false, cx))
                })
        });
        if bottom && split {
            layout = layout.children(work).children(main);
        } else {
            layout = layout.children(main).children(work);
        }
        layout
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedEdge>, _, cx| {
                    let bounds = event.bounds;
                    let position = event.event.position;
                    let swarm = &mut this.herdr.swarm;
                    if swarm.manager_below {
                        let share = (bounds.bottom() - position.y) / bounds.size.height;
                        swarm.bottom_share = Some(share.clamp(0.18, 0.65));
                    } else {
                        let share = (bounds.right() - position.x) / bounds.size.width;
                        swarm.chart_share = Some(share.clamp(0.25, 0.75));
                    }
                    this.serialize(cx);
                    cx.notify();
                }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{Agent, PlanState, Seat};
    use gpui::{TestAppContext, VisualTestContext, size};
    use intendo_modes::Mode;
    use settings::Settings;
    use terminal::terminal_settings::TerminalSettings;

    use super::*;
    use crate::agent_panel::herdr::test_project::{TestPanel, project_with_branches};

    fn resize(width: f32, height: f32, cx: &mut VisualTestContext) {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn a_narrow_map_goes_below_the_terminal_only_with_room_for_ten_lines(
        cx: &mut TestAppContext,
    ) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let mut state = project_with_branches(&["api"]);
        state.plans[0].state = PlanState::Running;
        state.agents.push(Agent {
            address: "captain".into(),
            seat: Some(Seat::ProjectManager),
            ..Agent::default()
        });
        test.set(state, &mut cx);
        let (terminal, workspace) = test.panel.update_in(&mut cx, |panel, window, cx| {
            let id = panel
                .show_test_agent("captain", "Ready", window, cx)
                .unwrap();
            panel.show_manager(window, cx);
            (
                panel.terminals[&id].view.read(cx).terminal().clone(),
                panel.workspace.clone(),
            )
        });
        workspace
            .update_in(&mut cx, |workspace, window, cx| {
                intendo_modes::set_mode(workspace, Mode::Ai, window, cx);
            })
            .unwrap();

        resize(760., 1000., &mut cx);
        let manager = cx.debug_bounds("project-manager-terminal").unwrap();
        let chart = cx.debug_bounds("chart").unwrap();
        assert_eq!(
            manager.top(),
            chart.top(),
            "the old layout still covers the terminal"
        );

        cx.update(|_, cx| {
            let mut settings = TerminalSettings::get_global(cx).clone();
            settings.agent_work_overview = true;
            TerminalSettings::override_global(settings, cx);
        });
        resize(760., 1000., &mut cx);
        let manager = cx.debug_bounds("project-manager-terminal").unwrap();
        let chart = cx.debug_bounds("chart").unwrap();
        assert!(manager.bottom() <= chart.top());
        assert!(
            terminal.read_with(&cx, |terminal, _| terminal
                .last_content()
                .terminal_bounds
                .num_lines())
                >= MINIMUM_LINES
        );

        resize(760., 360., &mut cx);
        let manager = cx.debug_bounds("project-manager-terminal").unwrap();
        let chart = cx.debug_bounds("chart").unwrap();
        assert_eq!(manager.top(), chart.top());
        assert_eq!(manager.bottom(), chart.bottom());

        resize(1600., 900., &mut cx);
        let manager = cx.debug_bounds("project-manager-terminal").unwrap();
        let chart = cx.debug_bounds("chart").unwrap();
        assert!(manager.right() <= chart.left());
        assert!(terminal.read_with(&cx, |terminal, _| terminal.get_content().contains("Ready")));
    }
}
