//! Who sits in the seats of a plan: whom to start, and what follows when an agent
//! can't be started or is gone.

use agent_hub_client::{
    BranchId, BranchState, ChatChoice, Party, Seat, Step, StepId, StepKind, StepState,
};

use super::Core;
use super::handover::fail_step;
use super::news::new_in;
use super::records::{SavedPlan, plan_of};
use super::starts::{Appointment, Continued};
use super::terminals::End;

impl Core {
    pub(super) fn appoint_manager(&mut self, saved: &mut SavedPlan, id: &BranchId, now_ms: u64) {
        let seat = saved.manager_seat(id);
        let Some(branch) = saved.plan.branch(id) else {
            return;
        };
        let (Some(manager), Some(place)) = (&branch.manager, &branch.place) else {
            return;
        };
        let has_letters = saved
            .talk(&seat)
            .is_some_and(|talk| !talk.letters.is_empty());
        let is_corrected = saved.record(id).is_some_and(|it| it.is_corrected());
        let is_working = branch.state == BranchState::Working;
        let is_wanted = (is_working && !is_corrected)
            || has_letters
            || self.is_written_to(&saved.plan.project, &seat);
        if manager.agent.is_some()
            || !is_wanted
            || !self.may_appoint(saved, &seat, now_ms)
            || !self.has_limits_left(&saved.plan.project, &manager.choice, now_ms)
        {
            return;
        }
        let appointment = Appointment {
            project: saved.plan.project.clone(),
            choice: manager.choice.clone(),
            role: agent_hub_client::Role::BranchManager,
            name: id.0.clone(),
            directory: place.folder.clone(),
            leader: saved.plan.by.address.clone(),
            first: self.first_news(saved, &seat),
            goes_on_with: None,
            seat,
        };
        self.appoint(appointment, now_ms);
    }

    fn may_appoint(&mut self, saved: &SavedPlan, seat: &Seat, now_ms: u64) -> bool {
        // Two of them would work in one folder.
        if self.is_starting(seat) || self.is_anybody_leaving(saved, |it| it == seat) {
            return false;
        }
        if now_ms < self.start_from_ms {
            self.wake_at(self.start_from_ms);
            return false;
        }
        true
    }

    pub(super) fn appoint_employee(
        &mut self,
        saved: &mut SavedPlan,
        id: &BranchId,
        step_id: &StepId,
        now_ms: u64,
    ) {
        let seat = saved.employee_seat(id, step_id);
        let Some(branch) = saved.plan.branch(id) else {
            return;
        };
        let Some((step, record)) = saved.step(id, step_id) else {
            return;
        };
        if branch.state != BranchState::Working
            || step.state != StepState::Working
            || step.agent.is_some()
        {
            return;
        }
        let folder = match &step.draft.kind {
            StepKind::Write { .. } => step.folder.clone(),
            StepKind::Review { .. } | StepKind::Test => {
                step.folder.clone().filter(|_| record.has_copy())
            }
            StepKind::Read => branch.place.as_ref().map(|place| place.folder.clone()),
        };
        let Some(folder) = folder else {
            return;
        };
        // A failed reader can be sent directly back to Working, bypassing start_step.
        let advice = saved.advice_of(id, step);
        if step.draft.advice.is_some() && advice.is_none() {
            return fail_step(
                saved,
                id,
                step_id,
                "The advice is missing. Propose the step without advice or ask somebody else."
                    .into(),
            );
        }
        // The saved answer could have become unreadable since approval.
        if let Some(request) = advice
            && let Err(error) = self.advice(&saved.plan.project, request)
        {
            return fail_step(saved, id, step_id, error.to_string());
        }
        if !self.may_appoint(saved, &seat, now_ms)
            || !self.has_limits_left(&saved.plan.project, &step.draft.who, now_ms)
        {
            return;
        }
        let manager = branch.manager.as_ref().and_then(|it| it.agent.as_ref());
        let leader = manager.or(Some(&saved.plan.by));
        let appointment = Appointment {
            project: saved.plan.project.clone(),
            choice: step.draft.who.clone(),
            role: saved.role_of(step),
            name: format!("{id}-{step_id}"),
            directory: folder,
            leader: leader.and_then(|leader| leader.address.clone()),
            first: self.first_news(saved, &seat),
            goes_on_with: self.conversation_for(saved, id, step),
            seat,
        };
        self.appoint(appointment, now_ms);
    }

    /// What whoever does a step again goes on with. See [`Plan::again`].
    fn conversation_for(&self, saved: &SavedPlan, id: &BranchId, step: &Step) -> Option<Continued> {
        let (_, record) = saved.step(id, &step.draft.id)?;
        if record
            .correction
            .is_some_and(|it| it.chat == ChatChoice::New)
        {
            return None;
        }
        let plan = self.for_comments(&saved.plan);
        let same_chat = plan.again(id, step).same_chat.ok()?;
        Some(Continued {
            conversation: same_chat.conversation.to_owned(),
            message: new_in(self, saved, id, step)?,
        })
    }

    pub(super) fn could_not_seat(&mut self, seat: &Seat, reason: &str) {
        let Some(plan) = plan_of(seat) else {
            return;
        };
        let reason = format!("its agent could not be started: {reason}");
        self.change_plan_of(plan, |_, saved| match seat {
            Seat::Employee { branch, step, .. } => fail_step(saved, branch, step, reason),
            Seat::BranchManager { branch, .. } => {
                if let Some((branch, _)) = saved.branch_mut(branch) {
                    branch.state = BranchState::Failed { reason };
                }
            }
            Seat::ProjectManager => {}
        });
    }
}

impl SavedPlan {
    /// Puts an agent into its seat.
    pub(super) fn seat(&mut self, seat: &Seat, party: Option<Party>) {
        match seat {
            Seat::BranchManager { branch, .. } => {
                if let Some((branch, _)) = self.branch_mut(branch)
                    && let Some(manager) = &mut branch.manager
                {
                    manager.agent = party;
                }
            }
            Seat::Employee { branch, step, .. } => {
                if let Some((step, _)) = self.step_mut(branch, step) {
                    step.agent = party;
                }
            }
            Seat::ProjectManager => {}
        }
    }

    /// The agent in this seat is gone.
    pub(super) fn has_left(&mut self, seat: &Seat, end: End) {
        self.seat(seat, None);
        if let Some(talk) = self.talk_mut(seat) {
            talk.vacate();
        }
        if end == End::Lost {
            return;
        }
        match seat {
            Seat::Employee { branch, step, .. } => {
                let is_working = self
                    .step(branch, step)
                    .is_some_and(|(step, _)| step.state == StepState::Working);
                if is_working {
                    let reason = "its program ended before it was done".into();
                    fail_step(self, branch, step, reason);
                }
            }
            Seat::BranchManager { branch, .. } => {
                if let Some((branch, record)) = self.branch_mut(branch)
                    && branch.state == BranchState::Working
                    && !record.is_corrected()
                {
                    let reason = "its manager's program ended".into();
                    branch.state = BranchState::Failed { reason };
                }
            }
            Seat::ProjectManager => {}
        }
    }

    /// Whoever leads the plan is another one now, and has heard nothing.
    pub(super) fn ask_again_above(&mut self) {
        for record in self.branches.values_mut() {
            if let Some(question) = &mut record.talk.question {
                question.is_told = false;
            }
        }
    }
}
