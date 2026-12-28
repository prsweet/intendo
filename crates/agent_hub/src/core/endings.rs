//! Takes away the folders of what is over.

use agent_hub_client::{BranchId, PlanState};
use agent_worktrees::{Abandoned, BranchOwner, StepPlace};

use super::records::{Folder, Leftover, SavedPlan, is_done};
use super::{Core, Job};

impl Core {
    /// An earlier hub may have ended before it heard of a folder that it asked for,
    /// and what it was for may have been cancelled or dropped meanwhile.
    pub(super) fn remove_abandoned(&mut self) {
        let mut abandoned = Vec::new();
        for (plan, saved) in &self.plans {
            for branch in &saved.plan.branches {
                if saved.plan.state == PlanState::Running && !branch.state.is_over() {
                    continue;
                }
                let Some(folder) = saved
                    .record(&branch.id)
                    .and_then(|record| record.folder.as_ref())
                else {
                    continue;
                };
                let mut leftovers = saved.leftovers.iter().filter(|it| it.branch == branch.id);
                let target = if saved.is_try_out {
                    let Folder::Named(name) = folder else {
                        continue;
                    };
                    let Some(step) = branch.steps.first() else {
                        continue;
                    };
                    if leftovers.next().is_some() || *name != saved.try_out_folder() {
                        continue;
                    }
                    Abandoned::TryOut {
                        folder_name: name.clone(),
                        step: step.draft.id.0.clone(),
                    }
                } else if let Some(place) = leftovers.clone().find_map(|it| it.place.as_ref()) {
                    // The usual jobs already have the paths that made it into the plan.
                    let saved = leftovers
                        .filter_map(|it| Some(it.step.as_ref()?.folder.clone()))
                        .collect();
                    Abandoned::Steps {
                        branch: place.clone(),
                        saved,
                    }
                } else {
                    Abandoned::Branch(BranchOwner {
                        plan: *plan,
                        branch: branch.id.clone(),
                    })
                };
                abandoned.push((*plan, branch.id.clone(), Job::RemoveAbandoned(target)));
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
