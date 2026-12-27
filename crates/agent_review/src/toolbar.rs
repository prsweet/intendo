//! Above every file of a branch and above its changes: whose files these are, the way
//! back, and what can be done with the branch.

use agent_hub_client::{Branch, BranchState};
use git_ui::branch_diff::BranchDiff;
use gpui::{Action as _, Entity, EventEmitter, Subscription, WeakEntity};
use plan_view::{BranchActions, PlanViewEvent, StandingIcon, ToolbarOf, standing_label};
use ui::{Tooltip, prelude::*};
use workspace::{ItemHandle, ToolbarItemEvent, ToolbarItemLocation, ToolbarItemView, Workspace};

use crate::comments::BranchComments;
use crate::comments_panel::CommentOnLines;
use crate::open_branch::{back_to_project, comments_in, editor_of};

pub(crate) struct BranchToolbar {
    workspace: WeakEntity<Workspace>,
    shown: Option<Shown>,
    has_item: bool,
    /// Whether what is open has lines to comment on.
    has_lines: bool,
    of: ToolbarOf,
    _subscription: Subscription,
}

struct Shown {
    comments: Entity<BranchComments>,
    /// `None` in the folder of one step: only the whole branch can be tried and merged.
    actions: Option<Entity<BranchActions>>,
    _subscriptions: Vec<Subscription>,
}

impl BranchToolbar {
    pub fn new(workspace: &Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            workspace: workspace.downgrade(),
            shown: None,
            has_item: false,
            has_lines: false,
            of: ToolbarOf::Files,
            // It is known only after a while that this is the folder of a branch.
            _subscription: cx.observe_in(workspace, window, |this, workspace, window, cx| {
                if this.shown.is_none()
                    && let Some(comments) = comments_in(workspace.read(cx), cx)
                {
                    this.show(comments, window, cx);
                }
            }),
        }
    }

    fn show(
        &mut self,
        comments: Entity<BranchComments>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = comments.read(cx);
        let (agents, plan) = (shown.agents().clone(), shown.plan);
        let branch = shown.branch.clone();
        let of = self.of;
        let actions = shown.step.is_none().then(|| {
            cx.new(|cx| {
                let mut actions = BranchActions::new(agents, plan, branch, cx);
                actions.show_as_toolbar(of, cx);
                actions
            })
        });
        let mut subscriptions = vec![cx.observe(&comments, |_, _, cx| cx.notify())];
        if let Some(actions) = &actions {
            subscriptions.push(cx.subscribe_in(actions, window, Self::handle));
        }
        self.shown = Some(Shown {
            comments,
            actions,
            _subscriptions: subscriptions,
        });
        cx.emit(ToolbarItemEvent::ChangeLocation(self.location()));
        cx.notify();
    }

    fn location(&self) -> ToolbarItemLocation {
        match self.shown.is_some() && self.has_item {
            true => ToolbarItemLocation::Secondary,
            false => ToolbarItemLocation::Hidden,
        }
    }

    fn handle(
        &mut self,
        _: &Entity<BranchActions>,
        event: &PlanViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (workspace, event) = (self.workspace.clone(), event.clone());
        window.defer(cx, move |window, cx| {
            crate::from_toolbar(&workspace, event, window, cx)
        });
    }
}

impl EventEmitter<ToolbarItemEvent> for BranchToolbar {}

impl ToolbarItemView for BranchToolbar {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> ToolbarItemLocation {
        self.has_item = item.is_some();
        self.has_lines = item.is_some_and(|item| editor_of(item, cx).is_some());
        self.of = match item.and_then(|item| item.downcast::<BranchDiff>()) {
            Some(_) => ToolbarOf::Changes,
            None => ToolbarOf::Files,
        };
        let shown = self.shown.as_ref();
        if let Some(actions) = shown.and_then(|shown| shown.actions.as_ref()) {
            let of = self.of;
            actions.update(cx, |actions, cx| actions.show_as_toolbar(of, cx));
        }
        self.location()
    }
}

impl Render for BranchToolbar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = &self.shown else {
            return gpui::Empty.into_any_element();
        };
        let comments = shown.comments.read(cx);
        let agents = comments.agents().read(cx);
        let project = agents.state().and_then(|state| {
            let name = state.root.file_name()?;
            Some(name.to_string_lossy().into_owned())
        });
        let back = match project {
            Some(name) => format!("Back to {name}"),
            None => "Back".into(),
        };
        let branch = comments.branch(cx);
        let what = match (branch, &comments.step) {
            (None, _) => "This branch belongs to no open plan any more".into(),
            (Some(branch), Some(step)) => {
                let title = branch.step(step).map(|step| step.draft.title.as_str());
                format!("Step “{}”", title.unwrap_or_default())
            }
            (Some(branch), None) => format!("Branch “{}”", branch.title),
        };
        let standing = branch.map(|branch| {
            let standing = branch.standing(comments.plan, agents.agents());
            h_flex()
                .flex_shrink_0()
                .gap_1()
                .child(StandingIcon::new(standing))
                .child(Label::new(standing_label(standing)).size(LabelSize::Small))
        });
        let hint = branch.and_then(|branch| why_read_only(branch, comments, cx));
        let back = Button::new("back-to-branch", back)
            .tab_index(0_isize)
            .start_icon(Icon::new(IconName::ArrowLeft).size(IconSize::XSmall))
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(shown) = &this.shown {
                    back_to_project(&shown.comments, this.workspace.clone(), window, cx);
                }
            }));
        let comment = self.has_lines.then(|| {
            let tip = "Comment on the line you are in, or on all that you have selected";
            Button::new("comment-on-lines", "Comment")
                .tab_index(0_isize)
                .tooltip(Tooltip::for_action_title(tip, &CommentOnLines))
                .on_click(|_, window, cx| window.dispatch_action(CommentOnLines.boxed_clone(), cx))
        });
        h_flex()
            .w_full()
            .flex_wrap()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .child(
                        div()
                            .flex_shrink_0()
                            .debug_selector(|| "back-to-branch".into())
                            .child(back),
                    )
                    .child(
                        div().min_w_0().child(
                            Label::new(what)
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate(),
                        ),
                    )
                    .children(standing)
                    .children(hint.map(|hint| {
                        Label::new(hint)
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .truncate()
                    })),
            )
            .child(
                h_flex()
                    .gap_1()
                    .children(comment.map(|comment| {
                        div()
                            .debug_selector(|| "comment-on-lines".into())
                            .child(comment)
                    }))
                    .children(shown.actions.clone()),
            )
            .into_any_element()
    }
}

/// So that nobody wonders why typing does nothing.
fn why_read_only(branch: &Branch, comments: &BranchComments, cx: &App) -> Option<&'static str> {
    if comments.is_editable(cx) {
        return None;
    }
    match &branch.state {
        BranchState::Waiting | BranchState::Working => {
            Some("You can comment now, and edit once it is ready")
        }
        _ => None,
    }
}
