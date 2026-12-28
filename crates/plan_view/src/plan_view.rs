//! Shows a plan as a chart or a board, and is where the user decides about it.

mod board;
mod branch_actions;
mod budget;
mod buttons;
mod cards;
mod chart;
mod decide;
mod detail;
mod edits;
#[cfg(any(test, feature = "test-support"))]
mod example;
mod header;
mod layout;
mod note;
mod now;
mod sending;
mod standing;
mod step_actions;
mod text;
mod tree;
mod usage;
mod words;

use std::path::PathBuf;
use std::rc::Rc;

use agent_hub_client::{
    AgentChoice, BranchDraft, BranchId, ChooseAgent, ChosenAgent, Plan, PlanId, PlanState, Rules,
    Typical,
};
use agent_hub_store::ProjectAgents;
use agent_picker::AgentOptions;
use collections::HashMap;
use gpui::{Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Subscription};
use menu::Cancel;
use ui::prelude::*;

use crate::board::Board;
use crate::chart::Chart;
use crate::decide::{Decides, Draft};
use crate::detail::Detail;
use crate::edits::Edits;
use crate::header::OtherPlan;
use crate::layout::{Direction, Layout, Spot};
use crate::sending::{Sending, send};
use crate::tree::{Place, Tree, TreeBranch, TreeStep};

pub use branch_actions::{BranchActions, ToolbarOf};
pub use buttons::primary_button;
#[cfg(any(test, feature = "test-support"))]
pub use example::{Example, example_project};
pub use standing::{StandingIcon, standing_label, standing_label_color};
pub use words::left_for_user;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanViewEvent {
    OpenBranch(PlanId, BranchId),
    OpenAgent {
        address: String,
    },
    /// Show what changed in `folder` since the commit `since`.
    ReviewChanges {
        folder: PathBuf,
        /// A commit, or the name of a git branch.
        since: String,
    },
    /// Let the user read and edit the files in `folder`, which began from the commit
    /// `since`.
    OpenFiles {
        folder: PathBuf,
        since: String,
    },
    /// Show what one commit of the project changed.
    ShowCommit {
        commit: String,
    },
    /// A terminal for the user in the folder of a branch.
    OpenTerminal {
        plan: PlanId,
        branch: BranchId,
        /// What to start in it.
        command: Option<String>,
    },
    OpenFile(PathBuf),
}

pub struct PlanView {
    project: Entity<ProjectAgents>,
    focus_handle: FocusHandle,
    options: Rc<AgentOptions>,
    /// What agents used before, to tell what this plan will use.
    typical: Vec<Typical>,
    rules: Option<Rules>,
    plans: Vec<OtherPlan>,
    /// Chosen by the user or whoever embeds this, instead of the newest.
    pinned: Option<Pin>,
    /// The plan that is shown. It stays while nobody knows how it stands.
    tree: Option<Tree>,
    layout: Rc<Layout>,
    draft: Draft,
    other_drafts: HashMap<PlanId, Draft>,
    selected: Option<Spot>,
    detail: Option<Detail>,
    shows: Layouts,
    chart: Chart,
    board: Board,
    is_hovered: bool,
    has_uncommitted_changes: bool,
    _subscription: Subscription,
}

#[derive(Clone, Copy)]
enum Pin {
    Follow(PlanId),
    Explicit(PlanId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layouts {
    Chart,
    Board,
}

impl EventEmitter<PlanViewEvent> for PlanView {}

impl Focusable for PlanView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl PlanView {
    pub fn new(
        project: Entity<ProjectAgents>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.observe_in(&project, window, |this, _, window, cx| {
            this.project_changed(Some(window), cx)
        });
        let mut this = Self {
            project,
            focus_handle: cx.focus_handle(),
            options: Rc::default(),
            typical: Vec::new(),
            rules: None,
            plans: Vec::new(),
            pinned: None,
            tree: None,
            layout: Rc::default(),
            draft: Draft::default(),
            other_drafts: HashMap::default(),
            selected: None,
            detail: None,
            shows: Layouts::Chart,
            chart: Chart::default(),
            board: Board::default(),
            is_hovered: false,
            has_uncommitted_changes: false,
            _subscription: subscription,
        };
        this.project_changed(None, cx);
        this
    }

    /// Shows this plan instead of the newest open one.
    pub fn show(&mut self, plan: PlanId, cx: &mut Context<Self>) {
        self.pinned = Some(Pin::Follow(plan));
        self.project_changed(None, cx);
    }

    /// A choice from history stays visible even when the plan was cancelled.
    pub fn show_explicitly(&mut self, plan: PlanId, cx: &mut Context<Self>) {
        self.pinned = Some(Pin::Explicit(plan));
        self.shows = Layouts::Chart;
        self.close_detail(cx);
        self.project_changed(None, cx);
    }

    pub fn show_branch_details(
        &mut self,
        branch: &BranchId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tree) = &self.tree
            && let Some(branch) = tree.branch(branch)
        {
            let place = branch.place();
            self.select(Spot::At(place.clone()), window, cx);
            self.open_detail(place, cx);
        }
    }

    /// Whether the project has changes that a branch would not start with.
    pub fn set_has_uncommitted_changes(&mut self, has: bool, cx: &mut Context<Self>) {
        if self.has_uncommitted_changes != has {
            self.has_uncommitted_changes = has;
            cx.notify();
        }
    }

    /// With a window, what is seen of the chart stays where it is.
    fn project_changed(&mut self, window: Option<&Window>, cx: &mut Context<Self>) {
        let project = self.project.read(cx);
        let Some(state) = project.state() else {
            cx.notify();
            return;
        };
        let options = AgentOptions::of(state);
        let known = (state.typical.clone(), state.rules.clone());
        let plans = OtherPlan::all(project);
        let shown = self.plan_to_show(project.plans());
        let tree = shown.map(|plan| Tree::of(plan, project.agents()));

        if *self.options != options {
            self.options = Rc::new(options);
            cx.notify();
        }
        if (&self.typical, &self.rules) != (&known.0, &known.1) {
            (self.typical, self.rules) = known;
            cx.notify();
        }
        if self.plans != plans {
            self.plans = plans;
            cx.notify();
        }
        if let Some(tree) = tree
            && self.tree.as_ref() != Some(&tree)
        {
            self.set_tree(tree, window, cx);
        }
    }

    fn plan_to_show<'a>(&self, plans: &'a [Plan]) -> Option<&'a Plan> {
        let find = |id: PlanId| plans.iter().find(|plan| plan.id == id);
        let newest = |is_wanted: fn(&Plan) -> bool| {
            let plans = plans.iter().filter(|plan| is_wanted(plan));
            plans.max_by_key(|plan| (plan.proposed_ms, plan.id.0))
        };
        // The user may be about to click something in it.
        let is_in_use = self.is_hovered || self.detail.is_some() || self.draft.is_in_use();
        let shown = self.tree.as_ref().and_then(|tree| find(tree.plan.id));
        let is_replaced = |plan: &Plan| {
            matches!(
                plan.state,
                PlanState::ChangesWanted { .. } | PlanState::Cancelled
            )
        };
        self.pinned
            .and_then(|pin| match pin {
                Pin::Follow(id) => find(id).filter(|plan| !is_replaced(plan)),
                Pin::Explicit(id) => find(id),
            })
            .or(shown.filter(|plan| is_in_use && !is_replaced(plan)))
            .or_else(|| newest(|plan| plan.state.is_open()))
            .or(shown)
            .or_else(|| newest(|plan| plan.state == PlanState::Done))
    }

    fn set_tree(&mut self, tree: Tree, window: Option<&Window>, cx: &mut Context<Self>) {
        let layout = Layout::of(&tree, self.layout.stacked);
        let is_other_plan = self
            .tree
            .as_ref()
            .is_none_or(|shown| shown.plan.id != tree.plan.id);
        if is_other_plan {
            self.change_draft(&tree.plan, cx);
            self.selected = None;
            self.detail = None;
            self.chart = Chart::default();
            self.board = Board::default();
        } else if let Some(window) = window
            && *self.layout != layout
        {
            let pointer = window.mouse_position();
            self.chart
                .hold_still(&self.layout, &layout, pointer, window.rem_size());
        }
        if *self.layout != layout {
            self.layout = Rc::new(layout);
        }
        if let Some(Spot::At(place)) = &self.selected
            && !tree.has(place)
        {
            self.selected = None;
        }
        self.board.update(&tree);
        self.tree = Some(tree);
        self.update_detail(cx);
        cx.notify();
    }

    /// What the user chose in a plan is still there in the one that replaces it.
    fn change_draft(&mut self, next: &Plan, cx: &App) {
        let mut draft = self.other_drafts.remove(&next.id).unwrap_or_default();
        let Some(shown) = &self.tree else {
            self.draft = draft;
            return;
        };
        let shown_now = self.project.read(cx).plan(shown.plan.id);
        let is_replaced = !shown_now.is_some_and(|plan| plan.state.is_open());
        if is_replaced && shown.plan.by.address == next.by.address && !draft.is_in_use() {
            draft.edits = self.draft.edits.clone();
        }
        let before = std::mem::replace(&mut self.draft, draft);
        self.other_drafts.insert(shown.plan.id, before);
    }

    fn proposal(&self) -> Option<&[BranchDraft]> {
        self.tree.as_ref()?.proposal.as_deref()
    }

    fn edits(&self) -> &Edits {
        &self.draft.edits
    }

    fn find(&self, place: &Place) -> Option<(&TreeBranch, Option<&TreeStep>)> {
        let branch = self.tree.as_ref()?.branch(&place.branch)?;
        match &place.step {
            Some(step) => Some((branch, Some(branch.step(step)?))),
            None => Some((branch, None)),
        }
    }

    fn choose_agent(
        &mut self,
        plan: PlanId,
        proposal: Option<agent_hub_client::Proposed>,
        revision: u64,
        place: &Place,
        chosen: AgentChoice,
        cx: &mut Context<Self>,
    ) {
        let Some(tree) = &self.tree else {
            return;
        };
        if tree.plan.id != plan || tree.proposal.as_ref().map(|_| tree.plan.proposed()) != proposal
        {
            *self.sending_of(plan) =
                Sending::Failed(Decides::ChooseAgent, agent_hub_client::STALE.into());
            cx.notify();
            return;
        }
        if let Some(proposal) = &tree.proposal {
            self.draft.edits.choose_agent(place, chosen, proposal);
            cx.notify();
            return;
        }
        // The plan runs, so there is nothing to approve this with.
        let chosen = ChosenAgent {
            branch: place.branch.clone(),
            step: place.step.clone(),
            who: chosen,
        };
        send(
            self,
            move |this| this.sending_of(plan),
            Decides::ChooseAgent,
            ChooseAgent {
                plan,
                chosen,
                revision,
            },
            |_, _| {},
            cx,
        );
    }

    fn choose_limit(&mut self, branch: &BranchId, limit: u32, cx: &mut Context<Self>) {
        let Some(tree) = &self.tree else {
            return;
        };
        if let Some(proposed) = tree.branch(branch) {
            let proposed = proposed.branch.limit;
            let edits = &mut self.draft.edits;
            edits.choose_limit(branch.clone(), proposed, limit);
            cx.notify();
        }
    }

    fn select(&mut self, spot: Spot, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        match self.shows {
            Layouts::Chart => {
                if let Some(card) = self.layout.bounds(&spot) {
                    self.chart.reveal(card, window.rem_size());
                }
            }
            Layouts::Board => self.board.reveal(&spot),
        }
        self.selected = Some(spot);
        cx.notify();
    }

    fn move_selection(
        &mut self,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = match (&self.selected, self.shows) {
            (Some(selected), Layouts::Chart) => self.layout.next(selected, direction).cloned(),
            (Some(selected), Layouts::Board) => self.board.next(selected, direction),
            (None, _) => None,
        };
        let first = || match self.shows {
            Layouts::Chart => Some(Spot::ProjectManager),
            Layouts::Board => self.board.first(),
        };
        let is_shown = match (&self.selected, self.shows) {
            (None, _) | (Some(Spot::ProjectManager), Layouts::Board) => false,
            (Some(_), _) => true,
        };
        if let Some(spot) = next.or_else(|| if is_shown { None } else { first() }) {
            self.select(spot, window, cx);
        }
    }

    /// These are keys and not actions, as Tab and Down are the same action.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let is_typing = window
            .context_stack()
            .iter()
            .any(|context| context.contains("Editor") || context.contains("menu"));
        let modifiers = event.keystroke.modifiers;
        if is_typing || modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        match event.keystroke.key.as_str() {
            "tab" if modifiers.shift => window.focus_prev(cx),
            "tab" => window.focus_next(cx),
            "left" => self.move_selection(Direction::Left, window, cx),
            "right" => self.move_selection(Direction::Right, window, cx),
            "up" => self.move_selection(Direction::Up, window, cx),
            "down" => self.move_selection(Direction::Down, window, cx),
            "enter" if self.focus_handle.is_focused(window) => self.open_selected(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        match self.selected.clone() {
            Some(Spot::At(place)) => self.open_detail(place, cx),
            Some(Spot::ProjectManager) => {
                let plan = self.tree.as_ref().map(|tree| &tree.plan);
                if let Some(address) = plan.and_then(|plan| plan.by.address.clone()) {
                    cx.emit(PlanViewEvent::OpenAgent { address });
                }
            }
            Some(Spot::ToBePlanned(_)) | None => {}
        }
    }

    fn cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail.is_some() {
            self.close_detail(cx);
            window.focus(&self.focus_handle, cx);
        } else {
            cx.propagate();
        }
    }

    fn render_nothing(&self, cx: &App) -> impl IntoElement {
        let (title, text) = match self.project.read(cx).state() {
            Some(_) => (
                "No plan yet",
                "Tell the project manager what you want. It proposes a plan here before \
                 anybody starts.",
            ),
            None => (
                "Waiting for your agents",
                "The plan is shown as soon as they can be reached.",
            ),
        };
        v_flex()
            .debug_selector(|| "no-plan".into())
            .size_full()
            .p_6()
            .gap_1()
            .items_center()
            .justify_center()
            .child(Label::new(title))
            .child(
                div()
                    .max_w_96()
                    .text_center()
                    .child(Label::new(text).size(LabelSize::Small).color(Color::Muted)),
            )
    }
}

impl Render for PlanView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = v_flex()
            .id("plan-view")
            .key_context("PlanView")
            .track_focus(&self.focus_handle)
            .size_full()
            .min_w_0()
            .bg(cx.theme().colors().editor_background);
        let Some(tree) = &self.tree else {
            return root.child(self.render_nothing(cx));
        };
        root.on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(Self::cancel))
            .on_hover(cx.listener(|this, is_hovered, window, cx| {
                this.is_hovered = *is_hovered;
                if !is_hovered {
                    // Something may have waited for this.
                    this.project_changed(Some(window), cx);
                }
            }))
            .child(self.render_header(&tree.plan, cx))
            .child(self.render_now(tree, cx))
            .child(match self.shows {
                Layouts::Chart => self.render_chart(window, cx).into_any_element(),
                Layouts::Board => self.render_board(cx).into_any_element(),
            })
            .children(self.render_detail(window, cx))
            .children(self.render_decision(cx))
    }
}

#[cfg(test)]
mod pictures;
#[cfg(test)]
mod tests;
