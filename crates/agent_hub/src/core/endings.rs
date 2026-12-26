//! Takes away the folders of what is over.

use std::collections::BTreeSet;

use agent_hub_client::{Branch, PlanState};

use super::records::SavedPlan;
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
                let steps = branch.steps.iter().map(|step| step.draft.id.0.clone());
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

    pub(super) fn remove_leftovers(&mut self, saved: &mut SavedPlan) {
        for leftover in saved.leftovers.clone() {
            let id = &leftover.branch;
            let step = leftover.step.as_ref().map(|step| &step.id);
            let is_busy = match step {
                Some(step) => self.has_job(saved.plan.id, id, Some(step)),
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
            let branch = leftover.place.clone();
            let job = match &leftover.step {
                Some(step) => Job::RemoveStep {
                    branch,
                    step: step.place(),
                },
                None => Job::RemoveBranch { branch },
            };
            self.start_job(saved, id, step, job);
        }
    }
}
