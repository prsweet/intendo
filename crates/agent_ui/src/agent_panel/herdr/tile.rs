//! One agent on a page of Swarm: its terminal, with a line above it about who it is
//! and one below about what it changed.

use agent_grid::Side;
use agent_hub_client::{AgentChoice, Seat};
use agent_picker::AgentOptions;
use gpui::{DragMoveEvent, Global, MouseButton};
use ui::{AgentThreadStatus, CommonAnimationExt as _, DiffStat};
use workspace::pane;

use super::{notices::names, tiles::drop_side, *};

pub(super) fn program_icon(cli: Option<&str>) -> Icon {
    let icon = match cli {
        Some("claude") => IconName::AiClaude,
        Some("codex") => IconName::AiOpenAi,
        _ => IconName::Terminal,
    };
    Icon::new(icon).size(IconSize::Small)
}

pub(super) fn agent_program(
    project: &ProjectState,
    agent: &agent_hub_client::Agent,
    choice: Option<&AgentChoice>,
) -> (Icon, Option<SharedString>) {
    let saved = agent.saved_as.as_ref().map(AgentChoice::saved);
    let choice = choice.or(saved.as_ref());
    let options = choice.map(|_| AgentOptions::of(project));
    let configured = options.as_ref().zip(choice);
    let program = configured.and_then(|(options, choice)| options.cli_of(choice));
    let cli = agent
        .cli
        .as_deref()
        .or_else(|| program.map(|program| program.id.as_str()));
    let label = configured
        .filter(|_| program.map(|program| program.id.as_str()) == cli)
        .map(|(options, choice)| options.runs_on_in_short(choice))
        .filter(|label| !label.is_empty())
        .or_else(|| {
            cli.map(|id| {
                project
                    .clis
                    .iter()
                    .find(|program| program.id == id)
                    .map_or_else(
                        || SharedString::from(id),
                        |program| program.name.clone().into(),
                    )
            })
        });
    (program_icon(cli), label)
}

pub(super) fn program_label(model: Option<SharedString>) -> Div {
    div().min_w_0().children(model.map(|model| {
        Label::new(model)
            .size(LabelSize::Small)
            .color(Color::Muted)
            .truncate()
    }))
}

pub(super) fn branch_label(branch: SharedString) -> impl IntoElement {
    h_flex()
        .id("terminal-git-branch")
        .debug_selector(|| "terminal-git-branch".into())
        .min_w_0()
        .gap_1()
        .child(
            Icon::new(IconName::GitBranch)
                .size(IconSize::XSmall)
                .color(Color::Muted),
        )
        .child(
            div().min_w_0().child(
                Label::new(branch.clone())
                    .size(LabelSize::Small)
                    .color(Color::Muted)
                    .truncate(),
            ),
        )
        .tooltip(Tooltip::text(branch))
}

const MAX_LISTED_FILES: usize = 8;

/// What the program in an agent terminal last reported about itself. One that
/// never reported anything looks idle, as every terminal does.
pub fn terminal_agent_status(terminal_id: TerminalId, cx: &App) -> AgentThreadStatus {
    let Some(terminals) = hc_terminal::HcTerminals::try_global(cx) else {
        return AgentThreadStatus::default();
    };
    match terminals.read(cx).status(&terminal_id.to_key_string()) {
        Some("working") => AgentThreadStatus::Running,
        Some("blocked") => AgentThreadStatus::WaitingForConfirmation,
        Some("error") => AgentThreadStatus::Error,
        _ => AgentThreadStatus::default(),
    }
}

/// Opens the diff of what was changed in a folder. Handled by `agent_review`, which
/// can see the git views; this crate can't.
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = agent, no_json, no_register)]
pub struct ReviewChanges {
    /// The top of the repository, or of an agent's own copy of it.
    pub root: PathBuf,
    /// Shows everything since this commit rather than what is not committed yet.
    pub since: Option<String>,
    pub by: ReviewedBy,
}

/// Opens the files of a branch, to read, comment on and edit them. Handled like
/// [`ReviewChanges`].
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = agent, no_json, no_register)]
pub struct OpenBranchFiles {
    /// The branch's own folder.
    pub root: PathBuf,
    /// The commit that it began from.
    pub since: String,
}

/// Opens what one commit of the project changed. Handled like [`ReviewChanges`].
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = agent, no_json, no_register)]
pub struct ShowCommit {
    pub commit: String,
}

/// Who gets the comments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewedBy {
    /// `TerminalId::to_key_string` of the agent.
    Agent { terminal: String },
    /// It goes back to whoever leads the branch, or worked in it last.
    Branch { plan: PlanId, branch: BranchId },
}

/// How to tell which branch's changes are in front in a workspace. Set by
/// `agent_review`, which opens them, so that whoever only asks needs no git views.
pub struct ReviewedBranch(pub fn(&Workspace, &App) -> Option<(PlanId, BranchId)>);

impl Global for ReviewedBranch {}

/// `agent_review` supplies the view so that the branch page can show it without depending on the editor.
pub struct BranchScreens(
    pub fn(Entity<ProjectAgents>, PlanId, BranchId, &mut Window, &mut App) -> gpui::AnyView,
);

impl Global for BranchScreens {}

pub fn reviewed_branch(workspace: &Workspace, cx: &App) -> Option<(PlanId, BranchId)> {
    (cx.try_global::<ReviewedBranch>()?.0)(workspace, cx)
}

#[derive(Clone)]
struct DraggedTile {
    terminal_id: TerminalId,
    title: SharedString,
}

impl Render for DraggedTile {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .h(Tab::container_height(cx))
            .px_2()
            .gap_1p5()
            .rounded_sm()
            .border_1()
            .border_color(cx.theme().colors().border)
            .bg(cx.theme().colors().tab_active_background)
            .child(
                Icon::new(IconName::Terminal)
                    .size(IconSize::Small)
                    .color(Color::Muted),
            )
            .child(Label::new(self.title.clone()).size(LabelSize::Small))
    }
}

impl AgentPanel {
    /// The terminal of an agent and nothing around it, except for what is searched
    /// in it.
    pub(super) fn render_terminal(&self, terminal_id: TerminalId, cx: &mut Context<Self>) -> Div {
        let Some(terminal) = self.terminals.get(&terminal_id) else {
            return self.render_missing_terminal(terminal_id, cx);
        };
        let search_bar = terminal
            .search_bar
            .clone()
            .filter(|search_bar| !search_bar.read(cx).is_dismissed());
        v_flex()
            .relative()
            .size_full()
            .when_some(search_bar, |this, search_bar| {
                this.child(
                    v_flex()
                        .group("toolbar")
                        .relative()
                        .py(DynamicSpacing::Base06.rems(cx))
                        .px(DynamicSpacing::Base08.rems(cx))
                        .border_b_1()
                        .border_color(cx.theme().colors().border_variant)
                        .bg(cx.theme().colors().toolbar_background)
                        .child(search_bar),
                )
            })
            // Text does not start at the very edge of what is above it.
            .child(div().flex_1().min_h_0().pt_1().child(terminal.view.clone()))
            .child(self.render_drag_target(Some(terminal_id), cx))
    }

    pub(super) fn render_tile(
        &self,
        page: &Page,
        terminal_id: TerminalId,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(terminal) = self.terminals.get(&terminal_id) else {
            return self
                .render_missing_terminal(terminal_id, cx)
                .into_any_element();
        };
        let shown_drop_side = self
            .herdr
            .swarm
            .tiles(page)
            .filter(|_| cx.has_active_drag())
            .and_then(|tiles| tiles.drop_side_on(terminal_id));

        v_flex()
            .id(SharedString::from(format!("agent-tile-{terminal_id}")))
            .group("agent-tile")
            .relative()
            .size_full()
            .overflow_hidden()
            .child(self.render_tile_header(page, terminal_id, terminal, width, cx))
            .child(self.render_terminal(terminal_id, cx).flex_1().min_h_0())
            .children(self.render_tile_footer(terminal_id, cx))
            .when_some(shown_drop_side, |this, side| {
                this.child(
                    div()
                        .absolute()
                        .bg(cx.theme().colors().drop_target_background)
                        .map(|this| match side {
                            None => this.inset_0(),
                            Some(Side::Left) => this.top_0().bottom_0().left_0().w_1_2(),
                            Some(Side::Right) => this.top_0().bottom_0().right_0().w_1_2(),
                            Some(Side::Above) => this.left_0().right_0().top_0().h_1_2(),
                            Some(Side::Below) => this.left_0().right_0().bottom_0().h_1_2(),
                        }),
                )
            })
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedTile>, _, cx| {
                    if !event.bounds.contains(&event.event.position) {
                        return;
                    }
                    let position = event.event.position - event.bounds.origin;
                    let target = (event.drag(cx).terminal_id != terminal_id)
                        .then(|| (terminal_id, drop_side(position, event.bounds.size)));
                    this.drag_tile_over(target, cx);
                }),
            )
            .on_drop(cx.listener(|this, dragged: &DraggedTile, window, cx| {
                this.drop_dragged_tile(dragged.terminal_id, window, cx);
            }))
            .into_any_element()
    }

    fn render_tile_footer(
        &self,
        terminal_id: TerminalId,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let directory = self.herdr.tracked.get(&terminal_id)?;
        let summary = self.herdr.changes.read(cx).summary(directory)?;
        let file_count = summary.files.len();
        let action = ReviewChanges {
            root: summary.root.clone(),
            since: None,
            by: ReviewedBy::Agent {
                terminal: terminal_id.to_key_string(),
            },
        };
        let shared_files = self.shared_files(terminal_id, cx);
        if file_count == 0 && shared_files.is_none() {
            return None;
        }
        Some(
            h_flex()
                .flex_none()
                .h(Tab::container_height(cx))
                .pl_2()
                .pr_1()
                .gap_1p5()
                .border_t_1()
                .border_color(cx.theme().colors().border_variant)
                .bg(cx.theme().colors().panel_background)
                .when_some(shared_files, |this, (label, files)| {
                    this.child(
                        h_flex()
                            .id("shared-files")
                            .gap_1()
                            .child(
                                Icon::new(IconName::Warning)
                                    .size(IconSize::XSmall)
                                    .color(Color::Warning),
                            )
                            .child(
                                Label::new(label)
                                    .size(LabelSize::Small)
                                    .color(Color::Warning),
                            )
                            .tooltip(move |_, cx| {
                                Tooltip::with_meta(
                                    "Other agents are changing these too",
                                    None,
                                    files.clone(),
                                    cx,
                                )
                            }),
                    )
                })
                .child(div().flex_1())
                .when(file_count > 0, |this| {
                    this.child(
                        Label::new(if file_count == 1 {
                            "1 file".to_string()
                        } else {
                            format!("{file_count} files")
                        })
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                    )
                    .child(DiffStat::new(
                        "agent-diff-stat",
                        summary.added() as usize,
                        summary.removed() as usize,
                    ))
                    .child(
                        Button::new("review", "Review")
                            .label_size(LabelSize::Small)
                            .tooltip(Tooltip::text(
                                "Read the diff, comment on it, and send the comments back",
                            ))
                            .on_click(move |_, window, cx| {
                                window.dispatch_action(action.boxed_clone(), cx);
                            }),
                    )
                }),
        )
    }

    /// The agent whose work comes before what this one was started for.
    fn waits_for(&self, terminal_id: TerminalId, cx: &App) -> Option<String> {
        let project = self.herdr.project_agents(cx)?;
        let agent = project.agent(&self.agent_address(terminal_id, cx)?)?;
        let awaited = agent.waits_for.as_ref()?;
        let name = project.agent(awaited).map(|agent| &agent.name);
        Some(name.unwrap_or(awaited).clone())
    }

    /// How many files of this agent others are changing too, and which.
    fn shared_files(&self, terminal_id: TerminalId, cx: &App) -> Option<(String, String)> {
        let address = self.agent_address(terminal_id, cx)?;
        let project = self.herdr.project_agents(cx)?;
        let files = project
            .overlaps_of(&address)
            .map(|overlap| {
                let others = overlap
                    .agents
                    .iter()
                    .filter(|agent| agent.address.as_deref() != Some(&address))
                    .map(|agent| agent.name.as_str());
                format!("{}: {}", overlap.path.display(), names(others))
            })
            .collect::<Vec<_>>();
        let label = match files.len() {
            0 => return None,
            1 => "1 shared file".to_owned(),
            count => format!("{count} shared files"),
        };
        let more = files.len().saturating_sub(MAX_LISTED_FILES);
        let listed = files.into_iter().take(MAX_LISTED_FILES);
        let more = (more > 0).then(|| format!("and {more} more"));
        Some((label, listed.chain(more).join("\n")))
    }

    fn tile_branch(&self, terminal: TerminalId, cx: &App) -> Option<SharedString> {
        if let Some(directory) = self.herdr.tracked.get(&terminal) {
            let summary = self.herdr.changes.read(cx).summary(directory)?;
            return Some(
                summary
                    .branch
                    .clone()
                    .unwrap_or_else(|| "No commits yet".into()),
            );
        }
        let (plan, branch) = self.branch_of_user_terminal(terminal, cx)?;
        Some(
            self.branch(plan, &branch, cx)?
                .place
                .as_ref()?
                .git_branch
                .clone()
                .into(),
        )
    }

    fn tile_program(&self, terminal: TerminalId, cx: &App) -> Option<(Icon, SharedString)> {
        let project = self.herdr.project_state(cx)?;
        let agent = project.agent(&self.agent_address(terminal, cx)?)?;
        let choice = match &agent.seat {
            Some(Seat::Employee { plan, branch, step }) => self
                .branch(*plan, branch, cx)?
                .step(step)
                .map(|step| &step.draft.who),
            _ => None,
        };
        let (icon, label) = agent_program(project, agent, choice);
        Some((icon, label?))
    }

    fn render_tile_header(
        &self,
        page: &Page,
        terminal_id: TerminalId,
        terminal: &AgentTerminal,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_active = self.active_terminal_id() == Some(terminal_id);
        let is_own = *page == Page::Own;
        let is_users = !is_own && self.branch_of_user_terminal(terminal_id, cx).is_some();
        let tiles = self.herdr.swarm.tiles(page);
        let is_only_tile = tiles.is_none_or(|tiles| tiles.terminal_ids().len() <= 1);
        let is_maximized = tiles.is_some_and(|tiles| tiles.is_maximized(terminal_id));
        let status = terminal_agent_status(terminal_id, cx);
        let branch = self.tile_branch(terminal_id, cx);
        let program = self.tile_program(terminal_id, cx);
        let record = HcTerminals::try_global(cx)
            .and_then(|terminals| terminals.read(cx).record(&terminal_id.to_key_string()));
        let named = record
            .and_then(given_name)
            .map(|name| SharedString::from(name.to_owned()));
        let requester = record.and_then(|record| {
            Self::requester_label(self.herdr.project_state(cx)?, &record.address, cx)
        });
        let title = named.unwrap_or_else(|| terminal.title(cx));
        let title = if title.is_empty() {
            SharedString::from("Terminal")
        } else {
            title
        };
        let starts_after = self
            .waits_for(terminal_id, cx)
            .map(|name| SharedString::from(format!("Starts after {name}")));
        let details = self
            .machine_of(terminal_id, cx)
            .into_iter()
            .chain(
                hc_terminal::HcTerminals::try_global(cx)
                    .map(|terminals| terminals.read(cx).labels(&terminal_id.to_key_string()))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(name, value)| SharedString::from(format!("{name}={value}"))),
            )
            .chain(starts_after)
            .join(" · ");
        let colors = cx.theme().colors();

        let status_icon = match status {
            AgentThreadStatus::Running => Icon::new(IconName::LoadCircle)
                .size(IconSize::Small)
                .color(Color::Muted)
                .with_rotate_animation(2)
                .into_any_element(),
            AgentThreadStatus::WaitingForConfirmation => Icon::new(IconName::Warning)
                .size(IconSize::Small)
                .color(Color::Warning)
                .into_any_element(),
            AgentThreadStatus::Error => Icon::new(IconName::Close)
                .size(IconSize::Small)
                .color(Color::Error)
                .into_any_element(),
            _ if terminal.has_notification => Icon::new(IconName::Circle)
                .size(IconSize::Small)
                .color(Color::Accent)
                .into_any_element(),
            _ if let Some((icon, _)) = &program => icon.clone().into_any_element(),
            _ => Icon::new(IconName::Terminal)
                .size(IconSize::Small)
                .color(if is_active {
                    Color::Default
                } else {
                    Color::Muted
                })
                .into_any_element(),
        };

        let title_element = match terminal.title_editor.clone() {
            Some(title_editor) => div()
                .flex_1()
                .on_action(cx.listener(move |this, _: &menu::Confirm, window, cx| {
                    this.stop_editing_terminal_title(terminal_id, true, window, cx);
                }))
                .on_action(
                    cx.listener(move |this, _: &editor::actions::Cancel, window, cx| {
                        this.stop_editing_terminal_title(terminal_id, true, window, cx);
                    }),
                )
                .child(title_editor)
                .into_any_element(),
            None => h_flex()
                .flex_1()
                .gap_1p5()
                .min_w_0()
                .overflow_hidden()
                .child(
                    div().min_w_0().child(
                        Label::new(title.clone())
                            .size(LabelSize::Small)
                            .weight(gpui::FontWeight::SEMIBOLD)
                            .truncate(),
                    ),
                )
                .children(requester)
                .children(program.map(|(_, model)| program_label(Some(model))))
                .into_any_element(),
        };

        let buttons = h_flex()
            .flex_none()
            .gap_0p5()
            .when(is_own && !is_active, |this| {
                this.visible_on_hover("agent-tile")
            })
            .when(status == AgentThreadStatus::Running, |this| {
                this.child(
                    IconButton::new("stop", IconName::Stop)
                        .icon_size(IconSize::Small)
                        .tooltip(Tooltip::text("Stop what it is doing"))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.stop_agent(terminal_id, cx)),
                        ),
                )
            })
            .when(is_own, |this| {
                this.child(
                    IconButton::new("new-agent", IconName::Plus)
                        .icon_size(IconSize::Small)
                        .tooltip(Tooltip::for_action_title("New agent", &StartAgent))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.activate_terminal(terminal_id, true, window, cx);
                            window.dispatch_action(StartAgent.boxed_clone(), cx);
                        })),
                )
                .child(
                    IconButton::new("split", IconName::Split)
                        .icon_size(IconSize::Small)
                        .tooltip(Tooltip::for_action_title(
                            "Split right",
                            &pane::SplitRight::default(),
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.activate_terminal(terminal_id, false, window, cx);
                            this.split_tile(Side::Right, window, cx);
                        })),
                )
            })
            .when(!is_only_tile, |this| {
                let (icon, tooltip) = if is_maximized {
                    (IconName::Minimize, "Show all agents")
                } else {
                    (IconName::Maximize, "Show only this agent")
                };
                this.child(
                    IconButton::new("maximize", icon)
                        .icon_size(IconSize::Small)
                        .tooltip(Tooltip::for_action_title(tooltip, &ToggleZoom))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.activate_terminal(terminal_id, true, window, cx);
                            this.toggle_maximized_tile(terminal_id, cx);
                        })),
                )
            })
            .when(is_own, |this| {
                this.child(
                    IconButton::new("hide", IconName::Close)
                        .icon_size(IconSize::Small)
                        .tooltip(|_, cx| {
                            Tooltip::with_meta(
                                "Hide",
                                Some(&pane::CloseActiveItem::default()),
                                "It keeps running. Open it again from the sidebar",
                                cx,
                            )
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.hide_tile(terminal_id, window, cx);
                        })),
                )
            })
            .when(is_users, |this| {
                this.child(
                    IconButton::new("close-terminal", IconName::Close)
                        .icon_size(IconSize::Small)
                        .tooltip(Tooltip::text("Close, and end what runs in it"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_terminal(terminal_id, window, cx);
                        })),
                )
            });

        let narrow = width < px(380.);
        v_flex()
            .id("agent-tile-header")
            .flex_none()
            .px_2()
            .py_1()
            .overflow_hidden()
            .border_b_1()
            .border_color(colors.border)
            .bg(if is_active {
                colors.tab_active_background
            } else {
                colors.tab_bar_background
            })
            .child(
                h_flex()
                    .w_full()
                    .min_h_8()
                    .gap_1p5()
                    .child(status_icon)
                    .child(title_element)
                    .when(!details.is_empty(), |this| {
                        this.child(
                            div().flex_none().max_w(px(260.)).overflow_hidden().child(
                                Label::new(details)
                                    .size(LabelSize::Small)
                                    .color(Color::Muted)
                                    .truncate(),
                            ),
                        )
                    })
                    .when(
                        status == AgentThreadStatus::WaitingForConfirmation,
                        |this| {
                            this.child(
                                Label::new("Needs you")
                                    .size(LabelSize::Small)
                                    .color(Color::Warning),
                            )
                        },
                    )
                    .when(!narrow, |this| {
                        this.children(
                            branch.clone().map(|branch| {
                                div().max_w_1_2().min_w_0().child(branch_label(branch))
                            }),
                        )
                    })
                    .child(buttons),
            )
            .when(narrow, |this| {
                this.children(
                    branch.map(|branch| div().pl_5().w_full().child(branch_label(branch))),
                )
            })
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    if event.click_count() == 2 {
                        this.edit_terminal_title(terminal_id, window, cx);
                    } else {
                        this.activate_terminal(terminal_id, true, window, cx);
                    }
                }),
            )
            .on_drag(DraggedTile { terminal_id, title }, |tile, _, _, cx| {
                cx.new(|_| tile.clone())
            })
    }
}
