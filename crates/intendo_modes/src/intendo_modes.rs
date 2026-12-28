//! Two ways to use the window, switched from the title bar:
//!
//! - **AI**: the agents fill the window, with the list of them beside.
//! - **Editor**: just you and the code. No agents, no edit predictions.
//!
//! The mode is read from the agent panel's dock instead of being stored, so the
//! switcher stays right when the panel is opened or closed another way, and the
//! workspace's own persistence restores it. There is nothing in between: opening
//! the panel by any route is AI mode.

#[cfg(test)]
mod tests;

use editor::Editor;
use gpui::{
    App, Context, Entity, Focusable as _, Render, Subscription, WeakEntity, Window, actions,
};
use ui::{Tooltip, prelude::*};
use workspace::{MultiWorkspace, MultiWorkspaceEvent, Workspace, dock::Dock};

actions!(
    modes,
    [
        /// Gives the whole window to the agents.
        UseAiMode,
        /// Hides the agents and turns edit predictions off.
        UseEditorMode,
        /// Switches between the two.
        ToggleMode,
    ]
);

/// The application can supply a middle view without the title bar depending on the editor layout.
pub struct TitleBarCenter(pub fn(&Workspace, &App) -> Option<gpui::AnyView>);
impl gpui::Global for TitleBarCenter {}

/// `AgentPanel::persistent_name()`. Matched by name because depending on
/// `agent_ui` from the title bar would pull most of the app in below it.
const AGENT_PANEL_NAME: &str = "AgentPanel";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Ai,
    Editor,
}

impl Mode {
    /// The mode the workspace is in, or `None` when it has no agent panel
    /// (AI is disabled, or the panel has not loaded yet).
    pub fn current(workspace: &Workspace, cx: &App) -> Option<Self> {
        let (dock, panel_index) = agent_dock(workspace, cx)?;
        let dock = dock.read(cx);
        Some(
            if dock.is_open() && dock.active_panel_index() == Some(panel_index) {
                Self::Ai
            } else {
                Self::Editor
            },
        )
    }
}

pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, window, cx| {
        workspace.register_action(|workspace, _: &UseAiMode, window, cx| {
            set_mode(workspace, Mode::Ai, window, cx);
        });
        workspace.register_action(|workspace, _: &UseEditorMode, window, cx| {
            set_mode(workspace, Mode::Editor, window, cx);
        });
        workspace.register_action(|workspace, _: &ToggleMode, window, cx| {
            let mode = match Mode::current(workspace, cx) {
                Some(Mode::Editor) => Mode::Ai,
                Some(Mode::Ai) => Mode::Editor,
                None => return,
            };
            set_mode(workspace, mode, window, cx);
        });
        if let Some(window) = window {
            let effects = cx.new(|cx| ModeEffects::new(workspace, window, cx));
            // The title bar may be hidden or rebuilt while the workspace stays open.
            cx.on_release(move |_, _| drop(effects)).detach();
        }
    })
    .detach();
}

pub fn set_mode(
    workspace: &mut Workspace,
    mode: Mode,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some((agent_dock, panel_index)) = agent_dock(workspace, cx) else {
        return;
    };

    // Whatever else is zoomed would cover the layout being switched to.
    let panes = workspace.panes().to_vec();
    for pane in panes {
        pane.update(cx, |pane, cx| pane.set_zoomed(false, cx));
    }
    let docks = workspace.all_docks().map(|dock| dock.clone());
    for dock in docks {
        dock.update(cx, |dock, cx| {
            dock.zoom_out(window, cx);
            cx.notify();
        });
    }

    let panel = agent_dock.update(cx, |dock, cx| {
        if mode == Mode::Editor {
            // Another panel sharing the dock is the person's own; leave it.
            if dock.active_panel_index() == Some(panel_index) {
                dock.set_open(false, window, cx);
            }
            return None;
        }
        dock.activate_panel(panel_index, window, cx);
        dock.set_open(true, window, cx);
        let panel = dock.active_panel().cloned()?;
        // `Dock::set_panel_zoomed` updates the workspace, which is already
        // being updated here.
        panel.set_zoomed(true, window, cx);
        cx.notify();
        Some(panel)
    });

    match panel {
        Some(panel) => {
            let focus_handle = panel.activation_focus_handle(cx);
            window.focus(&focus_handle, cx);
        }
        None => {
            let focus_handle = workspace.active_pane().read(cx).focus_handle(cx);
            window.focus(&focus_handle, cx);
        }
    }
    workspace.serialize_workspace(window, cx);
    cx.notify();
}

fn agent_dock(workspace: &Workspace, cx: &App) -> Option<(Entity<Dock>, usize)> {
    workspace.all_docks().into_iter().find_map(|dock| {
        let index = dock
            .read(cx)
            .panel_index_for_persistent_name(AGENT_PANEL_NAME, cx)?;
        Some((dock.clone(), index))
    })
}

struct ModeEffects {
    workspace: WeakEntity<Workspace>,
    previous: Option<Mode>,
    opened_agent_list: bool,
    _subscriptions: Vec<Subscription>,
}

impl ModeEffects {
    fn new(workspace: &Workspace, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = workspace
            .all_docks()
            .into_iter()
            .map(|dock| cx.observe_in(dock, window, |this, _, window, cx| this.refresh(window, cx)))
            .collect::<Vec<_>>();
        if let Some(workspace) = workspace.weak_handle().upgrade() {
            subscriptions.push(cx.subscribe_in(
                &workspace,
                window,
                |this, _, event: &workspace::Event, window, cx| {
                    if let workspace::Event::ItemAdded { item } = event
                        && this.previous == Some(Mode::Editor)
                        && let Some(editor) = item.act_as::<Editor>(cx)
                    {
                        show_edit_predictions(&editor, Some(false), window, cx);
                    }
                },
            ));
        }
        if let Some(root) = window.root::<MultiWorkspace>().flatten() {
            subscriptions.push(
                cx.subscribe_in(&root, window, |this, root, event, window, cx| {
                    if let MultiWorkspaceEvent::ActiveWorkspaceChanged { .. } = event {
                        // Let the outgoing workspace release the shared sidebar first.
                        if root.read(cx).workspace().entity_id() == this.workspace.entity_id() {
                            cx.defer_in(window, Self::show_agent_list);
                        } else if this.opened_agent_list {
                            this.show_agent_list(window, cx);
                        }
                    }
                }),
            );
        }
        // The workspace is still being updated here, so its docks are read later.
        cx.defer_in(window, Self::refresh);
        Self {
            workspace: workspace.weak_handle(),
            previous: None,
            opened_agent_list: false,
            _subscriptions: subscriptions,
        }
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let mode = Mode::current(workspace.read(cx), cx);
        if mode == Some(Mode::Ai) {
            self.fill_window(&workspace, window, cx);
        }
        if mode == self.previous {
            return;
        }
        let was_editor = self.previous == Some(Mode::Editor);
        let is_editor = mode == Some(Mode::Editor);
        self.previous = mode;
        // The window's root may be what is being updated right now.
        cx.defer_in(window, Self::show_agent_list);
        if was_editor != is_editor {
            let editors = workspace
                .read(cx)
                .items(cx)
                .filter_map(|item| item.act_as::<Editor>(cx))
                .collect::<Vec<_>>();
            // `None` hands the choice back to the person's settings.
            let show = is_editor.then_some(false);
            for editor in editors {
                show_edit_predictions(&editor, show, window, cx);
            }
        }
    }

    fn show_agent_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = window.root::<MultiWorkspace>().flatten() else {
            return;
        };
        root.update(cx, |multi, cx| {
            if self.previous == Some(Mode::Ai)
                && multi.workspace().entity_id() == self.workspace.entity_id()
            {
                if !multi.sidebar_open() {
                    multi.open_sidebar(cx);
                    self.opened_agent_list = true;
                }
            } else if std::mem::take(&mut self.opened_agent_list) && multi.sidebar_open() {
                multi.close_sidebar(window, cx);
            }
        });
    }

    /// Zooms and focuses an agent panel that was opened some other way: by its
    /// own shortcut, by a notification, or by restoring the session. On launch
    /// focus is on its way to the restored file, and focusing the editor closes
    /// a zoomed panel.
    fn fill_window(
        &self,
        workspace: &Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((dock, _)) = agent_dock(workspace.read(cx), cx) else {
            return;
        };
        let Some(panel) = dock.read(cx).active_panel().cloned() else {
            return;
        };
        let was_zoomed = panel.is_zoomed(window, cx);
        if !was_zoomed {
            panel.set_zoomed(true, window, cx);
        }
        if (!was_zoomed || self.previous != Some(Mode::Ai))
            && window
                .root::<MultiWorkspace>()
                .flatten()
                .is_none_or(|root| root.read(cx).workspace() == workspace)
            && !panel.panel_focus_handle(cx).contains_focused(window, cx)
        {
            let focus_handle = panel.activation_focus_handle(cx);
            window.focus(&focus_handle, cx);
        }
    }
}

fn show_edit_predictions(
    editor: &Entity<Editor>,
    show: Option<bool>,
    window: &mut Window,
    cx: &mut App,
) {
    editor.update(cx, |editor, cx| {
        editor.set_show_edit_predictions(show, window, cx);
    });
}

/// The title bar's AI / Editor control.
pub struct ModeSwitcher {
    workspace: WeakEntity<Workspace>,
}

impl ModeSwitcher {
    pub fn new(workspace: &Workspace, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            workspace: workspace.weak_handle(),
        }
    }
}

impl Render for ModeSwitcher {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(mode) = self
            .workspace
            .upgrade()
            .and_then(|workspace| Mode::current(workspace.read(cx), cx))
        else {
            return div().into_any_element();
        };
        let button = |label: &'static str, target: Mode, action: Box<dyn gpui::Action>| {
            div()
                .rounded_md()
                .when(mode == target, |button| {
                    button.bg(cx.theme().colors().element_selected)
                })
                .child(
                    Button::new(label, label)
                        .tab_index(0_isize)
                        .label_size(LabelSize::Small)
                        .color(Color::Default)
                        .tooltip(move |_, cx| {
                            Tooltip::with_meta(
                                label,
                                Some(action.as_ref()),
                                if target == Mode::Ai {
                                    "Manage your agents"
                                } else {
                                    "Just you and the code"
                                },
                                cx,
                            )
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(workspace) = this.workspace.upgrade() {
                                workspace.update(cx, |workspace, cx| {
                                    set_mode(workspace, target, window, cx);
                                });
                            }
                        })),
                )
        };
        h_flex()
            .border_1()
            .border_color(cx.theme().colors().border)
            .rounded_md()
            .child(button("AI", Mode::Ai, Box::new(UseAiMode)))
            .child(button("Editor", Mode::Editor, Box::new(UseEditorMode)))
            .into_any_element()
    }
}
