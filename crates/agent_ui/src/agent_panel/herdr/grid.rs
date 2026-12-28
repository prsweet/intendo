//! Agent terminals side by side, on each page of Swarm. The panel still has one
//! active terminal, the one that is typed to; this shows the others with it.

use agent_grid::{Axis, Grid, Side};
use gpui::{CursorStyle, DragMoveEvent, canvas, relative};
use workspace::pane;

use super::{
    tiles::{DraggedDivider, Tiles},
    *,
};

pub(super) const DIVIDER_HITBOX: Pixels = px(7.);

impl AgentPanel {
    fn shown_tiles(&self, cx: &App) -> Option<&Tiles> {
        let page = self.page(cx)?;
        if self.branch_manager_expanded(&page) && self.branch_manager_terminal(&page, cx).is_some()
        {
            return None;
        }
        self.herdr.swarm.tiles(&page)
    }

    pub(super) fn page_tiles_mut(&mut self, page: Page, window: &Window, cx: &App) -> &mut Tiles {
        let mut size = window.viewport_size();
        let width = self.swarm_width(cx);
        if width > px(0.) {
            size.width = width;
        }
        if matches!(page, Page::Branch(..)) {
            size.width -= self.herdr.swarm.side_width.min(size.width / 2.);
        }
        let tiles = self.herdr.swarm.tiles_mut(page);
        // Several agents can arrive before the first frame measures the grid.
        if tiles.size.get().width <= px(0.) {
            tiles.size.set(size);
        }
        tiles
    }

    fn shown_tiles_mut(&mut self, cx: &App) -> Option<&mut Tiles> {
        let page = self.page(cx)?;
        Some(self.herdr.swarm.tiles_mut(page))
    }

    /// Whether an agent is on screen, focused or not.
    pub(in crate::agent_panel) fn is_on_screen(&self, terminal_id: TerminalId, cx: &App) -> bool {
        if matches!(self.base_view, BaseView::AgentThread { .. }) {
            return false;
        }
        (self.shows_pinned_manager() && self.manager_terminal(cx) == Some(terminal_id))
            || self.wanted_terminal(cx) == Some(terminal_id)
            || self
                .shown_tiles(cx)
                .is_some_and(|tiles| tiles.shows(terminal_id))
            || self
                .page(cx)
                .is_some_and(|page| self.branch_manager_terminal(&page, cx) == Some(terminal_id))
    }

    /// Files go to the agent they were dropped on.
    pub(in crate::agent_panel) fn focus_drop_target(
        &mut self,
        tile: Option<TerminalId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(terminal_id) = tile {
            self.activate_terminal(terminal_id, true, window, cx);
        }
    }

    /// Opens a terminal on one side of the focused tile, in the same folder.
    pub(super) fn split_tile(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.active_terminal_id() else {
            return;
        };
        if !self.supports_terminal(cx) {
            return;
        }
        let working_directory = self
            .terminals
            .get(&target)
            .and_then(|terminal| {
                terminal
                    .view
                    .read(cx)
                    .terminal()
                    .read(cx)
                    .working_directory()
                    .or_else(|| terminal.working_directory.clone())
            })
            .or_else(|| self.terminal_working_directory(None, cx));
        let terminal_id = TerminalId::new();
        let placement = hc_terminal::HcTerminals::try_global(cx)
            .and_then(|terminals| terminals.read(cx).placement_beside(&target.to_key_string()));
        if let Some(placement) = placement {
            hc_terminal::place(terminal_id.to_key_string(), placement, cx);
        }
        let tiles = self.herdr.swarm.tiles_mut(Page::Own);
        tiles.placements.insert(terminal_id, (target, side));
        self.spawn_terminal(
            terminal_id,
            working_directory,
            None,
            None,
            None,
            true,
            true,
            true,
            AgentThreadSource::AgentPanel,
            window,
            cx,
        );
    }

    /// Takes a tile off the grid. Its program keeps running, and the sidebar
    /// still lists it.
    pub fn hide_tile(
        &mut self,
        terminal_id: TerminalId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.herdr.swarm.tiles_mut(Page::Own).remove(terminal_id);
        if self.active_terminal_id() == Some(terminal_id) {
            self.focus_handle.focus(window, cx);
            self.settle_focus(window, cx);
        }
        self.tiles_changed(cx);
    }

    /// Moves to the agent on this side. The manager of a branch is on the right of
    /// its employees.
    fn focus_tile(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(active), Some(page)) = (self.active_terminal_id(), self.page(cx)) else {
            return;
        };
        let leader = self.branch_manager_terminal(&page, cx);
        let Some(tiles) = self.herdr.swarm.tiles(&page) else {
            return;
        };
        let manager = self
            .manager_terminal(cx)
            .filter(|_| self.shows_pinned_manager());
        let (toward_manager, toward_work) = if self.herdr.swarm.manager_below {
            (Side::Below, Side::Above)
        } else {
            (Side::Left, Side::Right)
        };
        let next = if manager == Some(active) {
            (side == toward_work)
                .then(|| tiles.focused(leader).or(leader))
                .flatten()
        } else {
            let neighbor = if leader == Some(active) {
                (side == Side::Left)
                    .then(|| tiles.terminal_ids().pop())
                    .flatten()
            } else {
                tiles
                    .grid
                    .neighbor(&active, side)
                    .or(leader.filter(|_| side == Side::Right))
            };
            neighbor.or(manager.filter(|_| side == toward_manager))
        };
        if let Some(next) = next {
            self.activate_terminal(next, true, window, cx);
        }
    }

    fn swap_tile(&mut self, side: Side, cx: &mut Context<Self>) {
        if let Some(active) = self.active_terminal_id()
            && let Some(tiles) = self.shown_tiles_mut(cx)
            && let Some(other) = tiles.grid.neighbor(&active, side)
            && tiles.grid.swap(&active, &other)
        {
            self.tiles_changed(cx);
        }
    }

    /// Shows one agent alone, or all of them again.
    pub(in crate::agent_panel) fn toggle_maximized_tile(
        &mut self,
        terminal_id: TerminalId,
        cx: &mut Context<Self>,
    ) {
        let Some(tiles) = self.shown_tiles_mut(cx) else {
            return;
        };
        let can_be_alone = tiles.grid.contains(&terminal_id) && tiles.grid.tiles().len() > 1;
        tiles.maximized = match tiles.maximized {
            Some(_) => None,
            None => can_be_alone.then_some(terminal_id),
        };
        self.tiles_changed(cx);
    }

    fn tiles_changed(&mut self, cx: &mut Context<Self>) {
        self.track_changes(cx);
        self.serialize(cx);
        cx.notify();
    }

    /// The agents of a page side by side.
    pub(super) fn render_tiles(&self, page: &Page, cx: &mut Context<Self>) -> AnyElement {
        let Some(shown) = self.herdr.swarm.tiles(page) else {
            return div().into_any_element();
        };
        let layout = match shown.maximized {
            Some(terminal_id) => {
                let mut alone = Grid::default();
                alone.add(terminal_id, 1., 1.);
                alone
            }
            None => shown.grid.clone(),
        };
        let tiles = layout
            .layout()
            .into_iter()
            .map(|(terminal_id, rect)| {
                div()
                    .absolute()
                    .left(relative(rect.x))
                    .top(relative(rect.y))
                    .w(relative(rect.width))
                    .h(relative(rect.height))
                    .child(self.render_tile(
                        page,
                        terminal_id,
                        shown.size.get().width * rect.width,
                        cx,
                    ))
            })
            .collect::<Vec<_>>();
        let dividers = layout
            .dividers()
            .into_iter()
            .enumerate()
            .map(|(index, divider)| Self::render_divider(index, divider, cx))
            .collect::<Vec<_>>();
        let size = shown.size.clone();
        div()
            .id("agent-tiles")
            .relative()
            .size_full()
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, window, _| {
                        if size.replace(bounds.size).width != bounds.size.width {
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedDivider>, _, cx| {
                    let position = event.event.position - event.bounds.origin;
                    let divider = event.drag(cx);
                    let tiles = this.shown_tiles_mut(cx);
                    if tiles.is_some_and(|tiles| tiles.move_divider(divider, position)) {
                        this.tiles_changed(cx);
                    }
                }),
            )
            .children(tiles)
            .children(dividers)
            .into_any_element()
    }

    /// Lets the keyboard move between the agents of a page.
    pub(super) fn with_tile_actions(element: Div, cx: &mut Context<Self>) -> Div {
        element
            .on_action(
                cx.listener(|this, _: &workspace::ActivatePaneLeft, window, cx| {
                    this.focus_tile(Side::Left, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &workspace::ActivatePaneRight, window, cx| {
                    this.focus_tile(Side::Right, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &workspace::ActivatePaneUp, window, cx| {
                    this.focus_tile(Side::Above, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &workspace::ActivatePaneDown, window, cx| {
                    this.focus_tile(Side::Below, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &workspace::SwapPaneLeft, _, cx| {
                this.swap_tile(Side::Left, cx)
            }))
            .on_action(cx.listener(|this, _: &workspace::SwapPaneRight, _, cx| {
                this.swap_tile(Side::Right, cx)
            }))
            .on_action(
                cx.listener(|this, _: &workspace::SwapPaneUp, _, cx| {
                    this.swap_tile(Side::Above, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &workspace::SwapPaneDown, _, cx| {
                this.swap_tile(Side::Below, cx)
            }))
            .on_action(
                cx.listener(|this, action: &workspace::ActivatePane, window, cx| {
                    let ids = this.shown_tiles(cx).map(Tiles::terminal_ids);
                    if let Some(id) = ids.and_then(|ids| ids.get(action.0).copied()) {
                        this.activate_terminal(id, true, window, cx);
                    }
                }),
            )
    }

    /// What only the user's own agents can be told, as the others are the plan's.
    pub(super) fn with_own_tile_actions(element: Div, cx: &mut Context<Self>) -> Div {
        element
            .on_action(cx.listener(|this, _: &pane::SplitLeft, window, cx| {
                this.split_tile(Side::Left, window, cx)
            }))
            .on_action(cx.listener(|this, _: &pane::SplitRight, window, cx| {
                this.split_tile(Side::Right, window, cx)
            }))
            .on_action(cx.listener(|this, _: &pane::SplitUp, window, cx| {
                this.split_tile(Side::Above, window, cx)
            }))
            .on_action(cx.listener(|this, _: &pane::SplitDown, window, cx| {
                this.split_tile(Side::Below, window, cx)
            }))
            .on_action(cx.listener(|this, _: &pane::CloseActiveItem, window, cx| {
                if let Some(terminal_id) = this.active_terminal_id() {
                    this.hide_tile(terminal_id, window, cx);
                }
            }))
    }

    fn render_divider(
        index: usize,
        divider: agent_grid::Divider,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let line_color = cx.theme().colors().pane_group_border;
        let group = SharedString::from(format!("agent-divider-{index}"));
        let is_row = divider.axis == Axis::Row;
        let line = div()
            .bg(line_color)
            .group_hover(group.clone(), |line| {
                line.bg(cx.theme().colors().border_focused)
            })
            .map(|line| {
                if is_row {
                    line.w(px(1.)).h_full()
                } else {
                    line.h(px(1.)).w_full()
                }
            });
        div()
            .id(("agent-divider", index))
            .group(group)
            .absolute()
            .left(relative(divider.x))
            .top(relative(divider.y))
            .flex()
            .items_center()
            .justify_center()
            .map(|this| {
                if is_row {
                    this.w(DIVIDER_HITBOX)
                        .ml(-DIVIDER_HITBOX / 2.)
                        .h(relative(divider.length))
                        .cursor(CursorStyle::ResizeColumn)
                } else {
                    this.h(DIVIDER_HITBOX)
                        .mt(-DIVIDER_HITBOX / 2.)
                        .w(relative(divider.length))
                        .cursor(CursorStyle::ResizeRow)
                }
            })
            .occlude()
            .child(line)
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    if let Some(tiles) = this.shown_tiles_mut(cx) {
                        tiles.grid.even_out();
                    }
                    this.tiles_changed(cx);
                }
            }))
            .on_drag(
                DraggedDivider(divider.id, divider.axis),
                |divider, _, _, cx| {
                    cx.stop_propagation();
                    cx.new(|_| DraggedDivider(divider.0.clone(), divider.1))
                },
            )
    }

    pub(super) fn drag_tile_over(
        &mut self,
        target: Option<(TerminalId, Option<Side>)>,
        cx: &mut Context<Self>,
    ) {
        if let Some(tiles) = self.shown_tiles_mut(cx)
            && tiles.drop_target != target
        {
            tiles.drop_target = target;
            cx.notify();
        }
    }

    pub(super) fn drop_dragged_tile(
        &mut self,
        dragged: TerminalId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tiles) = self.shown_tiles_mut(cx)
            && let Some((target, side)) = tiles.drop_target.take()
            && tiles.drop_tile(dragged, target, side)
        {
            self.tiles_changed(cx);
        }
        self.activate_terminal(dragged, true, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use db::kvp::KeyValueStore;
    use gpui::TestAppContext;

    use super::{super::test_project::*, *};

    #[gpui::test]
    async fn the_users_agents_are_where_they_were_after_a_restart(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        cx.update(|_, cx| TerminalThreadMetadataStore::init_global(cx));
        let mut state = project_with_branches(&[]);
        state.agents = ["t1", "t2", "t3"]
            .map(|address| test.run_agent(address, &mut cx))
            .to_vec();
        test.set(state.clone(), &mut cx);
        let workspace = test
            .panel
            .read_with(&cx, |panel, _| panel.workspace.upgrade().unwrap());
        workspace.update(&mut cx, |workspace, _| workspace.set_random_database_id());
        let workspace_id = workspace.read_with(&cx, |workspace, _| workspace.database_id());
        test.panel
            .update(&mut cx, |panel, _| panel.workspace_id = workspace_id);
        test.show(Page::Own, &mut cx);
        let [first, second, third] = ["t1", "t2", "t3"].map(|it| test.terminal(it, &cx));

        test.panel.update_in(&mut cx, |panel, window, cx| {
            panel.activate_terminal(third, true, window, cx);
            // Hiding keeps the program, and focus goes to an agent still shown.
            panel.hide_tile(third, window, cx);
            assert!(panel.has_terminal(third));
            assert_ne!(panel.active_terminal_id(), Some(third));
            panel.activate_terminal(first, true, window, cx);
            panel.toggle_maximized_tile(first, cx);
            assert!(!panel.is_on_screen(second, cx));
            panel.toggle_maximized_tile(first, cx);
            assert!(panel.is_on_screen(second, cx));
        });
        cx.run_until_parked();
        let shown = test.tiles(&Page::Own, &cx);

        let kvp = cx.update(|_, cx| KeyValueStore::global(cx));
        assert!(read_serialized_panel(workspace_id.unwrap(), &kvp).is_some());
        let async_cx = cx.update(|window, cx| window.to_async(cx));
        let panel = AgentPanel::load(workspace.downgrade(), async_cx)
            .await
            .unwrap();
        let test = TestPanel { panel };
        test.panel.update_in(&mut cx, |panel, window, cx| {
            panel.set_active(true, window, cx);
        });
        test.set(state, &mut cx);
        assert_eq!(test.tiles(&Page::Own, &cx), shown);
        test.panel.read_with(&cx, |panel, _| {
            assert_eq!(panel.active_terminal_id(), Some(first));
            assert!(
                !panel.has_terminal(third),
                "a hidden agent waits in the sidebar"
            );
        });
    }

    #[gpui::test]
    async fn focus_follows_the_tile_typed_in(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let mut state = project_with_branches(&[]);
        state.agents = ["t1", "t2"]
            .map(|address| test.run_agent(address, &mut cx))
            .to_vec();
        test.set(state, &mut cx);
        test.show(Page::Own, &mut cx);
        let [first, second] = ["t1", "t2"].map(|it| test.terminal(it, &cx));
        for terminal_id in [second, first] {
            test.panel.update_in(&mut cx, |panel, window, cx| {
                let focus_handle = panel.terminals[&terminal_id].view.focus_handle(cx);
                window.focus(&focus_handle, cx);
            });
            cx.run_until_parked();
            test.panel.read_with(&cx, |panel, _| {
                assert_eq!(panel.active_terminal_id(), Some(terminal_id));
            });
        }

        // Ending the focused agent moves on to the one beside it.
        test.panel.update_in(&mut cx, |panel, window, cx| {
            panel.close_terminal(first, window, cx);
            assert_eq!(panel.active_terminal_id(), Some(second));
            panel.close_terminal(second, window, cx);
            assert_eq!(panel.active_terminal_id(), None);
        });
    }
}
