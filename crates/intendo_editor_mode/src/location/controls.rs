use std::borrow::Cow;

use editor::{Editor, SoftWrap, actions};
use gpui::{
    Anchor, DismissEvent, Entity, EntityId, FocusHandle, Focusable, FontWeight, MouseButton, Role,
    WeakEntity,
};
use intendo_actions::{OpenSettings, buffer_search, command_palette, outline::ToggleOutline};
use project::project_settings::DiagnosticSeverity;
use settings::{Settings, update_settings_file};
use ui::{ContextMenu, KeyBinding, PopoverMenu, Tooltip, prelude::*};
use workspace::{
    DeploySearch, Pane, TabBarSettings, ToggleAllDocks, ToggleFileFinder, Workspace, pane,
};

use super::{Active, Location, Space, TitleItems, editor_toggle};
use crate::open_files::OpenFiles;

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
        let editor = active.editor.clone();
        let middle = middle
            .id(("title-item", item_id))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .justify_center()
                    .child(active.field(&target, focus, self.space, window, cx)),
            )
            .when_some(editor, |bar, editor| {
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
                                    let focus = target.resolve(cx)?;
                                    let editor = editor.upgrade()?;
                                    let workspace = target.workspace.upgrade()?;
                                    Some(editor_menu(&editor, workspace, focus, window, cx))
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
                let next = Space::for_width(bounds.size.width, window.rem_size());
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
        let mut style = window.text_style();
        style.font_weight = FontWeight::SEMIBOLD;
        let name = match ui::utils::replace_control_characters(&self.name) {
            Cow::Borrowed(_) => self.name.clone(),
            Cow::Owned(text) => text.into(),
        };
        let layout = window.text_system().layout_line(
            name.clone(),
            TextSize::Small.rems(cx).to_pixels(window.rem_size()),
            &[style.to_run(name.len())],
            None,
        );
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
                        // The folder gives up its room before the name does.
                        .flex_shrink(1000.)
                        .min_w_0()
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
                    .min_w(
                        layout
                            .width
                            .min(rems_from_px(56_f32).to_pixels(window.rem_size())),
                    )
                    .overflow_x_hidden()
                    .child(
                        Label::new(name)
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
            .max_w(rems_from_px(560_f32))
            .min_w_0()
            .h(rems_from_px(24_f32))
            .debug_selector(|| "Title field".into())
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

fn editor_menu(
    editor: &Entity<Editor>,
    workspace: Entity<Workspace>,
    focus: FocusHandle,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    let show_tabs = TabBarSettings::get_global(cx).show;
    let fs = workspace.read(cx).app_state().fs.clone();
    let workspace = workspace.downgrade();
    let file_actions = cx.global::<TitleItems>().file_actions;
    let menu = ContextMenu::build(window, cx, |menu, _, cx| {
        let for_selection = editor.downgrade();
        let for_controls = editor.downgrade();
        let menu = menu
            .context(focus.clone())
            .action("Find a file", Box::new(ToggleFileFinder::default()))
            .action("Search this file", Box::new(buffer_search::Deploy::find()))
            .action("Search the project", Box::new(DeploySearch::default()))
            .action("Find a symbol", Box::new(ToggleOutline))
            .action("Go to line", Box::new(actions::ToggleGoToLine))
            .action("All commands", Box::new(command_palette::Toggle))
            .separator()
            .entry("All open files", None, move |window, cx| {
                if let Some(workspace) = workspace.upgrade()
                    && let Some(panel) = workspace.update(cx, |workspace, cx| {
                        workspace.focus_panel::<OpenFiles>(window, cx)
                    })
                {
                    panel.update(cx, |panel, cx| panel.show_all(window, cx));
                }
            })
            .entry(
                if show_tabs { "Hide tabs" } else { "Show tabs" },
                None,
                move |_, cx| {
                    update_settings_file(fs.clone(), cx, move |settings, _| {
                        settings.tab_bar.get_or_insert_default().show = Some(!show_tabs);
                    });
                },
            )
            .action("Split right", Box::new(pane::SplitRight::default()))
            .action("Split down", Box::new(pane::SplitDown::default()))
            .action("Hide panels", Box::new(ToggleAllDocks))
            .separator()
            .when(editor.read(cx).selection_menu_enabled(cx), |menu| {
                menu.submenu("Selection", move |menu, _, cx| {
                    let Some(editor) = for_selection.upgrade() else {
                        return menu;
                    };
                    selection_menu(editor.read(cx), menu, cx)
                })
            })
            .submenu("Editor controls", move |menu, _, cx| {
                let Some(editor) = for_controls.upgrade() else {
                    return menu;
                };
                editor.update(cx, |editor, cx| editor_controls(editor, menu, cx))
            });
        file_actions(editor, menu, cx)
            .separator()
            .action("Settings", Box::new(OpenSettings))
    });
    // A keyboard-opened popover would otherwise return to the ellipsis on Escape.
    window
        .subscribe(&menu, cx, move |menu, _: &DismissEvent, window, cx| {
            if menu.focus_handle(cx).contains_focused(window, cx) {
                window.focus(&focus, cx);
            }
        })
        .detach();
    menu
}

fn selection_menu(editor: &Editor, menu: ContextMenu, cx: &App) -> ContextMenu {
    let changes = editor.buffer().read(cx).snapshot(cx).has_diff_hunks();
    menu.context(editor.focus_handle(cx))
        .action("Select all", Box::new(actions::SelectAll))
        .action(
            "Select next occurrence",
            Box::new(actions::SelectNext {
                replace_newest: false,
            }),
        )
        .action(
            "Expand selection",
            Box::new(actions::SelectLargerSyntaxNode),
        )
        .action(
            "Shrink selection",
            Box::new(actions::SelectSmallerSyntaxNode),
        )
        .action(
            "Add cursor above",
            Box::new(actions::AddSelectionAbove {
                skip_soft_wrap: true,
            }),
        )
        .action(
            "Add cursor below",
            Box::new(actions::AddSelectionBelow {
                skip_soft_wrap: true,
            }),
        )
        .separator()
        .action("Next problem", Box::new(actions::GoToDiagnostic::default()))
        .action(
            "Previous problem",
            Box::new(actions::GoToPreviousDiagnostic::default()),
        )
        .separator()
        .action_disabled_when(!changes, "Next change", Box::new(actions::GoToHunk))
        .action_disabled_when(
            !changes,
            "Previous change",
            Box::new(actions::GoToPreviousHunk),
        )
        .separator()
        .action("Move line up", Box::new(actions::MoveLineUp))
        .action("Move line down", Box::new(actions::MoveLineDown))
        .action("Duplicate selection", Box::new(actions::DuplicateLineDown))
}

fn editor_controls(editor: &Editor, menu: ContextMenu, cx: &mut App) -> ContextMenu {
    let wrap = editor.soft_wrap_mode(cx);
    let focus = editor.focus_handle(cx);
    let mut menu = menu.context(focus.clone());
    if wrap != SoftWrap::GitDiff {
        menu.push_item(editor_toggle(
            &focus,
            "Wrap lines",
            actions::ToggleSoftWrap,
            wrap != SoftWrap::None,
        ));
    }
    menu.push_item(editor_toggle(
        &focus,
        "Line numbers",
        actions::ToggleLineNumbers,
        editor.line_numbers_enabled(cx),
    ));
    if editor.supports_minimap(cx) {
        menu.push_item(editor_toggle(
            &focus,
            "Minimap",
            actions::ToggleMinimap,
            editor.minimap().is_some(),
        ));
    }
    if editor.supports_inlay_hints(cx) {
        menu.push_item(editor_toggle(
            &focus,
            "Inlay hints",
            actions::ToggleInlayHints,
            editor.inlay_hints_enabled(),
        ));
    }
    if editor.supports_code_lens(cx) {
        menu.push_item(editor_toggle(
            &focus,
            "Code lens",
            actions::ToggleCodeLens,
            editor.code_lens_enabled(),
        ));
    }
    if editor.supports_semantic_tokens(cx) {
        menu.push_item(editor_toggle(
            &focus,
            "Semantic highlights",
            actions::ToggleSemanticHighlights,
            editor.semantic_highlights_enabled(),
        ));
    }
    if editor.lsp_data_enabled() {
        menu.push_item(editor_toggle(
            &focus,
            "Diagnostics",
            actions::ToggleDiagnostics,
            editor.diagnostics_enabled()
                && editor.diagnostics_max_severity != DiagnosticSeverity::Off,
        ));
    }
    (cx.global::<TitleItems>().extra_controls)(editor, menu, cx)
}
