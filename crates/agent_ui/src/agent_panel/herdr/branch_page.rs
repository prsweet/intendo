//! The page of a branch: its employees side by side, and on the right what the user
//! can do with the branch, above whoever leads it.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use agent_hub_client::{Branch, Plan};
use agent_hub_store::branch_terminals;
use agent_picker::AgentOptions;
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
        self.fill_page(plan, &branch, !shown.is_empty(), cx);

        let tiles = self.herdr.swarm.tiles_mut(Page::Branch(plan, branch));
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
        if is_page {
            panel.files.update(cx, |files, cx| files.read(&branch, cx));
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
        let actions = panel.map(|panel| panel.actions.clone());
        let finished = self.branch(plan, branch, cx).filter(|it| {
            let project = self.herdr.project_state(cx);
            let has_employees =
                project.is_some_and(|it| it.employees(plan, branch).next().is_some());
            is_finished(it, has_employees || has_tiles)
        });
        let has_screen = finished.is_some_and(|branch| !branch.screens.is_empty());
        let width = panel
            .filter(|_| has_screen)
            .map(|panel| panel.width.clone());
        // GPUI has no container queries. The previous frame's width tells us if the terminal and a readable picture fit side by side.
        let together = px(890.);
        let stacked = width.as_ref().is_some_and(|width| width.get() < together);
        let finished_title = finished.map(|it| SharedString::from(it.title.clone()));
        let leader_terminal = self.branch_manager_terminal(&page, cx);
        let mut header =
            leader_terminal.and_then(|id| self.render_leader_header(plan, branch, id, cx));
        let mut leader = leader_terminal.map(|terminal_id| self.render_terminal(terminal_id, cx));
        let border = cx.theme().colors().border;
        let (main, side_actions) = match finished_title {
            Some(title) => {
                let result = v_flex()
                    .id("finished-branch")
                    .debug_selector(|| "finished-branch".into())
                    .size_full()
                    .p_6()
                    .items_center()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(if has_screen { rems(42.) } else { rems(35.) })
                            .gap_3()
                            .child(Headline::new(title).size(HeadlineSize::Medium))
                            .children(actions)
                            .when(stacked && leader.is_some(), |this| {
                                this.child(
                                    v_flex()
                                        .h(px(340.))
                                        .flex_none()
                                        .w_full()
                                        .children(header.take())
                                        .child(div().flex_1().min_h_0().children(leader.take())),
                                )
                            }),
                    );
                (result.into_any_element(), None)
            }
            None => (employees, Some(actions)),
        };
        // A finished branch has a side only for its manager.
        let side = (side_actions.is_some() || leader.is_some()).then(|| {
            v_flex()
                .relative()
                .flex_none()
                .h_full()
                .w(self.herdr.swarm.side_width)
                .max_w_1_2()
                .border_l_1()
                .border_color(border)
                .children(header)
                .children(side_actions.map(|actions| {
                    div()
                        .id("branch-actions")
                        .px_3()
                        .py_2()
                        .when(leader.is_some(), |this| {
                            // The manager keeps room to be talked to.
                            this.flex_none()
                                .max_h_1_2()
                                .border_b_1()
                                .border_color(border)
                        })
                        .when(leader.is_none(), |this| this.size_full())
                        .overflow_y_scroll()
                        .children(actions)
                }))
                .children(leader.map(|leader| {
                    div()
                        .debug_selector(|| "branch-manager".into())
                        .flex_1()
                        .min_h_0()
                        .child(leader)
                }))
                .child(
                    resize_edge("branch-side-edge", cx).on_drag(DraggedSide, |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.new(|_| DraggedSide)
                    }),
                )
        });
        let content = h_flex()
            .relative()
            .size_full()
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
            .child(div().flex_1().min_w_0().h_full().child(main))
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

    /// Who leads the branch and what that runs on, like the header of a tile.
    fn render_leader_header(
        &self,
        plan: PlanId,
        branch: &BranchId,
        terminal_id: TerminalId,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let project = self.herdr.project_state(cx)?;
        let name = SharedString::from(project.branch_manager(plan, branch)?.name.clone());
        let mut plans = project.plans.iter();
        let record = plans.find(|it| it.id == plan).and_then(|plan| {
            let mut branches = plan.branches.iter();
            branches.find(|it| it.id == *branch)?.manager.as_ref()
        });
        let runs_on = record.map(|manager| AgentOptions::of(project).runs_on(&manager.choice));
        let is_active = self.active_terminal_id() == Some(terminal_id);
        let colors = cx.theme().colors();
        Some(
            h_flex()
                .id("branch-manager-header")
                .debug_selector(|| "branch-manager-header".into())
                .flex_none()
                .h(Tab::container_height(cx))
                .px_2()
                .gap_1p5()
                .border_b_1()
                .border_color(colors.border)
                .bg(if is_active {
                    colors.tab_active_background
                } else {
                    colors.tab_bar_background
                })
                .child(Label::new(name).size(LabelSize::Small).color(if is_active {
                    Color::Default
                } else {
                    Color::Muted
                }))
                .children(runs_on.map(|runs_on| {
                    div().min_w_0().child(
                        Label::new(runs_on)
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .truncate(),
                    )
                }))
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
        state.plans[0].state = PlanState::Running;
        let page = Page::Branch(state.plans[0].id, BranchId("api".into()));
        // Somebody's program, so it is known what runs.
        state.agents = vec![test.run_agent("t1", &mut cx)];
        test.set(state.clone(), &mut cx);
        test.show(page.clone(), &mut cx);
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
        state.agents = vec![own, leader, tests];
        test.set(state.clone(), &mut cx);

        let page = Page::Branch(plan, api.clone());
        test.show(page.clone(), &mut cx);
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
