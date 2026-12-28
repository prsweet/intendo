use agent_hub_client::{Plan, PlanId, PlanState};
use agent_hub_store::ProjectAgents;
use gpui::Anchor;
use ui::{ContextMenu, PopoverMenu, Tooltip, prelude::*};

use crate::buttons::findable;
use crate::now::Now;
use crate::tree::Tree;
use crate::words::left_for_user;
use crate::{Layouts, PlanView, StandingIcon};

/// A plan that the user can choose to see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OtherPlan {
    id: PlanId,
    title: SharedString,
    how: SharedString,
    awaits_decision: bool,
}

impl OtherPlan {
    fn of(plan: &Plan) -> Self {
        Self {
            id: plan.id,
            title: plan.title.clone().into(),
            how: how_it_stands(plan),
            awaits_decision: plan.state == PlanState::Proposed || plan.change.is_some(),
        }
    }

    /// The newest first. What was cancelled or replaced is of no use any more.
    pub(crate) fn all(project: &ProjectAgents) -> Vec<Self> {
        let mut plans = project
            .plans()
            .iter()
            .filter(|plan| plan.state.is_open() || plan.state == PlanState::Done)
            .collect::<Vec<_>>();
        plans.sort_by_key(|plan| std::cmp::Reverse(plan.proposed_ms));
        plans.into_iter().map(Self::of).collect()
    }
}

fn how_it_stands(plan: &Plan) -> SharedString {
    if plan.change.is_some() && plan.state == PlanState::Running {
        return "A change waits for you".into();
    }
    match &plan.state {
        PlanState::Proposed => "Waits for you".into(),
        PlanState::Running => left_for_user([plan]).map_or("Running".into(), SharedString::from),
        PlanState::ChangesWanted { .. } => "Is being changed".into(),
        PlanState::Done => "Done".into(),
        PlanState::Cancelled => "Cancelled".into(),
    }
}

impl PlanView {
    pub(crate) fn render_header(&self, plan: &Plan, cx: &mut Context<Self>) -> impl IntoElement {
        let waiting = self
            .plans
            .iter()
            .find(|other| other.id != plan.id && other.awaits_decision)
            .map(|other| {
                let id = other.id;
                let button = Button::new("waiting-plan", "Another plan waits for you")
                    .label_size(LabelSize::Small)
                    .tab_index(0_isize)
                    .tooltip(Tooltip::text(other.title.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.show(id, cx)));
                findable("waiting-plan", button)
            });
        h_flex()
            .flex_shrink_0()
            .w_full()
            .px_3()
            .min_h_10()
            .bg(cx.theme().colors().panel_background)
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().colors().border)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .child(self.render_title_or_choice(plan, cx)),
            )
            .children(waiting)
            .child(self.render_layouts(cx))
    }

    /// What goes on right now, for somebody who has not looked at the chart yet.
    pub(crate) fn render_now(&self, tree: &Tree, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Now::of(tree);
        h_flex()
            .debug_selector(|| "plan-now".into())
            .flex_shrink_0()
            .w_full()
            .px_3()
            .py_1p5()
            .gap_1p5()
            .bg(cx.theme().colors().panel_background)
            .border_b_1()
            .border_color(cx.theme().colors().border)
            .when(tree.plan.state == PlanState::Proposed, |this| {
                this.child(
                    Icon::new(IconName::Clock)
                        .size(IconSize::Small)
                        .color(Color::Muted),
                )
            })
            .children(now.standing.map(|standing| {
                let icon = StandingIcon::new(standing);
                div().flex_shrink_0().pt_0p5().child(icon)
            }))
            .child(
                div().min_w_0().flex_1().child(
                    Label::new(now.text)
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                ),
            )
            .when(self.shows == Layouts::Chart, |this| {
                this.child(self.render_zoom(cx))
            })
    }

    fn render_title_or_choice(&self, plan: &Plan, cx: &mut Context<Self>) -> impl IntoElement {
        let title = SharedString::from(plan.title.clone());
        if self.plans.iter().all(|other| other.id == plan.id) {
            return div()
                .id("plan-title")
                .min_w_0()
                .child(
                    Label::new(title.clone())
                        .weight(gpui::FontWeight::SEMIBOLD)
                        .truncate(),
                )
                .tooltip(Tooltip::text(title))
                .into_any_element();
        }
        let shown = plan.id;
        let view = cx.entity();
        PopoverMenu::new("plans")
            .trigger_with_tooltip(
                Button::new("choose-plan", title.clone())
                    .truncate(true)
                    .tab_index(0_isize)
                    .end_icon(
                        Icon::new(IconName::ChevronDown)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    ),
                Tooltip::text(title),
            )
            .anchor(Anchor::TopLeft)
            .menu(move |window, cx| {
                let plans = view.read(cx).plans.clone();
                let view = view.clone();
                Some(ContextMenu::build(window, cx, move |menu, _, _| {
                    plans.into_iter().fold(menu, |menu, plan| {
                        let view = view.clone();
                        menu.toggleable_entry(
                            format!("{} · {}", plan.title, plan.how),
                            plan.id == shown,
                            IconPosition::Start,
                            None,
                            move |_, cx| view.update(cx, |this, cx| this.show(plan.id, cx)),
                        )
                    })
                }))
            })
            .into_any_element()
    }

    fn render_layouts(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, label, shows: Layouts| {
            Button::new(id, label)
                .label_size(LabelSize::Small)
                .tab_index(0_isize)
                .toggle_state(self.shows == shows)
                .selected_style(ButtonStyle::Filled)
                // Accent on accent can't be read in some themes.
                .selected_label_color(Color::Default)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.shows = shows;
                    cx.notify();
                }))
        };
        h_flex()
            .flex_shrink_0()
            .gap_0p5()
            .p_0p5()
            .border_1()
            .border_color(cx.theme().colors().border)
            .rounded_md()
            .bg(cx.theme().colors().editor_background)
            .child(button("show-chart", "Chart", Layouts::Chart))
            .child(button("show-board", "Board", Layouts::Board))
    }

    fn render_zoom(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fit = Button::new("zoom-to-fit", "Fit")
            .label_size(LabelSize::Small)
            .tab_index(0_isize)
            .tooltip(Tooltip::text("Zoom out until the whole plan is seen"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.chart.zoom_to_fit(&this.layout, window.rem_size());
                cx.notify();
            }));
        h_flex()
            .flex_shrink_0()
            .child(findable(
                "zoom-out",
                IconButton::new("zoom-out", IconName::Dash)
                    .icon_size(IconSize::Small)
                    .tab_index(0_isize)
                    .tooltip(Tooltip::text("Zoom out"))
                    .aria_label("Zoom out")
                    .disabled(!self.chart.can_zoom_out())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.chart.zoom_out(&this.layout, window.rem_size());
                        cx.notify();
                    })),
            ))
            .child(
                h_flex().w_10().justify_center().child(
                    Label::new(self.chart.percent())
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                ),
            )
            .child(
                IconButton::new("zoom-in", IconName::Plus)
                    .icon_size(IconSize::Small)
                    .tab_index(0_isize)
                    .tooltip(Tooltip::text("Zoom in"))
                    .aria_label("Zoom in")
                    .disabled(!self.chart.can_zoom_in())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.chart.zoom_in(&this.layout, window.rem_size());
                        cx.notify();
                    })),
            )
            .child(findable("zoom-to-fit", fit))
    }
}
