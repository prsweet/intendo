//! What happens next in a branch and its steps. [`Core::advance`] asks every time,
//! so a job that was lost with an earlier hub is simply done again.

use std::path::PathBuf;

use agent_hub_client::{BranchId, BranchState, PlanId, PlanState, StepId};

use super::records::{SavedPlan, is_done, reviewed_by};
use super::{Core, Effect, Job, Ticket};

/// A job that is under way outside.
pub(super) struct Running {
    pub(super) plan: PlanId,
    pub(super) branch: BranchId,
    /// `None` for what concerns the whole branch.
    pub(super) step: Option<StepId>,
    pub(super) job: Job,
    /// Its result means nothing any more.
    pub(super) is_stopped: bool,
}

impl Core {
    /// Changes a plan, and has it saved if that changed anything.
    pub(super) fn change_plan_of<R>(
        &mut self,
        id: PlanId,
        change: impl FnOnce(&mut Core, &mut SavedPlan) -> R,
    ) -> Option<R> {
        let mut saved = self.plans.remove(&id)?;
        let before = saved.clone();
        let result = change(self, &mut saved);
        if saved != before {
            self.changed_plans.insert(id);
            self.has_changed = true;
        }
        self.plans.insert(id, saved);
        Some(result)
    }

    pub(super) fn advance_plans(&mut self, now_ms: u64) {
        self.stop_dead_checks();
        let active = self
            .plans
            .iter()
            .filter(|(_, saved)| saved.is_active())
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in active {
            self.change_plan_of(id, |core, saved| core.advance_plan(saved, now_ms));
        }
    }

    fn advance_plan(&mut self, saved: &mut SavedPlan, now_ms: u64) {
        if saved.plan.state == PlanState::Running {
            let branches = saved.plan.branches.iter();
            let branches = branches.map(|branch| branch.id.clone()).collect::<Vec<_>>();
            for id in branches {
                self.advance_branch(saved, &id, now_ms);
            }
            let is_over = saved.plan.branches.iter().all(|it| it.state.is_over());
            if is_over && saved.plan.change.is_none() {
                saved.plan.state = PlanState::Done;
            }
        }
        self.remove_leftovers(saved);
    }

    fn advance_branch(&mut self, saved: &mut SavedPlan, id: &BranchId, now_ms: u64) {
        self.unblock_branch(saved, id);
        let Some(branch) = saved.plan.branch(id).cloned() else {
            return;
        };
        if branch.state.is_over() || branch.state == BranchState::Waiting {
            return;
        }
        let Some(place) = branch.place.clone() else {
            if branch.state == BranchState::Working {
                self.start_branch_folder(saved, id);
            }
            return;
        };
        if saved.record(id).is_some_and(|record| record.is_merging) {
            let summary = match &branch.state {
                BranchState::Ready { summary } => summary.as_str(),
                _ => "",
            };
            let message = format!("{}\n\n{summary}", branch.title);
            let job = Job::Merge {
                branch: place,
                message,
            };
            if !self.has_job(saved.plan.id, id, None) {
                self.start_job(saved, id, None, job);
            }
            return;
        }
        self.appoint_manager(saved, id, now_ms);
        let mut steps = branch
            .steps
            .iter()
            .map(|step| step.draft.id.clone())
            .collect::<Vec<_>>();
        // Reviews first, so that work which waits for one does not wait for a free place.
        steps.sort_by_key(|step| branch.step(step).is_none_or(|it| reviewed_by(it).is_none()));
        for step in &steps {
            self.start_step(saved, id, step);
            self.make_step_folder(saved, id, step);
            self.hand_on(saved, id, step);
            self.appoint_employee(saved, id, step, now_ms);
        }
        if let Some((branch, _)) = saved.branch_mut(id)
            && branch.manager.is_none()
            && branch.state == BranchState::Working
            && !branch.steps.is_empty()
            && branch.steps.iter().all(is_done)
        {
            let answers = branch
                .steps
                .iter()
                .filter_map(|step| Some(format!("{}: {}", step.draft.title, step.state.answer()?)));
            branch.state = BranchState::Ready {
                summary: answers.collect::<Vec<_>>().join("\n\n"),
            };
        }
    }

    /// A branch begins when those that it builds on are there.
    fn unblock_branch(&mut self, saved: &mut SavedPlan, id: &BranchId) {
        let Some(branch) = saved.plan.branch(id) else {
            return;
        };
        if branch.state != BranchState::Waiting {
            return;
        }
        let states = branch
            .after
            .iter()
            .filter_map(|after| Some((after, &saved.plan.branch(after)?.state)))
            .collect::<Vec<_>>();
        let dropped = states
            .iter()
            .find(|(_, state)| **state == BranchState::Dropped)
            .map(|(after, _)| format!("it builds on {after}, which was dropped"));
        let is_free = states.iter().all(|(_, state)| {
            matches!(
                state,
                BranchState::Ready { .. } | BranchState::Merged { .. }
            )
        });
        if let Some((branch, _)) = saved.branch_mut(id) {
            if let Some(reason) = dropped {
                branch.state = BranchState::Failed { reason };
            } else if is_free {
                branch.state = BranchState::Working;
            }
        }
    }

    pub(super) fn has_job(&self, plan: PlanId, branch: &BranchId, step: Option<&StepId>) -> bool {
        self.jobs.values().any(|running| {
            running.plan == plan && running.branch == *branch && running.step.as_ref() == step
        })
    }

    pub(super) fn start_job(
        &mut self,
        saved: &SavedPlan,
        branch: &BranchId,
        step: Option<&StepId>,
        job: Job,
    ) -> Ticket {
        let ticket = self.next_ticket();
        self.jobs.insert(
            ticket,
            Running {
                plan: saved.plan.id,
                branch: branch.clone(),
                step: step.cloned(),
                job: job.clone(),
                is_stopped: false,
            },
        );
        self.effects.push(Effect::Do {
            ticket,
            root: saved.root.clone(),
            job,
        });
        self.has_changed = true;
        ticket
    }
}

pub(super) fn names_of(files: &[PathBuf]) -> String {
    let names = files.iter().map(|file| file.display().to_string());
    names.collect::<Vec<_>>().join(", ")
}
