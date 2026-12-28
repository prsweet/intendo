//! INTENDO: AI mode. The project manager, the branches of the plans and the user's
//! own agents, each shown where it belongs. What there is to show is known by the
//! agents' hub; here it is only decided how it is shown.

mod attention;
mod branch_page;
mod branch_terminal;
mod finished;
mod folders;
mod form;
mod grid;
mod manager_view;
mod new_agent;
mod notices;
mod opening;
mod recap;
mod running;
mod saved;
mod start;
mod start_agent;
mod swarm;
#[cfg(test)]
mod test_project;
#[cfg(any(test, feature = "test-support"))]
mod test_support;
mod tile;
mod tiles;
mod waiting_list;

use agent_changes::ChangeTracker;
use agent_hub_client::{BranchId, PlanId, ProjectState};
use agent_hub_store::{AgentHubStore, Problem, ProjectAgents, ProjectAgentsEvent, given_name};
use gpui::{CursorStyle, Stateful};
use hc_terminal::HcTerminals;
use intendo_modes::Mode;
use plan_view::{PlanView, PlanViewEvent};
use terminal::terminal_settings::TerminalSettings;

use self::{
    branch_page::BranchPanels,
    grid::DIVIDER_HITBOX,
    manager_view::{ManagerView, NarrowMap},
    opening::{AgentTile, Opening},
    swarm::{Page, Place, SavedSwarm, Swarm, page_of, place_of},
};
use super::*;
use crate::{ShowManager, ShowSwarm};

pub use branch_terminal::run_in_branch;
pub use running::{edit_agent_labels, is_agent, running_agent_status, running_agent_title};
pub use tile::{
    BranchScreens, OpenBranchFiles, ReviewChanges, ReviewedBranch, ReviewedBy, ShowCommit,
    reviewed_branch, terminal_agent_status,
};

/// What of the agents the panel shows, so that the sidebar can mark its row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShownAgents {
    Manager,
    Branch(PlanId, BranchId),
    Own,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum View {
    #[default]
    Manager,
    Swarm,
}

pub(super) struct HerdrView {
    view: View,
    manager: ManagerView,
    pub(super) swarm: Swarm,
    attention: attention::Attention,
    waiting_list: waiting_list::WaitingList,
    changes: Entity<ChangeTracker>,
    /// The folder that is followed in git for each agent on screen.
    tracked: HashMap<TerminalId, PathBuf>,
    /// The agents, by address, that have no terminal here yet though they should.
    openings: HashMap<String, Opening>,
    /// The terminals that show an agent, as long as this window is open.
    agent_tiles: HashMap<TerminalId, AgentTile>,
    waking: Waking,
    project: Option<FollowedProject>,
    _subscriptions: Vec<Subscription>,
}

/// Nothing is known about a project until the program that knows it runs.
enum Waking {
    NotYet,
    Asked(#[expect(dead_code, reason = "stops with the panel")] Task<()>),
    Failed(SharedString),
}

/// The project that is open here, and what is shown of it.
struct FollowedProject {
    agents: Entity<ProjectAgents>,
    plan_view: Entity<PlanView>,
    branch_panels: BranchPanels,
    _subscriptions: [Subscription; 3],
}

/// What is on screen, as it is kept across launches.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SavedLayout {
    view: View,
    swarm: SavedSwarm,
    #[serde(default)]
    waiting_folded: bool,
}

/// Whether agents are command line programs here, which is what the panel then
/// offers. The built-in chat stays available.
pub fn agents_are_terminals(cx: &App) -> bool {
    HcTerminals::try_global(cx).is_some() && TerminalSettings::get_global(cx).persistent_agents
}

fn work_overview(cx: &App) -> bool {
    TerminalSettings::get_global(cx).agent_work_overview
}

pub(super) fn register_actions(workspace: &mut Workspace) {
    workspace
        .register_action(start_agent::StartAgentModal::open)
        .register_action(|workspace, _: &ShowManager, window, cx| {
            show_in_panel(workspace, AgentPanel::show_manager, window, cx);
        })
        .register_action(|workspace, _: &ShowSwarm, window, cx| {
            show_in_panel(workspace, AgentPanel::show_swarm, window, cx);
        });
}

fn show_in_panel(
    workspace: &mut Workspace,
    show: fn(&mut AgentPanel, &mut Window, &mut Context<AgentPanel>),
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(panel) = workspace
        .panel::<AgentPanel>(cx)
        .filter(|panel| panel.read(cx).offers_agents(cx))
    else {
        return;
    };
    workspace.focus_panel::<AgentPanel>(window, cx);
    panel.update(cx, |panel, cx| show(panel, window, cx));
}

/// What the user drags to make what is right of a line wider or narrower. It lies over
/// both sides of the line, as that is where the user aims.
fn resize_edge(id: &'static str, cx: &App) -> Stateful<Div> {
    let color = cx.theme().colors().border_focused;
    let line = div().w(px(1.)).h_full();
    div()
        .id(id)
        .debug_selector(|| id.into())
        .group(id)
        .absolute()
        .top_0()
        .bottom_0()
        .left(-DIVIDER_HITBOX / 2.)
        .w(DIVIDER_HITBOX)
        .flex()
        .justify_center()
        .cursor(CursorStyle::ResizeColumn)
        .occlude()
        .child(line.group_hover(id, |line| line.bg(color)))
}

impl HerdrView {
    pub(super) fn new(
        project: &Entity<Project>,
        window: &mut Window,
        cx: &mut Context<AgentPanel>,
    ) -> Self {
        let changes = cx.new(ChangeTracker::new);
        let mut subscriptions = vec![
            cx.observe(&changes, |this, _, cx| {
                this.tell_chart_of_changes(cx);
                cx.notify();
            }),
            cx.subscribe_in(project, window, |this, _, event, window, cx| match event {
                project::Event::WorktreeAdded(_)
                | project::Event::WorktreeRemoved(_)
                | project::Event::ActiveEntryChanged(_) => this.follow_project(window, cx),
                _ => {}
            }),
            cx.observe_global_in::<SettingsStore>(window, |this, window, cx| {
                this.follow_project(window, cx);
                cx.notify();
            }),
        ];
        if let Some(terminals) = HcTerminals::try_global(cx) {
            subscriptions.push(cx.observe_in(&terminals, window, |this, _, window, cx| {
                this.show_what_runs(window, cx);
                cx.notify();
            }));
        }
        Self {
            view: View::default(),
            manager: ManagerView::default(),
            swarm: Swarm::default(),
            attention: attention::Attention::default(),
            waiting_list: waiting_list::WaitingList::new(cx),
            changes,
            tracked: HashMap::default(),
            openings: HashMap::default(),
            agent_tiles: HashMap::default(),
            waking: Waking::NotYet,
            project: None,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn to_save(&self) -> SavedLayout {
        SavedLayout {
            view: self.view,
            swarm: self.swarm.to_save(),
            waiting_folded: self.waiting_list.folded,
        }
    }

    fn project_agents<'a>(&self, cx: &'a App) -> Option<&'a ProjectAgents> {
        Some(self.project.as_ref()?.agents.read(cx))
    }

    /// `None` while nothing is known.
    fn project_state<'a>(&self, cx: &'a App) -> Option<&'a ProjectState> {
        self.project_agents(cx)?.state()
    }
}

impl AgentPanel {
    pub fn requester_label(project: &ProjectState, address: &str, cx: &App) -> Option<Div> {
        let text = work_overview(cx)
            .then(|| agent_hub_store::working_for(project, address))
            .flatten()?;
        Some(
            div()
                .debug_selector(|| format!("requester-{address}"))
                .min_w_0()
                .max_w_1_2()
                .child(
                    Label::new(text)
                        .size(LabelSize::Small)
                        .color(Color::Muted)
                        .single_line()
                        .truncate(),
                ),
        )
    }

    pub fn offers_agents(&self, cx: &App) -> bool {
        // On a remote project the panel's terminals run over there, without Herdr.
        self.supports_terminal(cx) && self.project.read(cx).is_local() && agents_are_terminals(cx)
    }

    /// Shows the project manager, or how to start one.
    pub fn show_manager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to(Place::Manager, window, cx);
    }

    pub(super) fn refresh_manager_choices(&self, cx: &App) {
        if (self.herdr.view == View::Manager || self.shows_pinned_manager())
            && let Some(project) = &self.herdr.project
            && let Some(state) = project.agents.read(cx).state()
            && (state.project_manager().is_none() || self.herdr.manager.is_replacing)
            && let Some(store) = AgentHubStore::try_global(cx)
        {
            store.read(cx).refresh(&project.agents);
        }
    }

    /// Shows the page of a branch.
    pub fn show_branch(
        &mut self,
        plan: PlanId,
        branch: &BranchId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .plan(plan, cx)
            .is_some_and(|plan| plan.state == agent_hub_client::PlanState::Proposed)
        {
            self.show_manager(window, cx);
            self.reveal_plan(plan, cx);
            if let Some(project) = &self.herdr.project {
                project
                    .plan_view
                    .update(cx, |view, cx| view.show_branch_details(branch, window, cx));
            }
        } else {
            self.show_page(Page::Branch(plan, branch.clone()), window, cx);
        }
    }

    /// Shows the agent at this address where it belongs, whoever started it.
    pub fn show_agent(&mut self, address: &str, window: &mut Window, cx: &mut Context<Self>) {
        // One that could not be opened before may be tried again now.
        self.herdr.openings.remove(address);
        let Some(terminal_id) = self.open_agent(address, window, cx) else {
            self.show_agent_error(anyhow!("This agent is not running any more"), cx);
            return;
        };
        self.reveal_terminal(terminal_id, window, cx);
        self.go_to(self.place_of_terminal(terminal_id, cx), window, cx);
    }

    /// Whether Manager is what the switch is on, for the switch in the sidebar.
    pub fn shows_manager(&self) -> bool {
        self.herdr.view == View::Manager
    }

    /// `None` if it shows no agents, such as a chat.
    pub fn shown_agents(&self, cx: &App) -> Option<ShownAgents> {
        let is_chat = matches!(self.base_view, BaseView::AgentThread { .. });
        (self.offers_agents(cx) && !is_chat).then(|| match self.place(cx) {
            Place::Manager => ShownAgents::Manager,
            Place::Page(Page::Branch(plan, branch)) => ShownAgents::Branch(plan, branch),
            Place::Page(Page::Own) => ShownAgents::Own,
        })
    }

    pub fn show_own_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(Page::Own, window, cx);
    }

    fn show_swarm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.herdr.swarm.shown_page(self.herdr.project_state(cx));
        self.show_page(page, window, cx);
    }

    fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to(Place::Page(page), window, cx);
    }

    fn go_to(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if !self.offers_agents(cx) {
            return;
        }
        self.restore_manager_layout();
        self.set_place(place);
        self.refresh_manager_choices(cx);
        if matches!(self.base_view, BaseView::AgentThread { .. }) {
            self.set_base_view(BaseView::Uninitialized, false, window, cx);
        }
        // From here focus moves on to the agent that is shown, once it is there.
        self.focus_handle.focus(window, cx);
        self.show_what_runs(window, cx);
        if self.focus_handle.is_focused(window) && self.active_terminal_id().is_some() {
            self.activation_focus_handle(cx).focus(window, cx);
        }
        self.serialize(cx);
        cx.emit(AgentPanelEvent::ActiveViewChanged);
        cx.notify();
    }

    fn set_place(&mut self, place: Place) {
        self.herdr.manager.focused_in_swarm = false;
        match place {
            Place::Manager => self.herdr.view = View::Manager,
            Place::Page(page) => {
                self.herdr.view = View::Swarm;
                self.herdr.swarm.choose(page);
            }
        }
    }

    /// What the panel shows, unless that is a chat.
    fn place(&self, cx: &App) -> Place {
        if !self.offers_agents(cx) {
            // Terminals are then all there is, without anybody knowing about them.
            return Place::Page(Page::Own);
        }
        match self.herdr.view {
            View::Manager => Place::Manager,
            View::Swarm => {
                let project = self.herdr.project_state(cx);
                Place::Page(self.herdr.swarm.shown_page(project))
            }
        }
    }

    fn page(&self, cx: &App) -> Option<Page> {
        match self.place(cx) {
            Place::Manager => None,
            Place::Page(page) => Some(page),
        }
    }

    /// Makes sure that a terminal is where the user will look for it.
    pub(super) fn reveal_terminal(&mut self, terminal_id: TerminalId, window: &Window, cx: &App) {
        let place = self.place_of_terminal(terminal_id, cx);
        if place == Place::Manager && self.shows_pinned_manager() {
            self.herdr.manager.focused_in_swarm = true;
            return;
        }
        if let Place::Page(page) = &place {
            let leads = self.branch_manager_terminal(page, cx) == Some(terminal_id);
            if !leads {
                self.restore_branch_tiles(page);
            }
            let tiles = self.page_tiles_mut(page.clone(), window, cx);
            if !leads {
                tiles.reveal(terminal_id, window);
            }
            tiles.focus(terminal_id);
        }
        self.set_place(place);
    }

    fn place_of_terminal(&self, terminal_id: TerminalId, cx: &App) -> Place {
        let Some(project) = self.herdr.project_state(cx) else {
            return Place::Page(Page::Own);
        };
        if let Some((plan, branch)) = self.branch_of_user_terminal(terminal_id, cx) {
            return page_of(plan, branch, project);
        }
        match self.agent_address(terminal_id, cx) {
            Some(address) => place_of(&address, project),
            None => Place::Page(Page::Own),
        }
    }

    /// Whether there is no agent on screen that could be typed to.
    pub(super) fn is_waiting_for_an_agent(&self, cx: &App) -> bool {
        self.offers_agents(cx) && matches!(self.visible_surface(), VisibleSurface::Uninitialized)
    }

    pub(super) fn shows_toolbar(&self, cx: &App) -> bool {
        match self.visible_surface() {
            VisibleSurface::Terminal(_) => false,
            VisibleSurface::Uninitialized => !self.offers_agents(cx),
            VisibleSurface::AgentThread(_) => true,
        }
    }

    pub(super) fn restore_layout(&mut self, layout: SavedLayout, cx: &App) {
        if self.offers_agents(cx) {
            self.herdr.view = layout.view;
            self.herdr.swarm = Swarm::restore(layout.swarm);
            self.herdr.waiting_list.folded = layout.waiting_folded;
        }
    }

    fn project_folder(&self, cx: &App) -> Option<PathBuf> {
        self.project
            .read(cx)
            .active_project_directory(cx)
            .map(|path| path.to_path_buf())
    }

    /// Keeps up with the agents of whichever project is open now.
    pub(super) fn follow_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.project_folder(cx).filter(|_| self.offers_agents(cx));
        let followed = self.herdr.project_agents(cx).map(ProjectAgents::directory);
        if followed == wanted.as_deref() {
            return;
        }
        self.herdr.project = wanted
            .zip(AgentHubStore::try_global(cx))
            .map(|(folder, store)| {
                let agents = store.update(cx, |store, cx| store.project(&folder, cx));
                FollowedProject::new(agents, window, cx)
            });
        // The sidebar can keep a project alive across a new installation.
        self.refresh_manager_choices(cx);
        self.herdr.attention = attention::Attention::default();
        self.herdr.waiting_list.reset();
        self.project_changed(window, cx);
    }

    fn project_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(project) = &self.herdr.project
            && let Some(state) = project.agents.read(cx).state()
        {
            let is_page_closed = self.herdr.swarm.forget_closed(state);
            self.herdr.attention.forget_answered(state);
            // The project manager says how the plan ended, and is whom the user talks to next.
            if is_page_closed && self.herdr.view == View::Swarm {
                self.herdr.view = View::Manager;
                self.serialize(cx);
                cx.emit(AgentPanelEvent::ActiveViewChanged);
            }
        }
        self.show_what_runs(window, cx);
        cx.notify();
    }

    /// Opens the terminals of the agents that belong on screen, and lets go of those
    /// that ended. Only a program that runs is ever opened: a saved one that ended
    /// would come back as an empty shell.
    pub(super) fn show_what_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_active || !self.offers_agents(cx) {
            return;
        }
        if matches!(self.herdr.waking, Waking::NotYet) {
            self.wake_agents(window, cx);
        }
        if opening::is_known_what_runs(cx) {
            if self.herdr.view == View::Manager || !self.herdr.swarm.manager_unpinned {
                self.open_manager(window, cx);
            }
            match self.place(cx) {
                Place::Manager => {}
                Place::Page(Page::Own) => self.open_own_agents(window, cx),
                Place::Page(Page::Branch(plan, branch)) => {
                    self.open_branch(plan, branch, window, cx)
                }
            }
        }
        self.settle_focus(window, cx);
        if opening::is_known_what_runs(cx) {
            self.forget_ended_plan_agents(cx);
        }
        self.track_changes(cx);
    }

    fn wake_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let woken = agent_hub_store::wake(cx);
        self.herdr.waking = Waking::Asked(cx.spawn_in(window, async move |this, cx| {
            if let Err(error) = woken.await {
                this.update(cx, |this, cx| {
                    this.herdr.waking = Waking::Failed(format!("{error:#}").into());
                    cx.notify();
                })
                .log_err();
            }
        }));
        cx.notify();
    }

    /// The terminal that is typed into where the user looks now.
    fn wanted_terminal(&self, cx: &App) -> Option<TerminalId> {
        if self.shows_pinned_manager()
            && self.herdr.manager.focused_in_swarm
            && let Some(manager) = self.manager_terminal(cx)
        {
            return Some(manager);
        }
        match self.place(cx) {
            Place::Manager => self.manager_terminal(cx),
            Place::Page(page) => {
                let leader = self.branch_manager_terminal(&page, cx);
                let tiles = self.herdr.swarm.tiles(&page);
                tiles.and_then(|tiles| tiles.focused(leader)).or(leader)
            }
        }
    }

    /// Has the panel's active terminal be one that is on screen, or none.
    fn settle_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.base_view, BaseView::AgentThread { .. }) {
            return;
        }
        let wanted = self
            .wanted_terminal(cx)
            .filter(|terminal_id| self.terminals.contains_key(terminal_id));
        if self.active_terminal_id() == wanted {
            return;
        }
        // Nobody who types somewhere else is interrupted.
        let is_free = self.focus_handle.is_focused(window);
        let next = wanted.map_or(BaseView::Uninitialized, |terminal_id| BaseView::Terminal {
            terminal_id,
        });
        let was_typed_to = self
            .activation_focus_handle(cx)
            .contains_focused(window, cx);
        self.set_base_view(next, is_free, window, cx);
        if was_typed_to && !is_free {
            // The agent is gone. What is typed must not go to the next one.
            self.focus_handle.focus(window, cx);
        }
    }

    /// Everything of AI mode, for the space that Zed's panel has for a chat.
    fn render_agents(&self, narrow: NarrowMap, cx: &mut Context<Self>) -> AnyElement {
        let page = match self.place(cx) {
            Place::Manager => None,
            Place::Page(Page::Own) => Some(self.render_own_agents(cx)),
            Place::Page(Page::Branch(plan, branch)) => Some(self.render_branch(plan, &branch, cx)),
        };
        self.render_manager(page, narrow, cx)
    }

    /// Puts the switch above whatever the panel shows, and what needs the user
    /// below it.
    pub(super) fn render_ai_mode(&self, main: Div, cx: &mut Context<Self>) -> AnyElement {
        if !self.offers_agents(cx) || !self.has_open_project(cx) {
            return main
                .when(
                    matches!(self.visible_surface(), VisibleSurface::Terminal(_)),
                    |main| main.child(self.render_agents(NarrowMap::Full, cx)),
                )
                .into_any_element();
        }
        // A chat is neither of the two.
        let shown = match self.visible_surface() {
            VisibleSurface::AgentThread(_) => None,
            VisibleSurface::Uninitialized | VisibleSurface::Terminal(_) => Some(self.herdr.view),
        };
        let header = h_flex()
            .flex_none()
            .h(Tab::container_height(cx))
            .px_2()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().colors().border)
            .child(
                h_flex()
                    .gap_0p5()
                    .p_0p5()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().colors().border)
                    .bg(cx.theme().colors().editor_background)
                    .child(self.render_switch("Manager", View::Manager, shown, cx))
                    .child(self.render_switch("Swarm", View::Swarm, shown, cx)),
            )
            .map(|header| match shown {
                Some(View::Swarm) => header
                    .child(ui::Divider::vertical())
                    .child(self.render_tabs(cx)),
                Some(View::Manager) | None => header.child(div().flex_1()),
            });
        let panel = |main: AnyElement, narrow: NarrowMap, cx: &mut Context<Self>| {
            let header = header
                .when(shown == Some(View::Manager), |header| {
                    header.children(self.render_chart_button(narrow, cx))
                })
                .child(self.render_menu(cx));
            v_flex()
                .size_full()
                .child(header)
                .child(div().relative().flex_1().min_h_0().child(main))
        };
        if work_overview(cx) {
            let narrow = self.narrow_map(cx);
            let main = if shown.is_some() {
                let main = main.child(self.render_agents(narrow, cx));
                let main = self.measure_map_space(main, narrow, cx);
                self.with_recap(main.into_any_element(), cx)
            } else {
                main.into_any_element()
            };
            self.with_waiting_list(panel(main, narrow, cx), cx)
                .into_any_element()
        } else {
            let main = main.when(shown.is_some(), |main| {
                main.child(self.render_agents(NarrowMap::Full, cx))
            });
            panel(main.into_any_element(), NarrowMap::Full, cx)
                .children(self.render_attention(cx))
                .into_any_element()
        }
    }

    fn render_switch(
        &self,
        label: &'static str,
        view: View,
        shown: Option<View>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .flex_none()
            .rounded_md()
            .when(shown == Some(view), |item| {
                item.bg(cx.theme().colors().element_selected)
            })
            .debug_selector(move || label.into())
            .child(
                Button::new(label, label)
                    .tab_index(0_isize)
                    .label_size(LabelSize::Small)
                    .color(Color::Default)
                    .on_click(cx.listener(move |this, _, window, cx| match view {
                        View::Manager => this.show_manager(window, cx),
                        View::Swarm => this.show_swarm(window, cx),
                    })),
            )
    }

    /// What is shown while nothing is known about the project.
    fn render_waking(&self, cx: &mut Context<Self>) -> Div {
        let error = match (agent_hub_store::problem(cx), &self.herdr.waking) {
            (Some(Problem::Outdated), _) => return Self::render_outdated(),
            (Some(Problem::Unreachable(error)), _) => error,
            (None, Waking::Failed(error)) => error.clone(),
            (None, Waking::NotYet | Waking::Asked(_)) => {
                return Self::centered().child(Label::new("Starting…").color(Color::Muted));
            }
        };
        Self::centered()
            .child(Label::new("Your agents can't be reached"))
            .child(Label::new(error).size(LabelSize::Small).color(Color::Error))
            .child(
                Button::new("wake-again", "Try again")
                    .style(ButtonStyle::Filled)
                    .tab_index(0_isize)
                    .on_click(cx.listener(|this, _, window, cx| this.wake_agents(window, cx))),
            )
    }

    fn render_outdated() -> Div {
        let advice = "Reopen it to see your agents and plans again. They go on meanwhile.";
        Self::centered()
            .child(Label::new("Intendo was updated"))
            .child(
                Label::new(advice)
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .child(
                div().debug_selector(|| "reopen".into()).child(
                    Button::new("reopen", "Reopen Intendo")
                        .style(ButtonStyle::Filled)
                        .tab_index(0_isize)
                        .on_click(|_, _, cx| workspace::reload(cx)),
                ),
            )
    }

    fn centered() -> Div {
        v_flex()
            .size_full()
            .p_4()
            .items_center()
            .justify_center()
            .gap_2()
    }

    fn handle_plan_event(
        &mut self,
        event: &PlanViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PlanViewEvent::OpenBranch(plan, branch) => self.show_branch(*plan, branch, window, cx),
            PlanViewEvent::OpenAgent { address } => self.show_agent(address, window, cx),
            PlanViewEvent::OpenFile(path) => self.open_file(path.clone(), window, cx),
            PlanViewEvent::ReviewChanges { folder, since } => {
                self.review_changes(folder, since, window, cx)
            }
            PlanViewEvent::OpenFiles { folder, since } => {
                let action = OpenBranchFiles {
                    root: folder.clone(),
                    since: since.clone(),
                };
                window.dispatch_action(action.boxed_clone(), cx);
            }
            PlanViewEvent::ShowCommit { commit } => {
                let commit = commit.clone();
                window.dispatch_action(ShowCommit { commit }.boxed_clone(), cx);
            }
            PlanViewEvent::OpenTerminal {
                plan,
                branch,
                command,
            } => self
                .open_terminal_in_branch(*plan, branch, command.clone(), window, cx)
                .detach_and_notify_err(self.workspace.clone(), window, cx),
        }
    }

    /// Opens a file for the user to edit.
    fn open_file(&self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        // The panel may be hidden by this, and it is being updated now.
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    intendo_modes::set_mode(workspace, Mode::Editor, window, cx);
                    let options = workspace::OpenOptions::default();
                    let opened = workspace.open_abs_path(path, options, window, cx);
                    opened.detach_and_notify_err(cx.weak_entity(), window, cx);
                })
                .log_err();
        });
    }

    fn show_agent_error(&self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.workspace
            .update(cx, |workspace, cx| workspace.show_error(error, cx))
            .log_err();
    }
}

impl FollowedProject {
    fn new(
        agents: Entity<ProjectAgents>,
        window: &mut Window,
        cx: &mut Context<AgentPanel>,
    ) -> Self {
        let plan_view = cx.new(|cx| PlanView::new(agents.clone(), window, cx));
        Self {
            _subscriptions: [
                cx.observe_in(&agents, window, |this, _, window, cx| {
                    this.project_changed(window, cx)
                }),
                cx.subscribe_in(&agents, window, |this, _, event, window, cx| {
                    this.handle_news(event, window, cx)
                }),
                cx.subscribe_in(&plan_view, window, |this, _, event, window, cx| {
                    this.handle_plan_event(event, window, cx)
                }),
            ],
            agents,
            plan_view,
            branch_panels: BranchPanels::default(),
        }
    }
}
