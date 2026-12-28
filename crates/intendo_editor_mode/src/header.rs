use gpui::{Entity, FontWeight, Role, Subscription, WeakEntity};
use ui::prelude::*;
use workspace::{
    Panel, Workspace,
    dock::{Dock, DockPosition},
};

use crate::open_files::OpenFiles;

pub(crate) const PROJECT: &str = "Project Panel";
const CHANGES: &str = "GitPanel";

pub(crate) struct Header {
    workspace: WeakEntity<Workspace>,
    _docks: [Subscription; 3],
}

fn destination(workspace: &Workspace, name: &str, cx: &App) -> Option<(Entity<Dock>, usize)> {
    workspace.all_docks().into_iter().find_map(|dock| {
        let index = dock.read(cx).panel_index_for_persistent_name(name, cx)?;
        dock.read(cx)
            .panel_at(index)?
            .enabled(cx)
            .then(|| (dock.clone(), index))
    })
}

impl Header {
    pub(crate) fn new(workspace: &Workspace, cx: &mut Context<Self>) -> Self {
        Self {
            workspace: workspace.weak_handle(),
            _docks: workspace
                .all_docks()
                .map(|dock| cx.observe(dock, |_, _, cx| cx.notify())),
        }
    }

    fn show(&self, name: &'static str, window: &mut Window, cx: &mut App) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let Some((dock, index)) = destination(workspace.read(cx), name, cx) else {
            return;
        };
        if let Some(open) = workspace.read(cx).panel::<OpenFiles>(cx) {
            open.update(cx, |panel, cx| panel.chose_header(name, window, cx));
        }
        dock.update(cx, |dock, cx| {
            dock.activate_panel(index, window, cx);
            dock.set_open(true, window, cx);
            if let Some(panel) = dock.active_panel() {
                panel.activation_focus_handle(cx).focus(window, cx);
            }
        });
        workspace.update(cx, |workspace, cx| {
            workspace.serialize_workspace(window, cx)
        });
    }
}

impl Render for Header {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workspace) = self.workspace.upgrade() else {
            return div();
        };
        let workspace = workspace.read(cx);
        let Some(panel) = workspace.left_dock().read(cx).visible_panel() else {
            return div();
        };
        let choices = [
            (OpenFiles::persistent_name(), "Open"),
            (PROJECT, "Project"),
            (CHANGES, "Changes"),
        ];
        let current = panel.persistent_name();
        if !choices.iter().any(|(name, _)| *name == current) {
            return div();
        }
        let colors = cx.theme().colors();
        h_flex()
            .flex_none()
            .h(rems_from_px(32_f32))
            .px(rems_from_px(6_f32))
            .justify_between()
            .border_b_1()
            .border_color(colors.border)
            .children(choices.into_iter().filter_map(|(name, caption)| {
                let (dock, index) = destination(workspace, name, cx)?;
                let dock = dock.read(cx);
                let mut label = caption.to_owned();
                if name == CHANGES
                    && let Some(count) = dock.panel_at(index)?.icon_label(window, cx)
                {
                    label.push(' ');
                    label.push_str(&count);
                }
                let side = match dock.position() {
                    DockPosition::Left => None,
                    DockPosition::Right => Some((IconName::ArrowRight, "right")),
                    DockPosition::Bottom => Some((IconName::ArrowDown, "bottom")),
                };
                let selected = name == current;
                Some(
                    h_flex()
                        .id(name)
                        .debug_selector(|| format!("Show {caption}"))
                        .role(Role::Button)
                        .tab_index(0)
                        .focus_visible(|style| style.bg(colors.ghost_element_hover))
                        .on_action(cx.listener(move |this, _: &menu::Confirm, window, cx| {
                            this.show(name, window, cx)
                        }))
                        .on_key_down(cx.listener(
                            move |this, event: &gpui::KeyDownEvent, window, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space")
                                    && event.keystroke.modifiers == gpui::Modifiers::default()
                                {
                                    cx.stop_propagation();
                                    this.show(name, window, cx);
                                }
                            },
                        ))
                        .aria_label(side.map_or_else(
                            || label.clone(),
                            |(_, side)| format!("{label} in the {side} dock"),
                        ))
                        .aria_selected(selected)
                        .cursor_pointer()
                        .h_full()
                        .min_w_0()
                        .px(rems_from_px(7_f32))
                        .gap_0p5()
                        .text_size(rems_from_px(13_f32))
                        .text_color(colors.text_muted)
                        .hover(|style| style.bg(colors.ghost_element_hover))
                        .when(selected, |button| {
                            button
                                .text_color(colors.text)
                                .font_weight(FontWeight::SEMIBOLD)
                                .border_b_2()
                                .border_color(colors.text_accent)
                        })
                        .child(div().truncate().child(label))
                        .when_some(side, |button, (icon, _)| {
                            button.child(Icon::new(icon).size(IconSize::XSmall))
                        })
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.show(name, window, cx)),
                        ),
                )
            }))
    }
}
