use agent_hub_client::{BranchState, Plan, StepId, tokens_in_words};
use ui::{Tooltip, prelude::*};

use super::BranchActions;
use crate::detail::Detail;
use crate::tree::{TreeBranch, TreeStep};
use crate::{StandingIcon, standing_label, standing_label_color};

impl BranchActions {
    fn toggle_step(&mut self, id: &StepId, cx: &mut Context<Self>) {
        let current = self
            .expanded_step
            .as_ref()
            .and_then(|detail| detail.place.step.as_ref());
        self.expanded_step = if current == Some(id) {
            None
        } else {
            let Some(step) = self
                .plan(cx)
                .and_then(|plan| plan.branch(&self.branch))
                .and_then(|branch| branch.step(id))
                .cloned()
            else {
                return;
            };
            let detail = Detail::for_step(
                self.project.clone(),
                self.plan,
                self.branch.clone(),
                id.clone(),
                cx,
            );
            detail.set_step(&step, &self.project, cx);
            Some(detail)
        };
        cx.notify();
    }

    pub(super) fn result_header(
        &self,
        branch: &TreeBranch,
        plan: &Plan,
        line: SharedString,
        cx: &mut Context<Self>,
    ) -> Div {
        let status = match &branch.branch.state {
            BranchState::Failed { .. } => "Failed".into(),
            BranchState::Merged { into, commit, .. } => {
                let mut text = "Merged".to_owned();
                if let Some(target) = into {
                    text.push_str(&format!(" into {target}"));
                }
                if let Some(commit) = commit {
                    text.push_str(" · ");
                    text.extend(commit.chars().take(8));
                }
                text.into()
            }
            _ => line,
        };
        let tokens = plan
            .used_by(|used| used.seat.is_in(plan.id, &branch.branch.id))
            .map(|spent| format!("{} tokens", tokens_in_words(spent.tokens())));
        let title = SharedString::from(branch.branch.title.clone());
        let colors = cx.theme().colors();
        v_flex()
            .flex_none()
            .px_4()
            .py_2()
            .gap_0p5()
            .border_b_1()
            .border_color(colors.border_variant)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .id("result-title")
                            .flex_1()
                            .min_w_0()
                            .tooltip(Tooltip::text(title.clone()))
                            .child(
                                Label::new(title)
                                    .size(LabelSize::Large)
                                    .weight(gpui::FontWeight::SEMIBOLD)
                                    .truncate(),
                            ),
                    )
                    .when(
                        branch.branch.place.is_some() && !branch.branch.state.is_over(),
                        |this| this.child(self.render_run(cx)),
                    ),
            )
            .child(
                h_flex()
                    .gap_1p5()
                    .child(StandingIcon::new(branch.standing))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .id("result-status")
                            .tooltip(Tooltip::text(status.clone()))
                            .child(
                                Label::new(status)
                                    .size(LabelSize::Small)
                                    .color(standing_label_color(branch.standing))
                                    .truncate(),
                            ),
                    )
                    .children(tokens.map(|tokens| {
                        Label::new(tokens)
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                    })),
            )
    }

    pub(super) fn steps_heading(&self, branch: &TreeBranch) -> Option<Div> {
        (!branch.steps.is_empty()).then(|| {
            h_flex()
                .gap_2()
                .pb_1p5()
                .child(Label::new("Agent steps").weight(gpui::FontWeight::SEMIBOLD))
                .child(
                    Label::new(format!(
                        "{} of {} done",
                        branch.done_steps(),
                        branch.planned_steps()
                    ))
                    .size(LabelSize::Small)
                    .color(Color::Muted),
                )
        })
    }

    pub(super) fn result_step(
        &self,
        index: usize,
        step: &TreeStep,
        branch: &TreeBranch,
        plan: &Plan,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let detail = self
            .expanded_step
            .as_ref()
            .filter(|detail| detail.place.step.as_ref() == Some(&step.step.draft.id));
        v_flex()
            .border_t_1()
            .border_color(cx.theme().colors().border_variant)
            .child(self.result_row(index, step, detail.is_some(), cx))
            .when_some(detail, |this, detail| {
                this.child(div().pl_6().pr_1().pt_1().pb_3().child(detail.render_step(
                    step,
                    branch,
                    plan,
                    &step.step.draft.who,
                    &self.project,
                    window,
                    cx,
                )))
            })
    }

    fn result_row(
        &self,
        index: usize,
        step: &TreeStep,
        expanded: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let draft = &step.step.draft;
        let id = draft.id.clone();
        let selector = format!("result-step-{id}");
        let agent = draft.who.name().to_owned();
        let title = SharedString::from(draft.title.clone());
        let label = format!("{title} · {agent} · {}", standing_label(step.standing));
        let colors = cx.theme().colors();
        let hover = colors.element_hover;
        let focus = colors.border_focused;
        h_flex()
            .id(("result-step", index))
            .role(gpui::Role::Button)
            .aria_expanded(expanded)
            .aria_label(label.clone())
            .debug_selector(move || selector)
            .tooltip(Tooltip::text(label))
            .tab_index(0)
            .cursor_pointer()
            .w_full()
            .min_h_8()
            .px_1()
            .gap_1p5()
            .rounded_sm()
            .border_1()
            .border_color(gpui::transparent_black())
            .when(expanded, |this| this.bg(colors.element_selected))
            .hover(move |style| style.bg(hover))
            .focus_visible(move |style| style.border_color(focus))
            .child(
                Icon::new(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(IconSize::XSmall)
                .color(Color::Muted),
            )
            .child(StandingIcon::new(step.standing))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new(title).size(LabelSize::Small).truncate()),
            )
            .child(
                div().max_w(gpui::relative(0.32)).min_w_0().child(
                    Label::new(agent)
                        .size(LabelSize::Small)
                        .color(Color::Muted)
                        .truncate(),
                ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_step(&id, cx);
                if this.expanded_step.is_some() {
                    // The summary and file list are the first child of the scroll container.
                    this.report_scroll.scroll_to_top_of_item(index + 1);
                }
            }))
    }
}
