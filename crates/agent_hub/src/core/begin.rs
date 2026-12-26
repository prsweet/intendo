//! What a branch or a step needs before somebody can work on it: its turn and its
//! folder.

use agent_hub_client::{BranchId, BranchState, StepId, StepKind, StepState};

use super::handover::is_at_review;
use super::records::{SavedPlan, is_settled, reviewed_by};
use super::{Core, Job};

const LOOK_AGAIN: &str = "The work you reviewed was changed. Look at it again, and call \
                          `finish` with your answer and verdict.";

impl Core {
    pub(super) fn start_branch_folder(&mut self, saved: &mut SavedPlan, id: &BranchId) {
        if self.has_job(saved.plan.id, id, None) {
            return;
        }
        let name = match saved
            .record(id)
            .and_then(|record| record.folder_name.clone())
        {
            Some(name) => name,
            None => self.free_folder_name(saved, id),
        };
        let Some(branch) = saved.plan.branch(id) else {
            return;
        };
        let builds_on = branch
            .after
            .iter()
            .filter_map(|after| saved.plan.branch(after))
            .filter(|after| !after.state.is_over())
            .filter_map(|after| after.place.clone())
            .collect();
        let job = Job::StartBranch {
            name: name.clone(),
            from: branch.from.clone(),
            builds_on,
        };
        if let Some((_, record)) = saved.branch_mut(id) {
            record.folder_name = Some(name);
        }
        self.start_job(saved, id, None, job);
    }

    /// The id of the branch, unless a branch of another plan has its folder.
    fn free_folder_name(&self, saved: &SavedPlan, id: &BranchId) -> String {
        let is_taken = self.plans.values().any(|other| {
            other.plan.project == saved.plan.project
                && other.branches.get(id).is_some_and(|record| {
                    let is_open = other.plan.branch(id).is_some_and(|it| !it.state.is_over());
                    let is_left = other.leftovers.iter().any(|it| it.branch == *id);
                    record.folder_name.as_ref() == Some(&id.0) && (is_open || is_left)
                })
        });
        match is_taken {
            true => format!("{id}-{}", saved.plan.id),
            false => id.0.clone(),
        }
    }

    /// Lets a waiting step begin, as soon as it may.
    pub(super) fn start_step(&mut self, saved: &mut SavedPlan, id: &BranchId, step_id: &StepId) {
        let Some(branch) = saved.plan.branch(id) else {
            return;
        };
        let Some(step) = branch.step(step_id) else {
            return;
        };
        if branch.state != BranchState::Working
            || step.state != StepState::Waiting
            || !step
                .draft
                .after
                .iter()
                .all(|after| is_settled(branch, after))
            || saved.has_leftover(id, step_id)
            || self.has_job(saved.plan.id, id, Some(step_id))
        {
            return;
        }
        let is_free = match reviewed_by(step) {
            Some(reviewed) => is_at_review(saved, id, reviewed),
            None => {
                let working = branch.steps.iter();
                let working = working.filter(|it| it.state == StepState::Working);
                (working.count() as u64) < u64::from(branch.limit)
            }
        };
        if !is_free {
            return;
        }
        let writes = matches!(step.draft.kind, StepKind::Write { .. });
        // Whoever looked at it before looks again.
        let looks_again = step.agent.is_some();
        let needs_joining = saved.record(id).is_some_and(|record| {
            record.needs_joining() && !record.steps.values().any(|step| step.joins)
        });
        let joins = writes && needs_joining;
        let look_again = looks_again.then(|| {
            let said = match &step.draft.kind {
                StepKind::Review { reviews } => saved.told_by_manager(id, reviews),
                _ => String::new(),
            };
            format!("{LOOK_AGAIN}{said}")
        });
        if let Some((step, record)) = saved.step_mut(id, step_id) {
            step.state = StepState::Working;
            record.is_told = false;
            record.joins |= joins;
            record.talk.letters.extend(look_again);
        }
    }

    /// Asked every time, so that a folder is not forgotten when the hub is replaced
    /// while it is being made.
    pub(super) fn make_step_folder(
        &mut self,
        saved: &mut SavedPlan,
        id: &BranchId,
        step_id: &StepId,
    ) {
        let Some(branch) = saved.plan.branch(id) else {
            return;
        };
        let (Some((step, record)), Some(place)) = (saved.step(id, step_id), &branch.place) else {
            return;
        };
        if branch.state != BranchState::Working
            || step.state != StepState::Working
            || !matches!(step.draft.kind, StepKind::Write { .. })
            || step.folder.is_some()
            || saved.has_leftover(id, step_id)
            || self.has_job(saved.plan.id, id, Some(step_id))
        {
            return;
        }
        let job = Job::StartStep {
            bring_in: record.joins.then(|| place.into.clone()),
            branch: place.clone(),
            id: step_id.0.clone(),
        };
        self.start_job(saved, id, Some(step_id), job);
    }
}
