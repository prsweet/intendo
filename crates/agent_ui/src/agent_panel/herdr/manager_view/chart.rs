use agent_hub_client::{BranchId, PlanId};
use gpui::Focusable;
use ui::prelude::*;
use workspace::dock::Panel;

use super::{AgentPanel, Chart, NarrowMap, ROOM_FOR_BOTH};

impl AgentPanel {
    pub(in crate::agent_panel::herdr) fn open_plan(
        &mut self,
        plan: PlanId,
        branch: Option<BranchId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(project) = &self.herdr.project else {
            return false;
        };
        if project.agents.read(cx).plan(plan).is_none() {
            return false;
        }
        let chart = project.plan_view.clone();
        self.show_manager(window, cx);
        self.herdr.manager.chart = Chart::Opened;
        chart.update(cx, |view, cx| {
            view.show_explicitly(plan, cx);
            window.focus(&view.focus_handle(cx), cx);
            if let Some(branch) = branch {
                view.show_branch_details(&branch, window, cx);
            }
        });
        cx.notify();
        true
    }

    pub(in crate::agent_panel::herdr) fn show_waiting_terminal(
        &mut self,
        address: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_agent(address, window, cx);
        if self.shows_manager()
            && let Some(state) = self.herdr.project_state(cx)
            && state
                .project_manager()
                .is_some_and(|manager| manager.address == address)
        {
            let manager = &mut self.herdr.manager;
            manager.is_replacing = false;
            if manager.width.get() < ROOM_FOR_BOTH
                && manager.narrow == NarrowMap::Full
                && manager.chart.is_shown(state)
            {
                manager.chart = Chart::Closed;
            }
            cx.notify();
        }
    }

    pub(super) fn close_chart(
        &mut self,
        _: &menu::Cancel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.herdr.manager.chart = Chart::Closed;
        self.show_manager(window, cx);
    }

    /// `None` if there is no plan to show.
    pub(in crate::agent_panel::herdr) fn render_chart_button(
        &self,
        narrow: NarrowMap,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let project = self.herdr.project_state(cx)?;
        let is_shown = self.herdr.manager.chart.is_shown(project);
        let (label, next) = match is_shown {
            true if self.herdr.manager.width.get() < ROOM_FOR_BOTH && narrow == NarrowMap::Full => {
                ("Project manager", Chart::Closed)
            }
            true => ("Hide plan", Chart::Closed),
            false => ("Show plan", Chart::Opened),
        };
        (!project.plans.is_empty()).then(|| {
            div().debug_selector(|| "toggle-plan".into()).child(
                Button::new("toggle-plan", label)
                    .tab_index(0_isize)
                    .label_size(LabelSize::Small)
                    .start_icon(Icon::new(IconName::Split).size(IconSize::Small))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.herdr.manager.expanded_from = None;
                        this.herdr.manager.chart = next;
                        if next == Chart::Closed {
                            this.activation_focus_handle(cx).focus(window, cx);
                        } else if let Some(project) = &this.herdr.project {
                            window.focus(&project.plan_view.focus_handle(cx), cx);
                        }
                        cx.notify();
                    })),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use agent_hub_client::PlanState;
    use gpui::TestAppContext;

    use super::*;
    use crate::agent_panel::herdr::{
        Page, Place,
        test_project::{TestPanel, project_with_branches},
    };

    #[gpui::test]
    async fn an_explicit_choice_opens_a_branch_even_when_no_plan_is_open(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let mut state = project_with_branches(&["api"]);
        let plan = state.plans[0].id;
        state.plans[0].state = PlanState::Cancelled;
        test.set(state, &mut cx);
        test.show(Page::Own, &mut cx);

        let opened = test.panel.update_in(&mut cx, |panel, window, cx| {
            panel.open_plan(PlanId(99), None, window, cx)
        });
        assert!(!opened);
        assert_eq!(test.place(&cx), Place::Page(Page::Own));

        let opened = test.panel.update_in(&mut cx, |panel, window, cx| {
            panel.open_plan(plan, Some(BranchId("api".into())), window, cx)
        });
        cx.run_until_parked();
        assert!(opened);
        assert_eq!(test.place(&cx), Place::Manager);
        assert!(cx.debug_bounds("chart").is_some());
        assert!(cx.debug_bounds("plan-detail").is_some());

        test.panel.update_in(&mut cx, |panel, window, cx| {
            assert!(panel.open_plan(plan, None, window, cx));
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("chart").is_some());
        assert!(cx.debug_bounds("plan-detail").is_none());
    }
}
