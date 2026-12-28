use gpui::{
    Anchor, AnyView, AnyWeakView, DismissEvent, EntityId, EventEmitter, FocusHandle, Focusable,
    FontWeight, KeyDownEvent, MouseButton, Role, WeakEntity,
};
use intendo_actions::outline::ToggleOutline;
use ui::{KeyBinding, PopoverMenu, Tooltip, prelude::*};
use workspace::{Pane, ToggleFileFinder, Workspace, pane};

use super::{Active, Location, Space};

#[derive(Clone)]
struct Target {
    workspace: WeakEntity<Workspace>,
    pane: WeakEntity<Pane>,
    item: Option<EntityId>,
}

impl Target {
    fn resolve(&self, cx: &App) -> Option<FocusHandle> {
        let workspace = self.workspace.upgrade()?;
        let pane = workspace.read(cx).active_pane();
        if pane != &self.pane {
            return None;
        }
        let item = pane.read(cx).active_item();
        if item.as_ref().map(|item| item.item_id()) != self.item {
            return None;
        }
        Some(item.map_or_else(|| pane.focus_handle(cx), |item| item.item_focus_handle(cx)))
    }
}

impl Render for Location {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.draws += 1;
        }
        let Some(active) = &self.active else {
            return div();
        };
        let target = Target {
            workspace: self.workspace.clone(),
            pane: active.pane.clone(),
            item: active.item,
        };
        let Some(focus) = active.focus.upgrade() else {
            return div();
        };
        let mut middle = h_flex().w_full().h_full().min_w_0().gap_1().px_1();
        if let Some(history) = &active.history {
            for (label, icon, enabled, direction) in [
                ("Back", IconName::ArrowLeft, history.back, Direction::Back),
                (
                    "Forward",
                    IconName::ArrowRight,
                    history.forward,
                    Direction::Forward,
                ),
            ] {
                let target = target.clone();
                middle = middle.child(
                    div()
                        .debug_selector(|| format!("Title {label}"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            IconButton::new(label, icon)
                                .aria_label(label)
                                .tab_index(0_isize)
                                .icon_size(IconSize::Small)
                                .disabled(!enabled)
                                .tooltip(match direction {
                                    Direction::Back => {
                                        Tooltip::for_action_title(label, &pane::GoBack)
                                    }
                                    Direction::Forward => {
                                        Tooltip::for_action_title(label, &pane::GoForward)
                                    }
                                })
                                .on_click(move |_, window, cx| {
                                    if target.resolve(cx).is_none() {
                                        return;
                                    }
                                    if let Some(workspace) = target.workspace.upgrade() {
                                        workspace.update(cx, |workspace, cx| {
                                            let task = match direction {
                                                Direction::Back => workspace.go_back(
                                                    target.pane.clone(),
                                                    window,
                                                    cx,
                                                ),
                                                Direction::Forward => workspace.go_forward(
                                                    target.pane.clone(),
                                                    window,
                                                    cx,
                                                ),
                                            };
                                            task.detach_and_log_err(cx);
                                        });
                                    }
                                }),
                        ),
                );
            }
        }
        let pane_id = target.pane.entity_id();
        let item_id = target.item.unwrap_or(pane_id);
        let actions = active.actions.as_ref().and_then(AnyWeakView::upgrade);
        let middle = middle
            .id(("title-item", item_id))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .justify_center()
                    .child(active.field(&target, focus, self.space, window, cx)),
            )
            .when_some(actions, |bar, actions| {
                bar.child(
                    div()
                        .debug_selector(|| "Title actions".into())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            PopoverMenu::new("title-actions")
                                .anchor(Anchor::TopRight)
                                .trigger_with_tooltip(
                                    IconButton::new("editor-actions", IconName::Ellipsis)
                                        .aria_label("Editor actions")
                                        .tab_index(0_isize),
                                    Tooltip::text("Editor actions"),
                                )
                                .menu(move |window, cx| {
                                    target.resolve(cx)?;
                                    Some(cx.new(|cx| Actions::new(actions.clone(), window, cx)))
                                }),
                        ),
                )
            });

        // Project, branch and collaborators can take most of even a wide window.
        let location = cx.weak_entity();
        let space = self.space;
        div()
            .size_full()
            .on_children_prepainted(move |bounds, window, cx| {
                let Some(bounds) = bounds.first() else { return };
                let next = Space::for_width(bounds.size.width);
                if next != space {
                    let location = location.clone();
                    window.defer(cx, move |window, cx| {
                        if let Some(location) = location.upgrade() {
                            location.update(cx, |this, cx| {
                                if this.space != next {
                                    this.space = next;
                                    this.refresh(window, cx);
                                }
                            });
                        }
                    });
                }
            })
            .child(div().id(("title-pane", pane_id)).size_full().child(middle))
    }
}

#[derive(Clone, Copy)]
enum Direction {
    Back,
    Forward,
}

impl Active {
    fn field(
        &self,
        target: &Target,
        focus: FocusHandle,
        space: Space,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement {
        let finder = ToggleFileFinder::default();
        let binding = KeyBinding::for_action_in(&finder, &focus, cx);
        let path_target = target.clone();
        let colors = cx.theme().colors();
        let path = h_flex()
            .id("title-file")
            .debug_selector(|| format!("Title file {}", self.name))
            .role(Role::Button)
            .aria_label(format!("Find a file, {}", self.name))
            .tab_index(0)
            .min_w_0()
            .h_full()
            .gap_1()
            .cursor_pointer()
            .when(space >= Space::Arrows, |path| {
                path.child(
                    Icon::new(IconName::MagnifyingGlass)
                        .size(IconSize::Small)
                        .color(Color::Muted),
                )
            })
            .when_some(self.folder.clone(), |path, folder| {
                path.child(
                    div()
                        .debug_selector(|| format!("Title folder {folder}"))
                        .max_w(relative(0.45))
                        .overflow_x_hidden()
                        .child(
                            Label::new(format!("{folder} /"))
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate_start(),
                        ),
                )
            })
            .child(
                div()
                    .debug_selector(|| "Title filename".into())
                    .min_w(px(56.))
                    .overflow_x_hidden()
                    .child(
                        Label::new(self.name.clone())
                            .size(LabelSize::Small)
                            .weight(FontWeight::SEMIBOLD)
                            .truncate_middle(),
                    ),
            )
            .on_click(move |_, window, cx| {
                if let Some(focus) = path_target.resolve(cx) {
                    focus.dispatch_action(&ToggleFileFinder::default(), window, cx);
                }
            });
        let hint_target = target.clone();
        let target = target.clone();
        h_flex()
            .w_full()
            .max_w(px(560.))
            .min_w_0()
            .h(px(29.))
            .px_2()
            .rounded_md()
            .bg(colors.editor_background)
            .border_1()
            .border_color(colors.border_variant)
            .overflow_x_hidden()
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .child(path)
            .when_some(self.symbol.clone(), |field, symbol| {
                field.child(
                    h_flex()
                        .max_w(relative(0.38))
                        .min_w_0()
                        .overflow_x_hidden()
                        .debug_selector(|| format!("Title symbol {symbol}"))
                        .child(
                            Icon::new(IconName::ChevronRight)
                                .size(IconSize::XSmall)
                                .color(Color::Muted),
                        )
                        .child(
                            Button::new("title-symbol", symbol)
                                .label_size(LabelSize::Small)
                                .truncate(true)
                                .tab_index(0_isize)
                                .tooltip(Tooltip::for_action_title("Find a symbol", &ToggleOutline))
                                .on_click(move |_, window, cx| {
                                    if let Some(focus) = target.resolve(cx) {
                                        focus.focus(window, cx);
                                        focus.dispatch_action(&ToggleOutline, window, cx);
                                    }
                                }),
                        ),
                )
            })
            .child(
                h_flex()
                    .id("title-shortcut")
                    .flex_1()
                    .h_full()
                    .justify_end()
                    .cursor_pointer()
                    .when(binding.has_binding(window), |hint| hint.child(binding))
                    .on_click(move |_, window, cx| {
                        if let Some(focus) = hint_target.resolve(cx) {
                            focus.dispatch_action(&finder, window, cx);
                        }
                    }),
            )
    }
}

struct Actions {
    focus: FocusHandle,
    bar: AnyView,
}

impl Actions {
    fn new(bar: AnyView, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        cx.on_focus_out(&focus, window, |_, _, _, cx| cx.emit(DismissEvent))
            .detach();
        Self { focus, bar }
    }
}

impl Focusable for Actions {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<DismissEvent> for Actions {}

impl Render for Actions {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A nested popover lies outside the bar. Its hitbox shields this listener too.
        let viewport = window.viewport_size();
        let outside = gpui::anchored().position(Default::default()).child(
            div().w(viewport.width).h(viewport.height).on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(DismissEvent)),
            ),
        );
        let controls = h_flex()
            .occlude()
            .id("title-quick-actions")
            .track_focus(&self.focus)
            .tab_group()
            .elevation_2(cx)
            .p_1()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let previous = window.focused(cx);
                match event.keystroke.key.as_str() {
                    "escape" => cx.emit(DismissEvent),
                    "left" => window.focus_prev(cx),
                    "right" => window.focus_next(cx),
                    _ => return,
                }
                if !this.focus.contains_focused(window, cx)
                    && let Some(previous) = previous
                {
                    window.focus(&previous, cx);
                }
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .child(self.bar.clone());
        div().child(outside).child(controls)
    }
}
