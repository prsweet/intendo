//! The page of a branch: its employees side by side, and on the right what the user
//! can do with the branch, above whoever leads it.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use agent_hub_client::{Branch, Plan};
use agent_hub_store::branch_terminals;
use gpui::{AnyView, DragMoveEvent};
use plan_view::BranchActions;

use super::{
    finished::{ChangedFiles, is_finished},
    *,
};

const MIN_SIDE_WIDTH: Pixels = px(280.);

/// What can be done with each branch. Kept as long as the plan is open, so that a
/// note the user has begun is there when they come back.
#[derive(Default)]
pub(super) struct BranchPanels(HashMap<(PlanId, BranchId), BranchPanel>);

struct BranchPanel {
    actions: Entity<BranchActions>,
    /// Between the report and the actions, once they fill the page.
    files: Entity<ChangedFiles>,
    is_page: bool,
    width: Rc<Cell<Pixels>>,
    leader_expanded: bool,
    _subscription: Subscription,
}

struct DraggedSide;

impl Render for DraggedSide {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

impl AgentPanel {
    pub(super) fn plan<'a>(&self, plan: PlanId, cx: &'a App) -> Option<&'a Plan> {
        self.herdr.project_agents(cx)?.plan(plan)
    }

    pub(super) fn branch<'a>(
        &self,
        plan: PlanId,
        branch: &BranchId,
        cx: &'a App,
    ) -> Option<&'a Branch> {
        let mut branches = self.plan(plan, cx)?.branches.iter();
        branches.find(|it| it.id == *branch)
    }

    pub(super) fn branch_manager_terminal(&self, page: &Page, cx: &App) -> Option<TerminalId> {
        let Page::Branch(plan, branch) = page else {
            return None;
        };
        let project = self.herdr.project_state(cx)?;
        self.terminal_at(&project.branch_manager(*plan, branch)?.address, cx)
    }

    /// Shows exactly those who work in the branch now, and the terminals that the user
    /// opened there.
    pub(super) fn open_branch(
        &mut self,
        plan: PlanId,
        branch: BranchId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.herdr.project_state(cx) else {
            return;
        };
        let address = |agent: &agent_hub_client::Agent| agent.address.clone();
        let leader = project.branch_manager(plan, &branch).map(address);
        let employees = project.employees(plan, &branch).map(address);
        let employees = employees.collect::<Vec<_>>();
        let has_employees = !employees.is_empty();
        if let Some(leader) = leader {
            self.open_agent(&leader, window, cx);
        }
        let terminals = branch_terminals(plan, &branch, cx).into_iter();
        let shown = employees
            .into_iter()
            .chain(terminals.map(|terminal| terminal.address))
            .collect::<Vec<_>>();
        let shown = shown
            .iter()
            .filter_map(|address| self.open_agent(address, window, cx))
            .collect::<Vec<_>>();
        self.add_branch_panel(plan, branch.clone(), window, cx);
        self.fill_page(plan, &branch, has_employees || !shown.is_empty(), cx);

        let tiles = self.page_tiles_mut(Page::Branch(plan, branch), window, cx);
        let before = tiles.terminal_ids();
        for terminal_id in &before {
            if !shown.contains(terminal_id) {
                tiles.remove(*terminal_id);
            }
        }
        for terminal_id in shown {
            tiles.add(terminal_id, window);
        }
        if tiles.terminal_ids() != before {
            self.serialize(cx);
            cx.notify();
        }
    }

    /// Has the actions of a finished branch fill the page, with the files it
    /// changes, and makes them small again when somebody works on it.
    fn fill_page(
        &mut self,
        plan: PlanId,
        branch_id: &BranchId,
        has_tiles: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(branch) = self.branch(plan, branch_id, cx).cloned() else {
            return;
        };
        let Some(project) = &mut self.herdr.project else {
            return;
        };
        let key = (plan, branch_id.clone());
        let Some(panel) = project.branch_panels.0.get_mut(&key) else {
            return;
        };
        let is_page = is_finished(&branch, has_tiles);
        if is_page != panel.is_page || (!has_tiles && !is_page) {
            panel.leader_expanded = false;
        }
        if is_page {
            panel.files.update(cx, |files, cx| files.read(&branch, cx));
        } else if panel.is_page {
            panel.files.update(cx, |files, _| files.invalidate());
        }
        if panel.is_page != is_page {
            panel.is_page = is_page;
            let content = is_page.then(|| AnyView::from(panel.files.clone()));
            panel
                .actions
                .update(cx, |actions, cx| actions.set_page_content(content, cx));
        }
    }

    fn add_branch_panel(
        &mut self,
        plan: PlanId,
        branch: BranchId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = &mut self.herdr.project else {
            return;
        };
        let agents = project.agents.clone();
        let panels = &mut project.branch_panels.0;
        panels.retain(|(plan, _), _| {
            let plan = agents.read(cx).plan(*plan);
            plan.is_some_and(|plan| plan.state.is_open())
        });
        panels.entry((plan, branch.clone())).or_insert_with(|| {
            let screens = cx.try_global::<BranchScreens>().map(|factory| factory.0);
            let screens =
                screens.map(|show| show(agents.clone(), plan, branch.clone(), window, cx));
            let actions = cx.new(|cx| BranchActions::new(agents.clone(), plan, branch, cx));
            BranchPanel {
                _subscription: cx.subscribe_in(&actions, window, |this, _, event, window, cx| {
                    this.handle_plan_event(event, window, cx)
                }),
                actions,
                files: cx.new(|_| ChangedFiles::new(screens)),
                is_page: false,
                width: Default::default(),
                leader_expanded: false,
            }
        });
    }

    pub(super) fn render_branch(
        &self,
        plan: PlanId,
        branch: &BranchId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let page = Page::Branch(plan, branch.clone());
        let tiles = self.herdr.swarm.tiles(&page);
        let has_tiles = tiles.is_some_and(|tiles| !tiles.is_empty());
        let employees = match has_tiles {
            true => self.render_tiles(&page, cx),
            false => self.render_nobody_works(plan, branch, cx),
        };
        let panel = self
            .herdr
            .project
            .as_ref()
            .and_then(|project| project.branch_panels.0.get(&(plan, branch.clone())));
        let actions = panel
            .map(|panel| panel.actions.clone())
            .filter(|actions| actions.read(cx).has_run(cx));
        let finished = self.branch(plan, branch, cx).is_some_and(|it| {
            let project = self.herdr.project_state(cx);
            let has_employees =
                project.is_some_and(|it| it.employees(plan, branch).next().is_some());
            is_finished(it, has_employees || has_tiles)
        });
        let leader_terminal = self.branch_manager_terminal(&page, cx);
        let width = panel
            .filter(|_| finished && leader_terminal.is_some())
            .map(|panel| panel.width.clone());
        // GPUI has no container queries. Use the previous frame's width to keep the report readable beside the manager.
        let together = px(890.);
        let stacked = width.as_ref().is_some_and(|width| width.get() < together);
        let leader_only = leader_terminal.is_some()
            && ((!finished && !has_tiles) || panel.is_some_and(|panel| panel.leader_expanded));
        let header = leader_terminal
            .and_then(|id| self.render_leader_header(plan, branch, id, has_tiles, cx));
        let leader = leader_terminal.map(|terminal_id| self.render_terminal(terminal_id, cx));
        let border = cx.theme().colors().border;
        let (main, side_actions) = if finished {
            let result = div()
                .id("finished-branch")
                .debug_selector(|| "finished-branch".into())
                .size_full()
                .children(actions);
            (result.into_any_element(), None)
        } else {
            (employees, actions)
        };
        // A finished branch has a side only for its manager.
        let side = (side_actions.is_some() || leader.is_some()).then(|| {
            v_flex()
                .relative()
                .flex_none()
                .h_full()
                .map(|side| {
                    if leader_only {
                        side.w_full()
                    } else if stacked {
                        side.w_full()
                            .h(gpui::relative(0.25))
                            .max_h(px(260.))
                            .border_t_1()
                            .border_color(border)
                    } else {
                        side.w(self.herdr.swarm.side_width)
                            .max_w_1_2()
                            .border_l_1()
                            .border_color(border)
                    }
                })
                .children(header)
                .children(side_actions.map(|actions| {
                    div()
                        .id("branch-actions")
                        .debug_selector(|| "branch-actions".into())
                        .px_3()
                        .py_2()
                        .when(leader.is_some(), |this| {
                            let title = self.branch(plan, branch, cx).map(|branch| {
                                Label::new(branch.title.clone())
                                    .weight(gpui::FontWeight::SEMIBOLD)
                                    .truncate()
                            });
                            let this = this.children(title);
                            // The manager keeps room to be talked to.
                            this.flex_none()
                                .max_h_1_2()
                                .border_b_1()
                                .border_color(border)
                        })
                        .when(leader.is_none(), |this| this.size_full())
                        .overflow_y_scroll()
                        .child(actions)
                }))
                .children(leader.map(|leader| {
                    div()
                        .debug_selector(|| "branch-manager".into())
                        .flex_1()
                        .min_h_0()
                        .child(leader)
                }))
                .when(!leader_only && !stacked, |this| {
                    this.child(resize_edge("branch-side-edge", cx).on_drag(
                        DraggedSide,
                        |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.new(|_| DraggedSide)
                        },
                    ))
                })
        });
        let content = h_flex()
            .relative()
            .size_full()
            .when(stacked, |this| this.flex_col())
            .when_some(width, |this, width| {
                this.child(
                    gpui::canvas(
                        move |bounds, window, _| {
                            let before = width.replace(bounds.size.width);
                            if (before < together) != (bounds.size.width < together) {
                                window.request_animation_frame();
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .when(!leader_only, |this| {
                this.child(div().flex_1().min_w_0().min_h_0().size_full().child(main))
            })
            .children(side)
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedSide>, _, cx| {
                    let width = event.bounds.right() - event.event.position.x;
                    let widest = (event.bounds.size.width / 2.).max(MIN_SIDE_WIDTH);
                    this.herdr.swarm.side_width = width.clamp(MIN_SIDE_WIDTH, widest);
                    this.serialize(cx);
                    cx.notify();
                }),
            );
        Self::with_tile_actions(content, cx).into_any_element()
    }

    pub(super) fn branch_manager_expanded(&self, page: &Page) -> bool {
        let Page::Branch(plan, branch) = page else {
            return false;
        };
        self.herdr
            .project
            .as_ref()
            .and_then(|project| project.branch_panels.0.get(&(*plan, branch.clone())))
            .is_some_and(|panel| panel.leader_expanded)
    }

    pub(super) fn restore_branch_tiles(&mut self, page: &Page) {
        if let Page::Branch(plan, branch) = page
            && let Some(project) = &mut self.herdr.project
            && let Some(panel) = project.branch_panels.0.get_mut(&(*plan, branch.clone()))
        {
            panel.leader_expanded = false;
        }
    }

    fn render_leader_header(
        &self,
        plan: PlanId,
        branch: &BranchId,
        terminal_id: TerminalId,
        has_tiles: bool,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let project = self.herdr.project_state(cx)?;
        let manager = project.branch_manager(plan, branch)?;
        let record = self.branch(plan, branch, cx)?;
        let choice = record.manager.as_ref().map(|manager| &manager.choice);
        let (icon, runs_on) = tile::agent_program(project, manager, choice);
        let git_branch = record
            .place
            .as_ref()
            .map(|place| SharedString::from(place.git_branch.clone()));
        let key = (plan, branch.clone());
        let panel = self.herdr.project.as_ref()?.branch_panels.0.get(&key)?;
        let expanded = panel.leader_expanded;
        let narrow = !expanded
            && has_tiles
            && self.herdr.swarm.side_width.min(self.swarm_width(cx) / 2.) < px(355.);
        let colors = cx.theme().colors();
        Some(
            v_flex()
                .id("branch-manager-header")
                .debug_selector(|| "branch-manager-header".into())
                .flex_none()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(colors.border)
                .bg(if self.active_terminal_id() == Some(terminal_id) {
                    colors.tab_active_background
                } else {
                    colors.tab_bar_background
                })
                .tooltip(Tooltip::text(manager.name.clone()))
                .child(
                    h_flex()
                        .w_full()
                        .min_h_8()
                        .gap_1p5()
                        .child(icon)
                        .child(
                            Label::new("Branch manager")
                                .size(LabelSize::Small)
                                .weight(gpui::FontWeight::SEMIBOLD),
                        )
                        .children(Self::requester_label(project, &manager.address, cx))
                        .child(tile::program_label(runs_on).flex_1())
                        .when(!narrow, |this| {
                            this.children(git_branch.clone().map(|branch| {
                                div()
                                    .max_w_1_2()
                                    .min_w_0()
                                    .child(tile::branch_label(branch))
                            }))
                        })
                        .when(has_tiles || panel.is_page, |this| {
                            this.child(
                                IconButton::new(
                                    "expand-branch-manager",
                                    if expanded {
                                        IconName::Minimize
                                    } else {
                                        IconName::Maximize
                                    },
                                )
                                .icon_size(IconSize::Small)
                                .tab_index(0_isize)
                                .tooltip(Tooltip::text(if expanded && panel.is_page {
                                    "Show branch result"
                                } else if expanded {
                                    "Show all agents"
                                } else {
                                    "Expand branch manager"
                                }))
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.activate_terminal(terminal_id, true, window, cx);
                                        if let Some(project) = &mut this.herdr.project
                                            && let Some(panel) =
                                                project.branch_panels.0.get_mut(&key)
                                        {
                                            panel.leader_expanded = !expanded;
                                        }
                                        this.track_changes(cx);
                                        cx.notify();
                                    },
                                )),
                            )
                        }),
                )
                .when(narrow, |this| {
                    this.children(
                        git_branch
                            .map(|branch| div().pl_5().w_full().child(tile::branch_label(branch))),
                    )
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate_terminal(terminal_id, true, window, cx);
                })),
        )
    }

    /// Shows what is new in the folder of a branch, or of a step in it.
    pub(super) fn review_changes(
        &self,
        folder: &Path,
        since: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((plan, branch)) = self
            .herdr
            .project_state(cx)
            .and_then(|project| branch_in(folder, project))
        else {
            let error = anyhow!("{} belongs to no open plan any more", folder.display());
            self.show_agent_error(error, cx);
            return;
        };
        let action = ReviewChanges {
            root: folder.to_path_buf(),
            since: Some(since.to_owned()),
            by: ReviewedBy::Branch { plan, branch },
        };
        window.dispatch_action(action.boxed_clone(), cx);
    }

    fn render_nobody_works(&self, plan: PlanId, branch: &BranchId, cx: &App) -> AnyElement {
        let why = self.herdr.project_state(cx).and_then(|project| {
            let plan = self.plan(plan, cx)?;
            let branch = self.branch(plan.id, branch, cx)?;
            Some(why_nobody_works(plan, branch, project))
        });
        v_flex()
            .size_full()
            .p_4()
            .items_center()
            .justify_center()
            .debug_selector(|| "nobody-works".into())
            .children(why.map(|why| {
                div()
                    .max_w(rems(24.))
                    .text_center()
                    .text_ui(cx)
                    .text_color(cx.theme().colors().text_muted)
                    .child(why)
            }))
            .into_any_element()
    }
}

/// Whose folder this is.
fn branch_in(folder: &Path, project: &ProjectState) -> Option<(PlanId, BranchId)> {
    let open_plans = project.plans.iter().filter(|plan| plan.state.is_open());
    open_plans
        .flat_map(|plan| plan.branches.iter().map(move |branch| (plan.id, branch)))
        .find(|(_, branch)| {
            let own = branch.place.as_ref().map(|place| &place.folder);
            let steps = branch.steps.iter().filter_map(|step| step.folder.as_ref());
            own.into_iter().chain(steps).any(|it| it == folder)
        })
        .map(|(plan, branch)| (plan, branch.id.clone()))
}

fn why_nobody_works(plan: &Plan, branch: &Branch, project: &ProjectState) -> String {
    use agent_hub_client::{BranchState, PlanState};

    if plan.state == PlanState::Proposed {
        return "Nobody works here yet. The plan waits for your approval.".into();
    }
    match &branch.state {
        BranchState::Waiting => {
            let awaited = plan.branches.iter().filter(|other| {
                let is_free = other.state.can_be_built_on() || other.state.is_over();
                branch.after.contains(&other.id) && !is_free
            });
            let awaited = notices::names(awaited.map(|branch| branch.title.as_str()));
            match awaited.is_empty() {
                true => "Nobody works here yet. The branch is about to start.".into(),
                false => format!("Nobody works here yet. The branch starts after {awaited}."),
            }
        }
        BranchState::Working => match project.branch_manager(plan.id, &branch.id) {
            Some(manager) if branch.steps.is_empty() => {
                format!("Nobody works here yet. {} plans the steps.", manager.name)
            }
            _ => "Nobody works here right now.".into(),
        },
        BranchState::Ready { .. } => match agent_hub_store::merging_in_words(branch) {
            Some(merging) => format!("Everything is done. {merging}."),
            None if branch.only_looks() => {
                "Everything is done. Nothing was changed, so there is nothing to merge.".into()
            }
            None => "Everything is done. You can look at it and merge it.".into(),
        },
        BranchState::Failed { .. } => "Nobody works here. The branch failed.".into(),
        BranchState::Merged { .. } => "The branch is merged.".into(),
        BranchState::Finished { .. } | BranchState::Dropped => "The branch is closed.".into(),
    }
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{
        Agent, AgentChoice, BranchState, PlanState, Seat, Step, StepDraft, StepId, StepKind,
    };
    use gpui::TestAppContext;

    use super::{super::test_project::*, *};

    #[test]
    fn an_empty_branch_says_why() {
        let mut project = project_with_branches(&["api", "docs"]);
        let why = |project: &ProjectState, index: usize| {
            let plan = &project.plans[0];
            why_nobody_works(plan, &plan.branches[index], project)
        };
        assert!(why(&project, 0).contains("waits for your approval"));
        project.plans[0].state = PlanState::Running;
        project.plans[0].branches[0].state = BranchState::Working;
        project.plans[0].branches[1].after = vec![BranchId("api".into())];
        assert!(why(&project, 1).contains("starts after api"));
        project.plans[0].branches[0].state = BranchState::ready("");
        assert!(why(&project, 0).contains("nothing to merge"));
        let writes = StepDraft {
            id: StepId("write".into()),
            title: String::new(),
            task: String::new(),
            advice: None,
            who: AgentChoice::saved("developer"),
            kind: StepKind::Write { check: None },
            after: Vec::new(),
        };
        project.plans[0].branches[0].steps = vec![Step::new(writes)];
        assert!(why(&project, 0).contains("merge it"));
        assert!(why(&project, 1).contains("about to start"));
    }

    /// A branch on which nobody works any more shows what came of it.
    #[gpui::test]
    async fn a_finished_branch_fills_the_page_with_its_result(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let mut state = project_with_branches(&["api"]);
        let page = Page::Branch(state.plans[0].id, BranchId("api".into()));
        // Somebody's program, so it is known what runs.
        state.agents = vec![test.run_agent("t1", &mut cx)];
        test.set(state.clone(), &mut cx);
        test.show(page.clone(), &mut cx);
        assert!(cx.debug_bounds("nobody-works").is_some());
        // There is nothing to decide here before the plan is approved.
        assert!(cx.debug_bounds("branch-actions").is_none());

        state.plans[0].state = PlanState::Running;
        test.set(state.clone(), &mut cx);
        test.show(page.clone(), &mut cx);
        assert!(cx.debug_bounds("branch-actions").is_some());
        assert!(cx.debug_bounds("finished-branch").is_none());

        state.plans[0].branches[0].state = BranchState::Merged {
            into: None,
            summary: "Added".into(),
            commit: None,
        };
        test.set(state, &mut cx);
        test.show(page, &mut cx);
        assert!(cx.debug_bounds("finished-branch").is_some());
        assert!(cx.debug_bounds("changed-files").is_some());
        assert!(cx.debug_bounds("nobody-works").is_none());
    }

    #[gpui::test]
    async fn a_result_keeps_review_actions_visible_while_inspecting_steps(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        cx.simulate_resize(gpui::size(px(760.), px(740.)));
        let mut state = project_with_branches(&["api"]);
        let [plan] = state.plans.as_mut_slice() else {
            panic!("expected one plan")
        };
        plan.state = PlanState::Running;
        let [branch] = plan.branches.as_mut_slice() else {
            panic!("expected one branch")
        };
        let page = Page::Branch(plan.id, branch.id.clone());
        state.agents.push(Agent {
            seat: Some(Seat::BranchManager {
                plan: plan.id,
                branch: branch.id.clone(),
            }),
            ..test.run_agent("lead", &mut cx)
        });
        branch.state = BranchState::ready("Updated the API.");
        let mut step = Step::new(StepDraft {
            id: StepId("write".into()),
            title: "Update the API".into(),
            task: "Keep existing callers working.".into(),
            advice: None,
            who: AgentChoice::saved("developer"),
            kind: StepKind::Write { check: None },
            after: Vec::new(),
        });
        for index in 1..=8 {
            let mut earlier = Step::new(StepDraft {
                id: StepId(format!("inspect-{index}")),
                title: format!("Inspect caller {index}"),
                kind: StepKind::Read,
                ..step.draft.clone()
            });
            earlier.state = agent_hub_client::StepState::done("Checked.");
            branch.steps.push(earlier);
        }
        step.sent_comments
            .push("Keep the public names stable.".into());
        step.state =
            agent_hub_client::StepState::done("Kept existing callers working.\n\n".repeat(64));
        step.attempts.push(agent_hub_client::Attempt {
            commit: Some("abcd1234".into()),
            ..Default::default()
        });
        branch.steps.push(step);
        test.set(state, &mut cx);
        let workspace = test
            .panel
            .read_with(&cx, |panel, _| panel.workspace.clone());
        assert!(
            workspace
                .update_in(&mut cx, |workspace, window, cx| {
                    intendo_modes::set_mode(workspace, intendo_modes::Mode::Ai, window, cx)
                })
                .is_ok()
        );
        cx.run_until_parked();
        test.show(page, &mut cx);
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        let click = |selector, cx: &mut gpui::VisualTestContext| {
            let Some(bounds) = cx.debug_bounds(selector) else {
                panic!("missing {selector}")
            };
            cx.simulate_click(bounds.center(), gpui::Modifiers::none());
            cx.run_until_parked();
        };
        let footer = cx.debug_bounds("branch-review-actions");
        let manager = cx.debug_bounds("branch-manager-header");
        assert!(
            footer
                .zip(manager)
                .is_some_and(|(footer, manager)| footer.bottom() <= manager.top()),
            "review actions {footer:?} should fit above the manager {manager:?}"
        );
        assert!(cx.debug_bounds("step-changes").is_none());
        assert!(cx.debug_bounds("discard-branch").is_none());
        let original = cx.debug_bounds("result-step-write");
        click("result-step-write", &mut cx);
        let report = cx.debug_bounds("branch-report-body");
        let changes = cx.debug_bounds("step-changes");
        let expanded = cx.debug_bounds("result-step-write");
        assert!(
            changes.zip(report).is_some_and(|(changes, body)| {
                changes.top() >= body.top() && changes.bottom() + px(48.) <= body.bottom()
            }),
            "the commit and start of the answer should be visible: {changes:?} in {report:?}"
        );
        assert!(
            expanded
                .zip(original)
                .is_some_and(|(row, before)| row.top() < before.top()),
            "the expanded row should scroll up: {original:?} to {expanded:?} in {report:?}, commit {changes:?}"
        );
        assert_eq!(cx.debug_bounds("branch-review-actions"), footer);
        click("result-step-write", &mut cx);
        assert!(cx.debug_bounds("step-changes").is_none());
        click("more-actions", &mut cx);
        click("discard-branch", &mut cx);
        assert!(cx.debug_bounds("confirm").is_some());
    }

    /// Whoever works in a branch is on its page and nowhere else.
    #[gpui::test]
    async fn whoever_works_in_a_branch_is_on_its_page_and_nowhere_else(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        cx.update(|_, cx| TerminalThreadMetadataStore::init_global(cx));
        let mut state = project_with_branches(&["api", "docs"]);
        state.plans[0].state = PlanState::Running;
        let plan = state.plans[0].id;
        let api = BranchId("api".into());
        let employee = |agent: Agent, step: &str| Agent {
            seat: Some(Seat::Employee {
                plan,
                branch: api.clone(),
                step: StepId(step.into()),
            }),
            ..agent
        };
        let own = test.run_agent("t1", &mut cx);
        let leader = Agent {
            seat: Some(Seat::BranchManager {
                plan,
                branch: api.clone(),
            }),
            ..test.run_agent("t2", &mut cx)
        };
        let tests = employee(test.run_agent("t3", &mut cx), "tests");
        state.agents = vec![own, leader];
        test.set(state.clone(), &mut cx);
        let page = Page::Branch(plan, api.clone());
        test.show(page.clone(), &mut cx);
        assert!(cx.debug_bounds("branch-manager").is_some());
        assert!(cx.debug_bounds("nobody-works").is_none());
        state.agents.push(tests);
        test.set(state.clone(), &mut cx);
        let [own, leader, tests] = ["t1", "t2", "t3"].map(|address| test.terminal(address, &cx));
        assert_eq!(test.tiles(&page, &cx), [tests]);
        assert!(cx.debug_bounds("branch-manager").is_some());
        assert!(cx.debug_bounds("branch-manager-header").is_some());
        test.show(Page::Own, &mut cx);
        assert_eq!(test.tiles(&Page::Own, &cx), [own]);

        // Another one starts and the first one ends, wherever the user is meanwhile.
        test.show(page.clone(), &mut cx);
        let code = employee(test.run_agent("t4", &mut cx), "code");
        state.agents.push(code);
        test.set(state.clone(), &mut cx);
        let code = test.terminal("t4", &cx);
        assert_eq!(test.tiles(&page, &cx), [tests, code]);
        state.agents.retain(|agent| agent.address != "t3");
        test.set(state, &mut cx);
        assert_eq!(test.tiles(&page, &cx), [code]);

        // From anywhere, everybody is found where they belong.
        for (address, terminal_id) in [("t2", leader), ("t1", own), ("t4", code)] {
            test.panel.update_in(&mut cx, |panel, window, cx| {
                panel.show_agent(address, window, cx);
                assert_eq!(panel.active_terminal_id(), Some(terminal_id), "{address}");
            });
        }
        assert_eq!(test.place(&cx), Place::Page(page));

        // Only the user's own agent is one of their terminals.
        cx.run_until_parked();
        cx.update(|_, cx| {
            let store = TerminalThreadMetadataStore::global(cx).read(cx);
            assert!(store.entry(own).is_some());
            for terminal_id in [leader, tests, code] {
                assert!(store.entry(terminal_id).is_none());
            }
        });
    }
}
