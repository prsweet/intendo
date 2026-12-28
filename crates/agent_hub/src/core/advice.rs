//! A question the user approved with a step. Only the employee gets the work.

use agent_hub_client::{
    Advice, AdviceStatus, Branch, BranchId, Outcome, Party, Plan, PlanState, RequestId, Step,
    StepDraft, StepId, StepState, TerminalId,
};
use anyhow::{Result, bail};

use super::handover::fail_step;
use super::{Core, SavedPlan};

impl SavedPlan {
    pub(super) fn advice_of(&self, branch: &BranchId, step: &Step) -> Option<RequestId> {
        let advice = step.draft.advice.as_ref()?;
        let asked = self
            .record(branch)
            .and_then(|record| record.steps.get(&step.draft.id))
            .and_then(|record| record.asked);
        advice.request(asked)
    }

    pub(crate) fn advice(&self) -> impl Iterator<Item = RequestId> {
        let current = self.plan.branches.iter().flat_map(move |branch| {
            branch
                .steps
                .iter()
                .filter_map(move |step| self.advice_of(&branch.id, step))
        });
        let proposed = self.plan.change.iter().flat_map(|change| &change.branches);
        current.chain(
            proposed
                .flat_map(|branch| &branch.steps)
                .filter_map(|draft| draft.advice.as_ref()?.request(None)),
        )
    }
}

impl Core {
    pub(super) fn check_branch_questions(branch: &Branch, steps: &[StepDraft]) -> Result<()> {
        for draft in steps {
            if matches!(draft.advice, Some(Advice::Ask { .. }))
                && branch.step(&draft.id).is_none_or(|old| old.draft != *draft)
            {
                bail!(
                    "Use `ask_manager` to ask the project manager to propose this question for the user's approval."
                );
            }
        }
        Ok(())
    }

    pub(super) fn check_advisers(
        &self,
        project: &str,
        by: &Party,
        branches: &[Branch],
        before: Option<&Plan>,
    ) -> Result<()> {
        for branch in branches.iter().filter(|branch| !branch.state.is_over()) {
            for step in &branch.steps {
                let Some(Advice::Ask {
                    chat,
                    name,
                    question,
                }) = &step.draft.advice
                else {
                    continue;
                };
                // An unrelated change can keep a step whose adviser has since left.
                if before
                    .and_then(|plan| plan.branch(&branch.id))
                    .and_then(|old| old.step(&step.draft.id))
                    .is_some_and(|old| old.draft == step.draft)
                {
                    continue;
                }
                if question.trim().is_empty() {
                    bail!("Give a question for {name} or leave out the advice.");
                }
                if by.address.as_ref() == Some(&chat.address) {
                    bail!("You can't ask yourself for advice. Choose another chat.");
                }
                self.check_chat(project, chat, name)?;
                if self
                    .terminals
                    .get(&chat.address)
                    .is_none_or(|terminal| terminal.party().name != *name)
                {
                    bail!(
                        "The chat at {} has changed names. Check `list_agents` and propose it again.",
                        chat.address
                    );
                }
            }
        }
        Ok(())
    }

    pub(super) fn check_chat(&self, project: &str, chat: &TerminalId, name: &str) -> Result<()> {
        let address = &chat.address;
        let Some(terminal) = self.terminals.get(address).filter(|terminal| {
            terminal.record.created_ms == chat.created_ms
                && terminal.project.as_deref() == Some(project)
                && self.is_running_agent(terminal)
        }) else {
            bail!("The original chat with {name} is no longer running in this project.");
        };
        if self.seat_of(address).is_some() || self.labelled_seat(terminal).is_some() {
            bail!("{name} has a role in a plan. Choose a chat outside the plan.");
        }
        if !self.has_tools(address) {
            bail!("{name} does not have Intendo's tools to answer.");
        }
        Ok(())
    }

    pub(super) fn waits_for_advice(&self, saved: &SavedPlan, branch: &Branch) -> bool {
        branch.steps.iter().any(|step| {
            saved
                .advice_of(&branch.id, step)
                .and_then(|id| self.request(id))
                .is_some_and(|request| request.outcome.is_open())
        })
    }

    pub(super) fn has_advice(
        &mut self,
        saved: &mut SavedPlan,
        branch: &BranchId,
        id: &StepId,
        now_ms: u64,
    ) -> bool {
        let Some((step, record)) = saved.step(branch, id) else {
            return false;
        };
        let Some(Advice::Ask {
            chat,
            name,
            question,
        }) = &step.draft.advice
        else {
            return true;
        };
        let result = if let Some(request) = record.asked {
            match self.request(request).map(|request| &request.outcome) {
                Some(Outcome::Waiting | Outcome::Working) => return false,
                Some(Outcome::Answered { text, .. }) if !text.trim().is_empty() => return true,
                Some(Outcome::Failed { reason }) => Err(reason.clone()),
                _ => Err(format!("{name} gave no answer.")),
            }
        } else {
            // On restart the terminals can be known before their tools reconnect.
            if !self.has_tools(&chat.address) && now_ms < self.judge_from_ms {
                self.wake_at(self.judge_from_ms);
                return false;
            }
            let task = format!(
                "{} will do the step “{}”. Answer in words only and leave the files unchanged.\n\n{question}",
                step.draft.who.name(),
                step.draft.title
            );
            self.check_chat(&saved.plan.project, chat, name)
                .and_then(|()| self.ask_for_step(&saved.plan, &chat.address, &task, now_ms))
                .map_err(|error| error.to_string())
        };
        match result {
            Ok(request) => {
                if let Some((_, record)) = saved.step_mut(branch, id) {
                    record.asked = Some(request);
                }
            }
            Err(reason) => {
                let reason = format!(
                    "{}. Propose the step without advice or ask somebody else.",
                    reason.trim_end_matches('.')
                );
                fail_step(saved, branch, id, reason);
            }
        }
        false
    }

    /// A change may have removed the whole branch, including its private record.
    pub(super) fn withdraw_questions(&mut self, now_ms: u64) {
        let withdrawn = self
            .requests
            .values()
            .filter_map(|saved| {
                let plan = saved.from_plan?;
                let request = &saved.request;
                if !request.outcome.is_open() {
                    return None;
                }
                let wanted = self.plans.get(&plan).is_some_and(|plan| {
                    plan.plan.state == PlanState::Running
                        && plan.plan.branches.iter().any(|branch| {
                            !branch.state.is_over()
                                && branch.steps.iter().any(|step| {
                                    step.state == StepState::Waiting
                                        && plan.advice_of(&branch.id, step) == Some(request.id)
                                })
                        })
                });
                (!wanted).then_some(request.id)
            })
            .collect::<Vec<_>>();
        for request in withdrawn {
            self.finish_request(
                request,
                Outcome::Failed {
                    reason: "The plan no longer needs this advice.".into(),
                },
                now_ms,
            );
        }
    }

    pub(super) fn show_advice(&self, saved: &SavedPlan, plan: &mut Plan) {
        for branch in &mut plan.branches {
            for step in &mut branch.steps {
                let Some(request) = saved
                    .advice_of(&branch.id, step)
                    .and_then(|id| self.request(id))
                else {
                    continue;
                };
                step.advice_status = match &request.outcome {
                    Outcome::Waiting | Outcome::Working => Some(AdviceStatus::Waiting),
                    Outcome::Answered { .. } => Some(AdviceStatus::Answered(request.id)),
                    _ => None,
                };
            }
        }
    }
}
