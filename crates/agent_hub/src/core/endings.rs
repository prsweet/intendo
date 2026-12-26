//! Takes away the folders of what is over.

use std::collections::BTreeSet;

use agent_hub_client::{Branch, BranchId, PlanState};
use agent_worktrees::{StepPlace, name_of_copy};

use super::records::{Leftover, SavedPlan, is_done};
use super::{Core, Job};

/// What `agent_worktrees` calls the folder of a branch itself.
const BRANCH_FOLDER: &str = "branch";

impl Core {
    /// An earlier hub may have ended before it heard of a folder that it asked for,
    /// and what it was for may have been cancelled or dropped meanwhile.
    pub(super) fn remove_abandoned(&mut self) {
        let is_open = |saved: &SavedPlan, branch: &Branch| {
            saved.plan.state == PlanState::Running && !branch.state.is_over()
        };
        let mut used = BTreeSet::new();
        for saved in self.plans.values() {
            for (id, record) in &saved.branches {
                let is_used = saved.plan.branch(id).is_some_and(|it| is_open(saved, it));
                if is_used && let Some(name) = &record.folder_name {
                    used.insert((saved.plan.project.clone(), name.clone()));
                }
            }
        }
        let mut abandoned = Vec::new();
        for (plan, saved) in &self.plans {
            for branch in saved.plan.branches.iter().filter(|it| !is_open(saved, it)) {
                let record = saved.record(&branch.id);
                let Some(folder_name) = record.and_then(|it| it.folder_name.clone()) else {
                    continue;
                };
                if used.contains(&(saved.plan.project.clone(), folder_name.clone())) {
                    continue;
                }
                let steps = branch
                    .steps
                    .iter()
                    .map(|step| match step.draft.kind.judges() {
                        true => name_of_copy(&step.draft.id.0),
                        false => step.draft.id.0.clone(),
                    });
                // The folder of the branch goes last, as the others are beside it.
                for name in steps.chain([BRANCH_FOLDER.to_owned()]) {
                    let job = Job::RemoveAbandoned {
                        folder_name: folder_name.clone(),
                        name,
                    };
                    abandoned.push((*plan, branch.id.clone(), job));
                }
            }
        }
        for (plan, branch, job) in abandoned {
            self.change_plan_of(plan, |core, saved| {
                core.start_job(saved, &branch, None, job);
            });
        }
    }

    /// The folder of a step that is done, before it is removed.
    pub(super) fn free_folder(&self, saved: &SavedPlan, id: &BranchId) -> Option<StepPlace> {
        let leftovers = saved.leftovers.iter().filter(|it| it.branch == *id);
        leftovers
            .filter(|leftover| {
                leftover.step.as_ref().is_some_and(|step| {
                    let is_done = saved.step(id, &step.id).is_some_and(|(it, _)| is_done(it));
                    is_done && !self.has_job(saved.plan.id, id, Some(&step.id))
                })
            })
            .filter_map(Leftover::place)
            .find(|place| !self.is_taken_over(place))
    }

    fn is_taken_over(&self, place: &StepPlace) -> bool {
        self.jobs.values().any(|running| {
            matches!(&running.job, Job::StartStep { goes_on_in: Some(it), .. } if it == place)
        })
    }

    pub(super) fn remove_leftovers(&mut self, saved: &mut SavedPlan) {
        for leftover in saved.leftovers.clone() {
            let id = &leftover.branch;
            let step = leftover.step.as_ref().map(|step| &step.id);
            let is_busy = match step {
                Some(step) => {
                    self.has_job(saved.plan.id, id, Some(step))
                        || leftover.place().is_some_and(|it| self.is_taken_over(&it))
                }
                // The folders of its steps go first.
                None => {
                    self.jobs
                        .values()
                        .any(|it| it.plan == saved.plan.id && it.branch == *id)
                        || saved
                            .leftovers
                            .iter()
                            .any(|it| it.branch == *id && it.step.is_some())
                }
            };
            if is_busy || self.is_somebody_leaving(saved, id) {
                continue;
            }
            if let Some(job) = leftover.removal() {
                self.start_job(saved, id, step, job);
            }
        }
    }
}
