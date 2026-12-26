use agent_hub_client::{BranchId, DecideStep, PlanId, PlanState, StepDecision, StepId, StepState};
use agent_hub_store::ProjectAgents;
use gpui::{DismissEvent, Entity, Subscription};
use ui::{Tooltip, prelude::*};

use crate::buttons::{decides, failure, findable};
use crate::note::{Note, SendNote};
use crate::sending::{Sending, send};

/// Lets the user decide about a step that failed and that nobody else deals with.
pub(crate) struct StepActions {
    project: Entity<ProjectAgents>,
    plan: PlanId,
    branch: BranchId,
    step: StepId,
    note: Option<(Entity<Note>, [Subscription; 2])>,
    sending: Sending<Decides>,
    _subscription: Subscription,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Decides {
    Accept,
    SendBack,
}

impl StepActions {
    pub(crate) fn new(
        project: Entity<ProjectAgents>,
        plan: PlanId,
        branch: BranchId,
        step: StepId,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.observe(&project, |_, _, cx| cx.notify());
        Self {
            project,
            plan,
            branch,
            step,
            note: None,
            sending: Sending::Idle,
            _subscription: subscription,
        }
    }

    /// Whether it failed, and there is no branch manager who would see to it.
    fn is_up_to_the_user(&self, cx: &App) -> bool {
        let project = self.project.read(cx);
        let Some(state) = project.state() else {
            return false;
        };
        let plan = project
            .plan(self.plan)
            .filter(|plan| plan.state == PlanState::Running);
        let step = plan
            .and_then(|plan| plan.branch(&self.branch))
            .and_then(|branch| branch.step(&self.step));
        step.is_some_and(|step| matches!(step.state, StepState::Failed { .. }))
            && state.branch_manager(self.plan, &self.branch).is_none()
    }

    fn decide(&mut self, button: Decides, decision: StepDecision, cx: &mut Context<Self>) {
        let call = DecideStep {
            plan: self.plan,
            branch: self.branch.clone(),
            step: self.step.clone(),
            decision,
        };
        send(
            self,
            |this| &mut this.sending,
            button,
            call,
            Self::answered,
            cx,
        );
        self.show_in_note(cx);
    }

    fn answered(&mut self, cx: &mut Context<Self>) {
        if self.sending.error().is_none() {
            self.note = None;
        }
        self.show_in_note(cx);
    }

    fn show_in_note(&self, cx: &mut Context<Self>) {
        if let Some((note, _)) = &self.note {
            let is_sending = self.sending.is_busy();
            note.update(cx, |note, cx| note.set_sending(is_sending, cx));
        }
    }

    fn ask_for_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let note = cx.new(|cx| Note::new("", "Send back", window, cx));
        let subscriptions = [
            cx.subscribe(&note, |this, _, SendNote(note), cx| {
                let decision = StepDecision::SendBack { note: note.clone() };
                this.decide(Decides::SendBack, decision, cx)
            }),
            cx.subscribe(&note, |this, _, _: &DismissEvent, cx| {
                this.note = None;
                this.sending = Sending::Idle;
                cx.notify();
            }),
        ];
        self.sending = Sending::Idle;
        self.note = Some((note, subscriptions));
        cx.notify();
    }
}

impl Render for StepActions {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_up_to_the_user(cx) {
            return v_flex();
        }
        let this = cx.entity();
        let accept = decides(
            "accept-step",
            "Accept",
            Decides::Accept,
            &self.sending,
            move |_, cx| {
                this.update(cx, |this, cx| {
                    this.decide(Decides::Accept, StepDecision::Accept, cx)
                })
            },
        )
        .tooltip(Tooltip::text("Takes its work as it is"));
        let send_back = Button::new("send-step-back", "Send back")
            .tab_index(0_isize)
            .disabled(self.sending.is_busy())
            .on_click(cx.listener(|this, _, window, cx| this.ask_for_note(window, cx)));
        v_flex()
            .w_full()
            .gap_1p5()
            .children(self.sending.error().map(|(_, error)| failure(error)))
            .child(match &self.note {
                Some((note, _)) => note.clone().into_any_element(),
                None => h_flex()
                    .gap_1()
                    .child(findable("send-step-back", send_back))
                    .child(findable("accept-step", accept))
                    .into_any_element(),
            })
    }
}
