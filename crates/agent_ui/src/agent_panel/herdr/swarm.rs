//! The pages of Swarm: one for each branch of the open plans, and the user's own
//! agents. Which agent belongs where is decided here and nowhere else.

use agent_hub_client::{BranchId, PlanId, ProjectState, Seat, Standing};
use gpui::Stateful;
use plan_view::{StandingIcon, standing_label};

use super::{tiles::SavedTiles, tiles::Tiles, *};

const SIDE_WIDTH: f32 = 360.;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(super) enum Page {
    Branch(PlanId, BranchId),
    Own,
}

/// Where an agent is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Manager,
    Page(Page),
}

pub(in crate::agent_panel) struct Swarm {
    /// The page last shown.
    page: Option<Page>,
    tabs: gpui::ScrollHandle,
    reveal_tab: std::cell::Cell<bool>,
    tiles: HashMap<Page, Tiles>,
    /// Whether the user's own agents that ran before were given their tiles. From
    /// then on the user decides which are there.
    own_is_filled: bool,
    /// Of the panel beside the employees of a branch.
    pub(super) side_width: Pixels,
    /// How much of the window the chart has beside the project manager, once the user
    /// dragged it.
    pub(super) chart_share: Option<f32>,
    pub(super) bottom_share: Option<f32>,
    pub(super) manager_below: bool,
    pub(super) manager_unpinned: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct SavedSwarm {
    page: Option<Page>,
    pages: Vec<(Page, SavedTiles)>,
    own_is_filled: bool,
    side_width: Option<f32>,
    #[serde(default)]
    chart_share: Option<f32>,
    #[serde(default)]
    bottom_share: Option<f32>,
    #[serde(default)]
    manager_below: bool,
    #[serde(default)]
    manager_unpinned: bool,
}

impl Default for Swarm {
    fn default() -> Self {
        Self::restore(SavedSwarm::default())
    }
}

struct BranchTab {
    plan: PlanId,
    branch: BranchId,
    title: SharedString,
    standing: Standing,
}

fn branch_tabs(project: &ProjectState) -> Vec<BranchTab> {
    let open_plans = project.plans.iter().filter(|plan| plan.state.is_open());
    open_plans
        .flat_map(|plan| {
            plan.branches.iter().map(|branch| BranchTab {
                plan: plan.id,
                branch: branch.id.clone(),
                title: branch.title.clone().into(),
                standing: branch.standing(plan.id, &project.agents),
            })
        })
        .collect()
}

/// The branches of the open plans, and the user's own agents last.
pub(super) fn pages(project: &ProjectState) -> Vec<Page> {
    let open_plans = project.plans.iter().filter(|plan| plan.state.is_open());
    open_plans
        .flat_map(|plan| {
            let branches = plan.branches.iter();
            branches.map(|branch| Page::Branch(plan.id, branch.id.clone()))
        })
        .chain([Page::Own])
        .collect()
}

pub(super) fn place_of(address: &str, project: &ProjectState) -> Place {
    let seat = project.agent(address).and_then(|agent| agent.seat.as_ref());
    match seat {
        Some(Seat::ProjectManager) => Place::Manager,
        Some(Seat::BranchManager { plan, branch } | Seat::Employee { plan, branch, .. }) => {
            page_of(*plan, branch.clone(), project)
        }
        None => Place::Page(Page::Own),
    }
}

/// The plan of a branch may be over while somebody still sits in it.
pub(super) fn page_of(plan: PlanId, branch: BranchId, project: &ProjectState) -> Place {
    let page = Page::Branch(plan, branch);
    Place::Page(if pages(project).contains(&page) {
        page
    } else {
        Page::Own
    })
}

impl Swarm {
    pub(super) fn restore(saved: SavedSwarm) -> Self {
        let tiles = saved.pages.iter();
        Self {
            page: saved.page,
            tabs: gpui::ScrollHandle::new(),
            reveal_tab: std::cell::Cell::new(true),
            tiles: tiles
                .map(|(page, tiles)| (page.clone(), Tiles::restore(tiles)))
                .collect(),
            own_is_filled: saved.own_is_filled,
            side_width: px(saved.side_width.unwrap_or(SIDE_WIDTH)),
            chart_share: saved.chart_share,
            bottom_share: saved.bottom_share,
            manager_below: saved.manager_below,
            manager_unpinned: saved.manager_unpinned,
        }
    }

    pub(super) fn to_save(&self) -> SavedSwarm {
        let tiles = self.tiles.iter().filter(|(_, tiles)| !tiles.is_empty());
        SavedSwarm {
            page: self.page.clone(),
            pages: tiles
                .map(|(page, tiles)| (page.clone(), tiles.to_save()))
                .collect(),
            own_is_filled: self.own_is_filled,
            side_width: Some(self.side_width.into()),
            chart_share: self.chart_share,
            bottom_share: self.bottom_share,
            manager_below: self.manager_below,
            manager_unpinned: self.manager_unpinned,
        }
    }

    /// `project` is `None` until it is known which pages there are.
    pub(super) fn shown_page(&self, project: Option<&ProjectState>) -> Page {
        let Some(project) = project else {
            return self.page.clone().unwrap_or(Page::Own);
        };
        let pages = pages(project);
        let chosen = self.page.as_ref().filter(|page| pages.contains(page));
        chosen.or(pages.first()).cloned().unwrap_or(Page::Own)
    }

    pub(super) fn choose(&mut self, page: Page) {
        self.reveal_tab.set(true);
        self.page = Some(page);
    }

    pub(super) fn tiles(&self, page: &Page) -> Option<&Tiles> {
        self.tiles.get(page)
    }

    pub(super) fn tiles_mut(&mut self, page: Page) -> &mut Tiles {
        self.tiles.entry(page).or_default()
    }

    /// Takes a terminal off every page. Returns the one to focus next.
    pub(in crate::agent_panel) fn remove(&mut self, terminal_id: TerminalId) -> Option<TerminalId> {
        let mut next = None;
        for tiles in self.tiles.values_mut() {
            next = next.or(tiles.remove(terminal_id));
        }
        next
    }

    /// Whether the user's own agents still have to be given their tiles. Asked
    /// once.
    pub(super) fn begin_filling_own(&mut self) -> bool {
        !std::mem::replace(&mut self.own_is_filled, true)
    }

    /// Forgets the layout of branches whose plan is over.
    /// Says whether the page last shown is among them.
    pub(super) fn forget_closed(&mut self, project: &ProjectState) -> bool {
        let pages = pages(project);
        self.tiles.retain(|page, _| pages.contains(page));
        self.page.take_if(|page| !pages.contains(page)).is_some()
    }
}

impl AgentPanel {
    /// The user decides who is here, except that those from before come by
    /// themselves the first time, and that nobody of a plan is.
    pub(super) fn open_own_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.own_tiles();
        let project = self.herdr.project_state(cx).filter(|it| it.connected);
        if let Some(project) = project {
            let own = project.own_agents().map(|agent| agent.address.clone());
            let own = own.collect::<Vec<_>>();
            if self.herdr.swarm.begin_filling_own() {
                for address in own {
                    if let Some(terminal_id) = self.open_agent(&address, window, cx) {
                        self.page_tiles_mut(Page::Own, window, cx)
                            .add(terminal_id, window);
                    }
                }
            }
        }
        for terminal_id in self.own_tiles() {
            let is_here = self.terminals.contains_key(&terminal_id)
                && !self.is_ended_plan_agent(terminal_id, cx);
            let address = self.agent_address(terminal_id, cx);
            let belongs_here = self.place_of_terminal(terminal_id, cx) == Place::Page(Page::Own);
            match address {
                Some(address) if belongs_here => {
                    self.open_agent(&address, window, cx);
                }
                // Not an agent of Herdr's, or one that is just being started.
                None if is_here => {}
                // It is on another page now, or its program ended while nobody
                // looked. That one must not come back as an empty shell.
                Some(_) | None => {
                    self.herdr.swarm.tiles_mut(Page::Own).remove(terminal_id);
                }
            }
        }
        if self.own_tiles() != before {
            if self.own_tiles().is_empty()
                && before
                    .iter()
                    .any(|before| self.is_ended_plan_agent(*before, cx))
            {
                // What came of it is told to the project manager.
                self.set_place(Place::Manager);
                self.open_manager(window, cx);
            }
            self.serialize(cx);
            cx.notify();
        }
    }

    fn own_tiles(&self) -> Vec<TerminalId> {
        let tiles = self.herdr.swarm.tiles(&Page::Own);
        tiles.map(Tiles::terminal_ids).unwrap_or_default()
    }

    pub(super) fn render_own_agents(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.own_tiles().is_empty() {
            return self.render_no_own_agents(cx);
        }
        let tiles = div().size_full().child(self.render_tiles(&Page::Own, cx));
        let tiles = Self::with_tile_actions(tiles, cx);
        Self::with_own_tile_actions(tiles, cx).into_any_element()
    }

    fn render_no_own_agents(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.herdr.project_state(cx).is_none() {
            return self.render_waking(cx).into_any_element();
        }
        let focus_handle = self.focus_handle(cx);
        v_flex()
            .debug_selector(|| "no-own-agents".into())
            .size_full()
            .p_4()
            .items_center()
            .justify_center()
            .gap_4()
            .child(
                v_flex()
                    .max_w(rems(28.))
                    .items_center()
                    .gap_1()
                    .child(Headline::new("None of your agents is open").size(HeadlineSize::Medium))
                    .child(
                        div()
                            .text_center()
                            .text_ui(cx)
                            .text_color(cx.theme().colors().text_muted)
                            .child(
                                "Those that you start yourself are here, side by side. \
                                 One that you hid is in the sidebar.",
                            ),
                    ),
            )
            .child(
                Button::new("start-agent", "Start an agent")
                    .tab_index(0_isize)
                    .style(ButtonStyle::Filled)
                    .size(ButtonSize::Medium)
                    .key_binding(KeyBinding::for_action_in(&StartAgent, &focus_handle, cx))
                    .on_click(|_, window, cx| {
                        window.dispatch_action(StartAgent.boxed_clone(), cx);
                    }),
            )
            .into_any_element()
    }

    /// The tabs beside the switch. The user's own agents are always in sight,
    /// however many branches there are.
    pub(super) fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let project = self.herdr.project_state(cx);
        let shown = self.herdr.swarm.shown_page(project);
        let branches = project.map(branch_tabs).unwrap_or_default();
        let swarm = &self.herdr.swarm;
        if swarm.reveal_tab.replace(false)
            && let Page::Branch(plan, branch) = &shown
            && let Some(index) = branches
                .iter()
                .position(|tab| tab.plan == *plan && tab.branch == *branch)
        {
            swarm.tabs.scroll_to_item(index);
        }
        let branches = branches
            .into_iter()
            .map(|tab| self.render_branch_tab(tab, &shown, cx))
            .collect::<Vec<_>>();
        let own = self
            .render_tab("your-agents".into(), Page::Own, &shown, cx)
            .child(Label::new("Your agents").size(LabelSize::Small));
        h_flex()
            .min_w_0()
            .flex_1()
            .gap_1()
            .child(
                h_flex()
                    .id("branch-tabs")
                    .min_w_0()
                    .gap_1()
                    .overflow_x_scroll()
                    .track_scroll(&swarm.tabs)
                    .children(branches),
            )
            .child(own)
    }

    fn render_branch_tab(
        &self,
        tab: BranchTab,
        shown: &Page,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let BranchTab {
            plan,
            branch,
            title,
            standing,
        } = tab;
        let id = format!("branch-tab-{plan}-{branch}");
        self.render_tab(id.into(), Page::Branch(plan, branch), shown, cx)
            .child(StandingIcon::new(standing).size(IconSize::XSmall))
            .child(Label::new(title.clone()).size(LabelSize::Small).truncate())
            .tooltip(Tooltip::text(format!(
                "{title}: {}",
                standing_label(standing)
            )))
    }

    fn render_tab(
        &self,
        id: SharedString,
        page: Page,
        shown: &Page,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let colors = cx.theme().colors();
        let selector = id.to_string();
        h_flex()
            .id(id)
            .debug_selector(move || selector)
            .flex_none()
            .h_6()
            .max_w_48()
            .px_2()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(gpui::transparent_black())
            .focus_visible(|tab| tab.border_color(colors.border_focused))
            .map(|tab| {
                if page == *shown {
                    tab.bg(colors.element_selected)
                } else {
                    tab.hover(|tab| tab.bg(colors.element_hover))
                }
            })
            .tab_index(0_isize)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.show_page(page.clone(), window, cx);
            }))
    }
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{Agent, OpenTryOut, PlanState, StepId};
    use gpui::TestAppContext;

    use super::{super::test_project::*, *};

    #[test]
    fn everybody_has_one_place() {
        let mut project = project_with_branches(&["api", "docs"]);
        let plan = project.plans[0].id;
        let api = BranchId("api".into());
        project.agents = vec![
            agent("t1", Some(Seat::ProjectManager)),
            agent(
                "t2",
                Some(Seat::BranchManager {
                    plan,
                    branch: api.clone(),
                }),
            ),
            agent(
                "t3",
                Some(Seat::Employee {
                    plan,
                    branch: api.clone(),
                    step: StepId("tests".into()),
                }),
            ),
            agent("t4", None),
        ];
        let branch = Place::Page(Page::Branch(plan, api));
        assert_eq!(place_of("t1", &project), Place::Manager);
        assert_eq!(place_of("t2", &project), branch);
        assert_eq!(place_of("t3", &project), branch);
        assert_eq!(place_of("t4", &project), Place::Page(Page::Own));
        assert_eq!(place_of("unknown", &project), Place::Page(Page::Own));

        project.plans[0].state = PlanState::Done;
        let own = Place::Page(Page::Own);
        assert_eq!(place_of("t3", &project), own, "the plan is over");
    }

    fn agent(address: &str, seat: Option<Seat>) -> Agent {
        Agent {
            address: address.into(),
            seat,
            ..Agent::default()
        }
    }

    #[test]
    fn the_page_stays_until_its_plan_is_over() {
        let mut project = project_with_branches(&["api", "docs"]);
        let plan = project.plans[0].id;
        let [api, docs] = ["api", "docs"].map(|id| Page::Branch(plan, BranchId(id.into())));
        assert_eq!(
            pages(&project),
            [api.clone(), docs.clone(), Page::Own],
            "the user's own agents come last"
        );

        let mut swarm = Swarm::default();
        assert_eq!(swarm.shown_page(None), Page::Own);
        assert_eq!(swarm.shown_page(Some(&project)), api);
        swarm.choose(docs.clone());
        let saved = serde_json::to_string(&swarm.to_save()).unwrap();
        let restored = Swarm::restore(serde_json::from_str(&saved).unwrap());
        assert_eq!(restored.shown_page(None), docs, "before the hub answered");
        assert_eq!(restored.shown_page(Some(&project)), docs);

        project.plans[0].state = PlanState::Cancelled;
        assert_eq!(restored.shown_page(Some(&project)), Page::Own);
    }

    #[gpui::test]
    async fn whoever_watched_a_plan_to_its_end_sees_how_it_ended(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let mut state = project_with_branches(&["api"]);
        test.set(state.clone(), &mut cx);
        let api = Page::Branch(state.plans[0].id, BranchId("api".into()));
        test.show(api.clone(), &mut cx);
        assert_eq!(test.place(&cx), Place::Page(api));

        state.plans[0].state = PlanState::Done;
        test.set(state.clone(), &mut cx);
        assert_eq!(test.place(&cx), Place::Manager);

        // Nobody is taken away from their own agents.
        state.plans[0].state = PlanState::Running;
        test.set(state.clone(), &mut cx);
        test.show(Page::Own, &mut cx);
        state.plans[0].state = PlanState::Done;
        test.set(state, &mut cx);
        assert_eq!(test.place(&cx), Place::Page(Page::Own));
    }

    /// Swarm shows what runs and never starts a terminal.
    #[gpui::test]
    async fn swarm_shows_what_runs_and_never_starts_a_terminal(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        test.set(project_with_branches(&[]), &mut cx);
        test.show(Page::Own, &mut cx);
        assert!(test.tiles(&Page::Own, &cx).is_empty());
        assert!(cx.debug_bounds("no-own-agents").is_some());
        test.panel.read_with(&cx, |panel, _| {
            assert!(panel.terminals.is_empty());
        });
    }

    /// First alone on the page, then beside an agent of the user's own.
    #[gpui::test]
    async fn a_runner_leaves_nothing_behind(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let mut state = project_with_branches(&[]);
        let mut manager = test.run_agent("t1", &mut cx);
        manager.seat = Some(Seat::ProjectManager);
        for (address, mine, then) in [
            ("t2", None, Place::Manager),
            ("t4", Some("t3"), Place::Page(Page::Own)),
        ] {
            let mine = mine.map(|mine| test.run_agent(mine, &mut cx));
            let mut runner = test.run_agent(address, &mut cx);
            runner.seat = Some(Seat::Employee {
                plan: PlanId(9),
                branch: BranchId("try-out".into()),
                step: StepId("runner".into()),
            });
            state.try_outs = vec![OpenTryOut {
                id: PlanId(9),
                claim: "It adds up".into(),
            }];
            state.agents = [manager.clone(), runner].into();
            state.agents.extend(mine.clone());
            test.set(state.clone(), &mut cx);
            for shown in mine
                .iter()
                .map(|mine| mine.address.as_str())
                .chain([address])
            {
                test.panel.update_in(&mut cx, |panel, window, cx| {
                    panel.show_agent(shown, window, cx);
                });
                cx.run_until_parked();
            }
            let runner = test.terminal(address, &cx);
            assert!(test.tiles(&Page::Own, &cx).contains(&runner));
            assert_eq!(test.place(&cx), Place::Page(Page::Own));

            test.end_agent(address, &mut cx);
            state.agents.retain(|agent| agent.address != address);
            state.try_outs.clear();
            test.set(state.clone(), &mut cx);
            assert_eq!(test.place(&cx), then);
            assert!(!test.tiles(&Page::Own, &cx).contains(&runner));
            test.panel.read_with(&cx, |panel, _| {
                assert!(!panel.terminals.contains_key(&runner));
                assert!(!panel.is_agent_tile(runner));
            });
        }
    }

    #[gpui::test]
    async fn own_agents_are_filled_in_once_and_ended_ones_do_not_return(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let mut state = project_with_branches(&[]);
        state.agents = vec![test.run_agent("t1", &mut cx)];
        test.set(state.clone(), &mut cx);
        test.show(Page::Own, &mut cx);
        let first = test.terminal("t1", &cx);
        assert_eq!(test.tiles(&Page::Own, &cx), [first], "it ran before");

        state.agents.push(test.run_agent("t2", &mut cx));
        test.set(state.clone(), &mut cx);
        assert_eq!(test.tiles(&Page::Own, &cx), [first], "the user decides now");

        // As after a launch: a page with somebody whose program is gone.
        let gone = TerminalId::new();
        test.panel.update_in(&mut cx, |panel, window, cx| {
            let tiles = panel.herdr.swarm.tiles_mut(Page::Own);
            tiles.add(gone, window);
            panel.show_what_runs(window, cx);
            assert!(!panel.terminals.contains_key(&gone));
        });
        assert_eq!(test.tiles(&Page::Own, &cx), [first]);
    }
}
