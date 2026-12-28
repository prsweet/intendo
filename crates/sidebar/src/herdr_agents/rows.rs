//! How the rows look, and what a click on them does.

use agent_ui::{ShownAgents, edit_agent_labels};
use gpui::MouseButton;
use plan_view::StandingIcon;

use super::*;

/// Puts the icon of a row below the name of the one above it.
const INDENT: Pixels = px(22.);
const MAX_INDENTED: usize = 3;

struct Row {
    id: ElementId,
    text: RowText,
    requester: Option<Div>,
    standing: Option<Standing>,
    /// For who waits for the next task.
    idle_icon: IconName,
    is_selected: bool,
    is_focused: bool,
    /// In place of the name while it is being changed.
    name_editor: Option<AnyElement>,
    /// Shown while the pointer is over the row.
    action: Option<AnyElement>,
}

impl Row {
    fn render(
        self,
        on_hover: impl Fn(&bool, &mut Window, &mut App) + 'static,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> AnyElement {
        let colors = cx.theme().colors();
        let icon = match self.standing {
            Some(standing) => StandingIcon::new(standing).into_any_element(),
            None => Icon::new(self.idle_icon)
                .size(IconSize::Small)
                .color(Color::Muted)
                .into_any_element(),
        };
        let RowText {
            name,
            detail,
            name_highlights,
            detail_highlights,
        } = self.text;
        let shown_name = self.name_editor.unwrap_or_else(|| {
            HighlightedLabel::new(name, name_highlights)
                .when(self.is_selected, |label| {
                    label.weight(gpui::FontWeight::SEMIBOLD)
                })
                .truncate()
                .into_any_element()
        });
        let shown_detail = detail.map(|detail| {
            HighlightedLabel::new(detail, detail_highlights)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .truncate()
        });
        v_flex()
            .id(self.id)
            .cursor_pointer()
            .w_full()
            .flex_none()
            .overflow_hidden()
            .py_1()
            .px_1p5()
            .border_1()
            .rounded_md()
            .border_color(gpui::transparent_black())
            .when(self.is_selected, |this| this.bg(colors.element_selected))
            .when(self.is_focused, |this| {
                this.border_color(colors.panel_focused_border)
            })
            .hover(|style| style.bg(colors.ghost_element_hover))
            .active(|style| style.bg(colors.ghost_element_active))
            .on_hover(on_hover)
            .on_click(on_click)
            .child(
                h_flex()
                    .w_full()
                    .h_5()
                    .gap_1p5()
                    .child(h_flex().size_4().flex_none().justify_center().child(icon))
                    .child(div().min_w_0().flex_1().child(shown_name))
                    .children(self.requester)
                    .when_some(self.action, |this, action| {
                        this.child(
                            div()
                                .flex_none()
                                .child(action)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                        )
                    }),
            )
            .when_some(shown_detail, |this, detail| {
                this.child(
                    h_flex()
                        .w_full()
                        .gap_1p5()
                        .child(div().size_4().flex_none())
                        .child(div().min_w_0().flex_1().child(detail)),
                )
            })
            .into_any_element()
    }
}

fn heading(title: &'static str) -> Div {
    div()
        .px_2p5()
        .pt_2()
        .pb_1()
        .child(Label::new(title).size(LabelSize::Small).color(Color::Muted))
}

impl Opens {
    /// No two rows of a project may have the same: they would share whether the pointer
    /// is over them.
    pub(super) fn id(&self) -> String {
        match self {
            Self::ProjectManager => "manager".into(),
            Self::Branch(plan, branch) => format!("branch-{plan}-{branch}"),
            Self::TryOut { id, .. } => format!("try-out-{id}"),
            Self::Agent { address } => format!("agent-{address}"),
        }
    }

    fn icon(&self, depth: usize) -> IconName {
        match self {
            Self::ProjectManager => IconName::ListTree,
            Self::Branch(..) => IconName::GitBranch,
            Self::TryOut { .. } => IconName::PlayOutlined,
            Self::Agent { .. } if depth == 0 => IconName::Terminal,
            Self::Agent { .. } => IconName::ForwardArrow,
        }
    }
}

impl Sidebar {
    fn terminal_requester(&self, address: &str, cx: &App) -> Option<Div> {
        let project = self
            .followed_projects
            .projects
            .iter()
            .filter_map(|project| project.agents.read(cx).state())
            .find(|project| project.agent(address).is_some())?;
        AgentPanel::requester_label(project, address, cx)
    }

    fn row_requester(&self, row: &HerdrRow, cx: &App) -> Option<Div> {
        match &row.opens {
            Opens::Agent { address }
            | Opens::TryOut {
                runner: Some(address),
                ..
            } => self.terminal_requester(address, cx),
            Opens::TryOut { runner: None, .. } => None,
            Opens::ProjectManager | Opens::Branch(..) => {
                let key = row.workspace.as_ref()?.read(cx).project_group_key(cx);
                let project = self
                    .followed_projects
                    .projects
                    .iter()
                    .find(|project| project.key == key)?;
                let state = project.agents.read(cx).state()?;
                let manager = if let Opens::Branch(plan, branch) = &row.opens {
                    state.branch_manager(*plan, branch)?
                } else {
                    state.project_manager()?
                };
                AgentPanel::requester_label(state, &manager.address, cx)
            }
        }
    }

    pub(crate) fn open_herdr_row(
        &mut self,
        row: &HerdrRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(multi_workspace) = self.multi_workspace.upgrade() else {
            return;
        };
        let workspace = row
            .workspace
            .clone()
            .unwrap_or_else(|| multi_workspace.read(cx).workspace().clone());
        self.selection = None;
        multi_workspace.update(cx, |multi_workspace, cx| {
            multi_workspace.activate(workspace.clone(), None, window, cx);
        });
        let Some(panel) = workspace.read(cx).panel::<AgentPanel>(cx) else {
            return;
        };
        panel.update(cx, |panel, cx| match &row.opens {
            Opens::ProjectManager | Opens::TryOut { runner: None, .. } => {
                panel.show_manager(window, cx)
            }
            Opens::Branch(plan, branch) => panel.show_branch(*plan, branch, window, cx),
            Opens::Agent { address }
            | Opens::TryOut {
                runner: Some(address),
                ..
            } => panel.show_agent(address, window, cx),
        });
        workspace.update(cx, |workspace, cx| {
            workspace.focus_panel::<AgentPanel>(window, cx);
        });
    }

    pub(crate) fn render_herdr_row(
        &self,
        ix: usize,
        row: &HerdrRow,
        is_focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = match &row.workspace {
            Some(workspace) => format!("{}-{}", row.opens.id(), workspace.entity_id()),
            None => row.opens.id(),
        };
        let shown = Row {
            is_selected: is_focused || self.is_shown(row, cx),
            id: ElementId::from(id),
            text: row.text.clone(),
            requester: self.row_requester(row, cx),
            standing: row.standing,
            idle_icon: row.opens.icon(row.depth),
            is_focused,
            name_editor: None,
            action: None,
        }
        .render(
            self.on_row_hover(ix, cx),
            cx.listener({
                let row = row.clone();
                move |this, _, window, cx| this.open_herdr_row(&row, window, cx)
            }),
            cx,
        );
        v_flex()
            .w_full()
            .when(row.starts_section, |this| {
                this.border_t_1().border_color(cx.theme().colors().border)
            })
            .children(row.starts_section.then(|| heading("Other agents")))
            .when(row.branch_count > 0, |this| {
                this.child(
                    h_flex()
                        .px_3()
                        .pt_3()
                        .pb_1()
                        .gap_1p5()
                        .child(
                            Icon::new(IconName::GitBranch)
                                .size(IconSize::XSmall)
                                .color(Color::Muted),
                        )
                        .child(
                            Label::new("Branches")
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        )
                        .child(div().flex_1())
                        .child(
                            Label::new(row.branch_count.to_string())
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                )
            })
            .child(
                div()
                    .w_full()
                    .pr_2()
                    .pl_2()
                    .when(!matches!(row.opens, Opens::Branch(..)), |this| {
                        this.pl(px(8.) + INDENT * row.depth.min(MAX_INDENTED) as f32)
                    })
                    .child(shown),
            )
            .children(row.ends_team.then(|| heading("Your agents")))
            .into_any_element()
    }

    fn shown_agents(&self, cx: &App) -> Option<ShownAgents> {
        let panel = self
            .active_workspace(cx)?
            .read(cx)
            .panel::<AgentPanel>(cx)?;
        panel.read(cx).shown_agents(cx)
    }

    /// Whether this is what the panel shows.
    fn is_shown(&self, row: &HerdrRow, cx: &App) -> bool {
        let active = self.active_workspace(cx);
        let reviewed = active
            .as_ref()
            .and_then(|workspace| agent_ui::reviewed_branch(workspace.read(cx), cx));
        // Its changes may be open beside the project, in their own folder.
        if let (Opens::Branch(plan, branch), Some((reviewed_plan, reviewed))) =
            (&row.opens, reviewed)
        {
            return *plan == reviewed_plan && *branch == reviewed;
        }
        if row.workspace.is_some() && row.workspace != active {
            return false;
        }
        match (&row.opens, self.shown_agents(cx)) {
            (Opens::ProjectManager, Some(ShownAgents::Manager)) => true,
            (Opens::Branch(plan, branch), Some(ShownAgents::Branch(shown_plan, shown))) => {
                *plan == shown_plan && *branch == shown
            }
            (
                Opens::Agent { address }
                | Opens::TryOut {
                    runner: Some(address),
                    ..
                },
                Some(ShownAgents::Own),
            ) => {
                let Some(ActiveEntry::Terminal { terminal_id, .. }) = &self.active_entry else {
                    return false;
                };
                HcTerminals::try_global(cx).is_some_and(|terminals| {
                    let terminals = terminals.read(cx);
                    let record = terminals.record(&terminal_id.to_key_string());
                    record.is_some_and(|record| record.address == *address)
                })
            }
            _ => false,
        }
    }

    pub(crate) fn render_terminal_agent(
        &self,
        ix: usize,
        terminal: &TerminalEntry,
        is_active: bool,
        is_focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let terminal_id = terminal.metadata.terminal_id;
        let key = terminal_id.to_key_string();
        let record = HcTerminals::try_global(cx)
            .and_then(|terminals| terminals.read(cx).record(&key).cloned());
        let mut text = text_of_terminal(&terminal.metadata, record.as_ref());
        text.name_highlights = terminal.highlight_positions.clone();

        let is_renaming = self.rename_target == Some(RenameTarget::Terminal(terminal_id));
        let is_hovered = self.hovered_thread_index == Some(ix);
        let close = (is_hovered && !is_renaming).then(|| {
            let focus_handle = self.focus_handle.clone();
            let metadata = terminal.metadata.clone();
            let workspace = terminal.workspace.clone();
            IconButton::new("close-terminal", IconName::Close)
                .icon_size(IconSize::Small)
                .icon_color(Color::Muted)
                .tooltip(move |_window, cx| {
                    Tooltip::for_action_in("Close agent", &ArchiveSelectedThread, &focus_handle, cx)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close_terminal(&metadata, &workspace, window, cx);
                }))
                .into_any_element()
        });
        let metadata = terminal.metadata.clone();
        let workspace = terminal.workspace.clone();
        Row {
            id: ElementId::from(format!("terminal-{terminal_id}")),
            text,
            requester: record
                .as_ref()
                .filter(|_| !is_renaming)
                .and_then(|record| self.terminal_requester(&record.address, cx)),
            standing: record.as_ref().and_then(standing_of),
            idle_icon: IconName::Terminal,
            is_selected: is_active
                && matches!(self.shown_agents(cx), None | Some(ShownAgents::Own)),
            is_focused,
            name_editor: is_renaming
                .then(|| self.render_rename_title_editor(cx).into_any_element()),
            action: close,
        }
        .render(
            self.on_row_hover(ix, cx),
            cx.listener(move |this, _, window, cx| {
                this.selection = None;
                let (metadata, workspace) = (metadata.clone(), workspace.clone());
                this.activate_terminal_entry(metadata, workspace, false, window, cx);
            }),
            cx,
        )
        .into_any_element()
    }

    fn on_row_hover(
        &self,
        ix: usize,
        cx: &mut Context<Self>,
    ) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        cx.listener(move |this, is_hovered: &bool, _window, cx| {
            if *is_hovered {
                this.hovered_thread_index = Some(ix);
            } else if this.hovered_thread_index == Some(ix) {
                this.hovered_thread_index = None;
            }
            cx.notify();
        })
    }

    pub(crate) fn render_agent_shortcuts(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let workspace = self.active_workspace(cx)?;
        let panel = workspace.read(cx).panel::<AgentPanel>(cx)?;
        if !self.is_threads_list_view_active()
            || !AgentPanel::is_visible(&workspace, cx)
            || !panel.read(cx).offers_agents(cx)
        {
            return None;
        }
        let shortcut = |id: &'static str, icon, title: &'static str| {
            ui::ButtonLike::new(id)
                .full_width()
                .tab_index(0_isize)
                .aria_label(title)
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
                        .child(Label::new(title).size(LabelSize::Small)),
                )
        };
        let saved = panel.downgrade();
        let own = matches!(self.shown_agents(cx), Some(ShownAgents::Own));
        Some(
            v_flex()
                .flex_none()
                .mx_2()
                .py_2()
                .gap_1()
                .border_t_1()
                .border_color(cx.theme().colors().border)
                .child(
                    shortcut("own-agents", IconName::Terminal, "Your agents")
                        .toggle_state(own)
                        .on_click(move |_, window, cx| {
                            panel.update(cx, |panel, cx| panel.show_own_agents(window, cx));
                            workspace.update(cx, |workspace, cx| {
                                workspace.focus_panel::<AgentPanel>(window, cx)
                            });
                        }),
                )
                .child(
                    PopoverMenu::new("saved-agents")
                        .trigger(shortcut(
                            "open-saved-agents",
                            IconName::Bookmark,
                            "Saved agents",
                        ))
                        .anchor(gpui::Anchor::BottomLeft)
                        .menu(move |window, cx| {
                            Some(
                                saved
                                    .upgrade()?
                                    .update(cx, |panel, cx| panel.saved_agents_menu(window, cx)),
                            )
                        }),
                ),
        )
    }

    /// Switches between the project manager and the pages of the branches.
    pub(crate) fn render_agents_buttons(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let panel = self
            .active_workspace(cx)?
            .read(cx)
            .panel::<AgentPanel>(cx)?;
        let panel = panel.read(cx);
        panel.offers_agents(cx).then(|| {
            let shows_manager = panel.shows_manager();
            h_flex()
                .gap_1()
                .child(
                    IconButton::new("agent-manager", IconName::ListTree)
                        .icon_size(IconSize::Small)
                        .toggle_state(shows_manager)
                        .tooltip(|_, cx| {
                            Tooltip::with_meta(
                                "Manager",
                                Some(&agent_ui::ShowManager),
                                "Say what you want and approve the plan",
                                cx,
                            )
                        })
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(agent_ui::ShowManager), cx)
                        }),
                )
                .child(
                    IconButton::new("agent-swarm", IconName::GitGraph)
                        .icon_size(IconSize::Small)
                        .toggle_state(!shows_manager)
                        .tooltip(|_, cx| {
                            Tooltip::with_meta(
                                "Swarm",
                                Some(&agent_ui::ShowSwarm),
                                "Every branch with its employees side by side",
                                cx,
                            )
                        })
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(agent_ui::ShowSwarm), cx)
                        }),
                )
        })
    }
}

/// An agent that the user opened here can have a name that they gave it.
fn text_of_terminal(metadata: &TerminalThreadMetadata, record: Option<&TerminalRecord>) -> RowText {
    let in_window = metadata.custom_title.as_deref().map(str::trim);
    let given = record.and_then(given_name).or(in_window);
    let given = given.filter(|name| !name.is_empty());
    let Some(record) = record else {
        let title = metadata.display_title();
        let title = still_title(&title);
        return RowText::new(title.to_owned(), None::<SharedString>);
    };
    let mut text = text_of(record);
    if let Some(name) = given {
        let title = Some(still_title(&record.title)).filter(|title| !title.is_empty());
        text = RowText::new(name.to_owned(), detail_of(name, title, record));
    }
    text
}

/// What can be done with an agent besides renaming it.
pub(crate) fn extend_terminal_menu(
    menu: ContextMenu,
    terminal_id: TerminalId,
    workspace: Option<WeakEntity<Workspace>>,
    cx: &App,
) -> ContextMenu {
    let Some(terminals) = HcTerminals::try_global(cx).filter(|_| agents_are_terminals(cx)) else {
        return menu;
    };
    let is_running = terminals
        .read(cx)
        .record(&terminal_id.to_key_string())
        .is_some();
    let Some(workspace) = workspace.filter(|_| is_running) else {
        return menu;
    };
    menu.entry("Edit labels", None, move |window, cx| {
        workspace
            .update(cx, |workspace, cx| {
                edit_agent_labels(terminal_id, workspace, window, cx)
            })
            .log_err();
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_that_the_user_gave_wins() {
        let metadata = |custom_title: Option<&str>| TerminalThreadMetadata {
            terminal_id: TerminalId::test_new(),
            title: "⠋ Running cargo test".into(),
            custom_title: custom_title.map(|title| title.to_owned().into()),
            created_at: Utc::now(),
            worktree_paths: WorktreePaths::from_path_lists(
                PathList::new(&[PathBuf::from("/project")]),
                PathList::new(&[PathBuf::from("/project")]),
            )
            .unwrap(),
            remote_connection: None,
            working_directory: None,
        };
        let record = TerminalRecord {
            address: "t3".to_owned(),
            name: Some("worker".to_owned()),
            title: "⠹ Fixing failing test".to_owned(),
            ..Default::default()
        };
        let text = |title: Option<&str>, record: Option<&TerminalRecord>| {
            let text = text_of_terminal(&metadata(title), record);
            (text.name.to_string(), text.detail.map(String::from))
        };
        let task = Some("Fixing failing test".to_owned());
        assert_eq!(
            text(Some("builder"), Some(&record)),
            ("builder".into(), task.clone())
        );
        assert_eq!(text(None, Some(&record)), ("worker".into(), task));
        assert_eq!(text(None, None), ("Running cargo test".into(), None));
    }
}
