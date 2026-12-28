//! Work that was handed in, on its way into the branch: committed, joined with what
//! is new, checked, reviewed.

use agent_hub_client::{BranchId, Seat, StepId, StepKind, StepState};
use agent_worktrees::StepPlace;

use super::records::{Needs, SAY_WHAT_IS_NEW, SavedPlan, Stage, is_done, reviewed_by, reviews_of};
use super::{Core, Effect, Job};

/// How often work is sent back before its step counts as failed.
pub(super) const RETURN_LIMIT: u32 = 4;

impl Core {
    /// A check can take a quarter of an hour, for work that was dropped meanwhile.
    pub(super) fn stop_dead_checks(&mut self) {
        for (ticket, running) in &mut self.jobs {
            let (Job::Check { .. }, Some(step)) = (&running.job, &running.step) else {
                continue;
            };
            let is_wanted = self.plans.get(&running.plan).is_some_and(|saved| {
                let record = saved.step(&running.branch, step);
                record.is_some_and(|(_, record)| {
                    let handover = record.handover.as_ref();
                    handover.is_some_and(|handover| handover.stage == Stage::Check)
                })
            });
            if !is_wanted && !running.is_stopped {
                running.is_stopped = true;
                self.effects.push(Effect::Stop(*ticket));
            }
        }
    }

    /// Whether the folder that this agent writes in is being checked. What it changed
    /// now would be taken back with what the check leaves behind.
    pub(super) fn is_being_checked(&self, address: &str) -> bool {
        let Some(Seat::Employee { plan, branch, step }) = self.seat_of(address) else {
            return false;
        };
        self.jobs.values().any(|running| {
            matches!(running.job, Job::Check { .. })
                && running.plan == plan
                && running.branch == branch
                && running.step.as_ref() == Some(&step)
        })
    }

    /// Does the next thing with work that was handed in.
    pub(super) fn hand_on(&mut self, saved: &mut SavedPlan, id: &BranchId, step_id: &StepId) {
        let Some(branch) = saved.plan.branch(id) else {
            return;
        };
        let (Some((step, record)), Some(place)) = (saved.step(id, step_id), &branch.place) else {
            return;
        };
        let (Some(handover), Some(folder), Some(git_branch)) =
            (&record.handover, &step.folder, &record.git_branch)
        else {
            return;
        };
        if self.has_job(saved.plan.id, id, Some(step_id)) {
            return;
        }
        let job = match handover.stage {
            Stage::Commit => Some(Job::Commit {
                folder: folder.clone(),
                message: step.draft.title.clone(),
            }),
            Stage::BringIn => Some(Job::BringIn {
                folder: folder.clone(),
                git_branch: place.git_branch.clone(),
            }),
            Stage::Check => match &step.draft.kind {
                StepKind::Write {
                    check: Some(command),
                } => Some(Job::Check {
                    folder: folder.clone(),
                    command: command.clone(),
                }),
                _ => return self.to_review(saved, id, step_id),
            },
            Stage::Review => return self.judge_reviews(saved, id, step_id),
            // One at a time: each has to have what the one before it added.
            Stage::Accept => {
                let checked_tree = match &handover.needs {
                    Needs::Reviews { checked_tree } => Some(checked_tree.clone()),
                    // Older plans could reach acceptance without keeping what was checked.
                    Needs::CheckAndReviews if step.draft.kind.check().is_some() => {
                        return check_again(saved, id, step_id);
                    }
                    Needs::CheckAndReviews | Needs::Nothing => None,
                };
                let is_busy = self.jobs.values().any(|running| {
                    running.plan == saved.plan.id
                        && running.branch == *id
                        && matches!(running.job, Job::Accept { .. })
                });
                (!is_busy).then(|| Job::Accept {
                    checked_tree,
                    branch: place.clone(),
                    step: StepPlace {
                        folder: folder.clone(),
                        git_branch: git_branch.clone(),
                    },
                    message: step.draft.title.clone(),
                })
            }
        };
        if let Some(job) = job {
            self.start_job(saved, id, Some(step_id), job);
        }
    }

    fn to_review(&mut self, saved: &mut SavedPlan, id: &BranchId, step_id: &StepId) {
        set_stage(saved, id, step_id, Stage::Review);
        if let Some((step, record)) = saved.step_mut(id, step_id)
            && let Some(handover) = &record.handover
        {
            step.state = StepState::InReview {
                answer: handover.answer.clone(),
            };
        }
    }

    fn judge_reviews(&mut self, saved: &mut SavedPlan, id: &BranchId, step_id: &StepId) {
        let Some(branch) = saved.plan.branch(id) else {
            return;
        };
        let reviews = reviews_of(branch, step_id);
        let all_done = reviews
            .iter()
            .all(|review| branch.step(review).is_some_and(is_done));
        if !all_done {
            return;
        }
        let findings = reviews
            .iter()
            .filter_map(|review| {
                let review = branch.step(review)?;
                Some(format!(
                    "{}:\n{}",
                    review.draft.title,
                    review.state.found()?
                ))
            })
            .collect::<Vec<_>>();
        if findings.is_empty() {
            return set_stage(saved, id, step_id, Stage::Accept);
        }
        let findings = findings.join("\n\n");
        send_back(
            saved,
            id,
            step_id,
            &format!("A review wants changes.\n\n{findings}"),
        );
    }
}

pub(super) fn check_again(saved: &mut SavedPlan, id: &BranchId, step_id: &StepId) {
    let Some((step, record)) = saved.step_mut(id, step_id) else {
        return;
    };
    let Some(handover) = &mut record.handover else {
        return;
    };
    if handover.needs == Needs::Nothing {
        return;
    }
    handover.needs = Needs::CheckAndReviews;
    handover.stage = Stage::Check;
    step.state = StepState::Checking;
    if let Some((branch, _)) = saved.branch_mut(id) {
        for review in &mut branch.steps {
            // An earlier attempt can have reviews that sat this one out.
            if reviewed_by(review) == Some(step_id) && review.folder.is_some() {
                review.state = StepState::Waiting;
            }
        }
    }
}

pub(super) fn is_at_review(saved: &SavedPlan, branch: &BranchId, step: &StepId) -> bool {
    saved.step(branch, step).is_some_and(|(_, record)| {
        let handover = record.handover.as_ref();
        handover.is_some_and(|handover| handover.stage == Stage::Review)
    })
}

pub(super) fn set_stage(saved: &mut SavedPlan, branch: &BranchId, step: &StepId, stage: Stage) {
    if let Some((_, record)) = saved.step_mut(branch, step)
        && let Some(handover) = &mut record.handover
    {
        handover.stage = stage;
    }
}

pub(super) fn fail_step(saved: &mut SavedPlan, branch: &BranchId, step: &StepId, reason: String) {
    if let Some((step, record)) = saved.step_mut(branch, step) {
        step.state = StepState::Failed { reason };
        record.take_back();
        record.is_told = false;
    }
    // Now there is something to decide, for whoever leads the branch.
    if let Some((_, record)) = saved.branch_mut(branch) {
        record.corrected = None;
    }
}

/// A check that fails the same way again may itself be what is wrong, which only
/// the manager can change.
pub(super) fn check_failed(saved: &mut SavedPlan, id: &BranchId, step_id: &StepId, error: &str) {
    // Durations and the like differ from run to run.
    let printed: String = error.chars().filter(|it| !it.is_ascii_digit()).collect();
    let manager = saved.manager_seat(id);
    let Some((_, record)) = saved.step_mut(id, step_id) else {
        return;
    };
    let before = record.failed_checks.iter().filter(|it| **it == printed);
    let is_second_time = before.count() == 1;
    record.failed_checks.push(printed);
    let has_manager = saved.plan.branch(id).is_some_and(|it| it.manager.is_some());
    if is_second_time
        && has_manager
        && let Some(talk) = saved.talk_mut(&manager)
    {
        talk.letters.push(format!(
            "The check of step `{step_id}` has failed twice with the same output. It runs on the \
             committed work. The check itself may be wrong: if so, change the step with \
             `plan_branch`.\n\n{error}"
        ));
    }
    let found = format!(
        "The check did not pass. It ran on your work as Intendo committed it, so `git diff` \
         shows nothing by now.\n\n{error}"
    );
    send_back(saved, id, step_id, &found);
}

/// Work goes back to whoever made it, with what was found.
pub(super) fn send_back(saved: &mut SavedPlan, id: &BranchId, step_id: &StepId, found: &str) {
    let Some(branch) = saved.plan.branch(id) else {
        return;
    };
    for review in reviews_of(branch, step_id) {
        if let Some((step, _)) = saved.step_mut(id, &review) {
            step.state = StepState::Waiting;
        }
    }
    let Some((step, record)) = saved.step_mut(id, step_id) else {
        return;
    };
    step.returned += 1;
    if step.returned >= RETURN_LIMIT {
        let reason = format!("it was sent back {RETURN_LIMIT} times. The last time:\n\n{found}");
        return fail_step(saved, id, step_id, reason);
    }
    step.state = StepState::Working;
    record.take_back();
    record.talk.is_reminded = false;
    record.talk.letters.push(format!(
        "{found}\n\nSort it out, then call `finish` again. {SAY_WHAT_IS_NEW}"
    ));
}
