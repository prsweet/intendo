//! What becomes of a job that is over.

use std::path::PathBuf;

use agent_hub_client::{Attempt, BranchId, BranchState, PlanState, StepId, StepState};
use agent_worktrees::{BroughtIn, Changed};

use super::handover::{check_again, check_failed, fail_step, set_stage};
use super::judging::{has_copied, outdated_tests};
use super::past::What;
use super::records::{
    Handover, Leftover, LeftoverStep, Needs, SAY_WHAT_IS_NEW, SavedPlan, Stage, reviews_of,
};
use super::run::{Running, names_of};
use super::seats::session_of;
use super::{Answer, Core, Done, Effect, Job, Ticket};

impl Core {
    /// A job is over. An error is what a person should read about it.
    pub fn done(&mut self, ticket: Ticket, result: Result<Done, String>, now_ms: u64) {
        let Some(running) = self.jobs.remove(&ticket) else {
            return;
        };
        if !running.is_stopped {
            self.change_plan_of(running.plan, |core, saved| {
                core.has_done(saved, ticket, running, result, now_ms);
            });
        }
        self.advance(now_ms);
    }

    fn has_done(
        &mut self,
        saved: &mut SavedPlan,
        ticket: Ticket,
        running: Running,
        result: Result<Done, String>,
        now_ms: u64,
    ) {
        let id = &running.branch;
        let is_running = saved.plan.state == PlanState::Running;
        match (&running.job, &running.step) {
            (Job::StartBranch { .. }, _) => self.has_branch_folder(saved, id, is_running, result),
            (Job::StartStep { branch, .. }, Some(step)) => {
                let branch = branch.clone();
                has_step_folder(saved, id, step, branch, is_running, result);
            }
            (Job::Copy { branch, before, .. }, Some(step)) => {
                let before = before.as_deref();
                has_copied(saved, id, step, Some(branch.clone()), before, result);
            }
            (Job::CopyProject { .. }, Some(step)) => {
                has_copied(saved, id, step, None, None, result);
            }
            (Job::TryMerge { .. }, _) => self.has_tried(saved, id, result, now_ms),
            (Job::Merge { .. }, _) => self.has_merged(saved, id, result, now_ms),
            (Job::Push { .. }, _) => self.has_pushed(saved, ticket, id, result),
            (Job::RemoveStep { .. } | Job::RemoveCopy { .. } | Job::RemoveBranch { .. }, step) => {
                match result {
                    // Nothing is left of it that a later hub would have to look for.
                    Ok(_) if step.is_none() || saved.is_try_out => {
                        if let Some((_, record)) = saved.branch_mut(id) {
                            record.folder = None;
                        }
                    }
                    Ok(_) => {}
                    Err(error) => log::error!("removing a folder of {id}: {error}"),
                }
                saved.leftovers.retain(|leftover| {
                    leftover.branch != *id
                        || leftover.step.as_ref().map(|it| &it.id) != step.as_ref()
                });
            }
            (Job::RemoveAbandoned(_), _) => match result {
                Ok(_) => {
                    if let Some((_, record)) = saved.branch_mut(id) {
                        record.folder = None;
                    }
                }
                Err(error) => log::warn!("removing abandoned folders of {id}: {error}"),
            },
            (job, Some(step)) => {
                let start = self.start_of(saved, id, step);
                has_handled(saved, id, step, job, result, (start, now_ms));
            }
            (_, None) => {}
        }
    }

    /// The start of whoever does a step now.
    pub(super) fn start_of(
        &self,
        saved: &SavedPlan,
        id: &BranchId,
        step: &StepId,
    ) -> Option<Ticket> {
        let address = saved.address_in(&saved.employee_seat(id, step))?;
        session_of(self.terminals.get(address)?)
    }

    fn has_branch_folder(
        &mut self,
        saved: &mut SavedPlan,
        id: &BranchId,
        is_running: bool,
        result: Result<Done, String>,
    ) {
        let Some((branch, _)) = saved.branch_mut(id) else {
            return;
        };
        match result {
            Ok(Done::BranchStarted(place)) => {
                if is_running && branch.place.is_none() && !branch.state.is_over() {
                    branch.place = Some(place);
                } else {
                    saved.leftovers.push(Leftover {
                        branch: id.clone(),
                        place: Some(place),
                        step: None,
                    });
                }
            }
            Err(reason) => branch.state = BranchState::Failed { reason },
            Ok(other) => log::error!("a folder for {id} came back as {other:?}"),
        }
    }

    fn has_pushed(
        &mut self,
        saved: &mut SavedPlan,
        ticket: Ticket,
        id: &BranchId,
        result: Result<Done, String>,
    ) {
        let answer = match result {
            Ok(Done::Pushed(pushed)) => {
                if let Some((branch, _)) = saved.branch_mut(id)
                    && let Some(place) = &mut branch.place
                {
                    place.pushed = Some(pushed);
                }
                Ok(Answer::Plan(saved.plan.clone()))
            }
            Ok(other) => Err(format!("the push came back as {other:?}")),
            Err(error) => Err(error),
        };
        self.effects.push(Effect::Answer(ticket, answer));
    }
}

fn has_step_folder(
    saved: &mut SavedPlan,
    id: &BranchId,
    step_id: &StepId,
    branch: agent_hub_client::BranchPlace,
    is_running: bool,
    result: Result<Done, String>,
) {
    match result {
        Ok(Done::StepStarted { place, conflicts }) => {
            let is_expected = is_running
                && saved.step(id, step_id).is_some_and(|(step, _)| {
                    step.state == StepState::Working && step.folder.is_none()
                });
            if !is_expected {
                saved.leftovers.push(Leftover {
                    branch: id.clone(),
                    place: Some(branch),
                    step: Some(LeftoverStep {
                        id: step_id.clone(),
                        folder: place.folder,
                        git_branch: Some(place.git_branch),
                    }),
                });
                return;
            }
            if let Some((step, record)) = saved.step_mut(id, step_id) {
                step.folder = Some(place.folder);
                record.git_branch = Some(place.git_branch);
                if !conflicts.is_empty() {
                    record.talk.letters.push(sort_out(&conflicts));
                }
            }
        }
        Err(reason) => fail_step(saved, id, step_id, reason),
        Ok(other) => log::error!("a folder for {step_id} came back as {other:?}"),
    }
}

fn sort_out(files: &[PathBuf]) -> String {
    format!(
        "Others changed the same lines as you. These files now have both versions, marked as git \
         marks them: {}. Sort them out so that both changes work.",
        names_of(files)
    )
}

/// A job on work that was handed in is over.
fn has_handled(
    saved: &mut SavedPlan,
    id: &BranchId,
    step_id: &StepId,
    job: &Job,
    result: Result<Done, String>,
    (start, now_ms): (Option<Ticket>, u64),
) {
    let Some((_, record)) = saved.step(id, step_id) else {
        return;
    };
    let Some(mut handover) = record.handover.clone() else {
        return;
    };
    let stage = match job {
        Job::Commit { .. } => Stage::Commit,
        Job::BringIn { .. } => Stage::BringIn,
        Job::Check { .. } => Stage::Check,
        Job::Accept { .. } => Stage::Accept,
        _ => return,
    };
    // It was handed in again or went back meanwhile.
    if handover.stage != stage {
        return;
    }
    // Another writer's changes can arrive after the program has stopped.
    if matches!(
        result,
        Ok(Done::BroughtIn(BroughtIn::Joined) | Done::Moved(BroughtIn::Joined))
    ) && let Some((_, record)) = saved.step_mut(id, step_id)
        && let Some(screen) = record.handover.as_mut().and_then(|it| it.screen.as_mut())
    {
        screen.joined = true;
    }
    match result {
        Ok(Done::Committed) => {
            let next = match handover.needs {
                Needs::CheckAndReviews | Needs::Reviews { .. } => Stage::BringIn,
                Needs::Nothing => Stage::Accept,
            };
            set_stage(saved, id, step_id, next);
        }
        Ok(Done::BroughtIn(BroughtIn::NothingNew | BroughtIn::Joined)) => {
            set_stage(saved, id, step_id, Stage::Check);
        }
        Ok(Done::Moved(BroughtIn::NothingNew | BroughtIn::Joined)) => {
            check_again(saved, id, step_id);
        }
        Ok(
            Done::BroughtIn(BroughtIn::Conflict(files)) | Done::Moved(BroughtIn::Conflict(files)),
        ) => {
            if let Some((step, record)) = saved.step_mut(id, step_id) {
                step.state = StepState::Working;
                record.take_back();
                record.talk.letters.push(format!(
                    "{} Then call `finish` again. {SAY_WHAT_IS_NEW}",
                    sort_out(&files)
                ));
            }
        }
        Ok(Done::Passed { tree }) => {
            if let Some((_, record)) = saved.step_mut(id, step_id)
                && let Some(handover) = &mut record.handover
            {
                handover.needs = Needs::Reviews { checked_tree: tree };
                handover.stage = Stage::Review;
            }
        }
        Ok(Done::Accepted {
            commit,
            unchanged,
            changed,
            in_branch,
            started_from,
        }) => {
            let revision = commit.clone().or(unchanged);
            if let Some(screen) = &mut handover.screen {
                screen.commit = revision.clone();
                screen.done_ms = now_ms;
            }
            let is_new = commit.is_some();
            let attempt = Attempt {
                commit,
                start: handover.start.or_else(|| start.map(|it| it.0)),
                done_ms: now_ms,
                correction: None,
            };
            let check = saved
                .step(id, step_id)
                .and_then(|(step, _)| step.draft.kind.check());
            let passed_at = if let (Needs::Reviews { .. }, Some(check), Some(commit)) =
                (&handover.needs, check, revision)
            {
                let what = What::Passed {
                    check: check.to_owned(),
                    commit,
                };
                let index = saved.past.len();
                saved.keep(now_ms, Some(id), Some(step_id), what);
                Some(index)
            } else {
                None
            };
            accepted(saved, id, step_id, handover, attempt, changed);
            if let Some((branch, record)) = saved.branch_mut(id) {
                record.passed_at = passed_at;
                if is_new {
                    record.changed = in_branch;
                }
                if let Some(place) = &mut branch.place {
                    place.started_from = started_from;
                }
            }
        }
        Err(error) if stage == Stage::Check => check_failed(saved, id, step_id, &error),
        Err(error) => fail_step(saved, id, step_id, error),
        Ok(other) => log::error!("work on {step_id} came back as {other:?}"),
    }
    // A check that passed puts it up for review right away.
    if let Some((step, record)) = saved.step_mut(id, step_id)
        && let Some(handover) = &record.handover
        && handover.stage == Stage::Review
    {
        step.state = StepState::InReview {
            answer: handover.answer.clone(),
        };
    }
}

/// The work is in the branch. Folder and agent are not needed any more.
fn accepted(
    saved: &mut SavedPlan,
    id: &BranchId,
    step_id: &StepId,
    handover: Handover,
    attempt: Attempt,
    changed: Vec<Changed>,
) {
    let Some(branch) = saved.plan.branch(id) else {
        return;
    };
    let reviews = reviews_of(branch, step_id);
    // What the user looks at line by line is not tried by somebody else again.
    let is_corrected = saved.record(id).is_some_and(|it| it.is_corrected());
    let outdated = match is_corrected {
        true => Vec::new(),
        false => outdated_tests(branch, step_id),
    };
    let place = branch.place.clone();
    let mut left = Vec::new();
    for review in reviews {
        if let Some((step, record)) = saved.step_mut(id, &review) {
            step.agent = None;
            record.talk.end();
            left.extend(LeftoverStep::of(step, record));
        }
    }
    for test in outdated {
        if let Some((test, _)) = saved.step_mut(id, &test) {
            test.state = StepState::Waiting;
        }
    }
    let Some((step, record)) = saved.step_mut(id, step_id) else {
        return;
    };
    step.agent = None;
    step.attempts.push(Attempt {
        correction: record.correction.take(),
        ..attempt
    });
    left.extend(LeftoverStep::of(step, record));
    let joined = std::mem::take(&mut record.joins);
    record.handover = None;
    record.is_told = false;
    record.changed.extend(changed);
    record.talk.end();
    step.state = if record.talk.letters.is_empty() {
        StepState::done(handover.answer)
    } else {
        record.talk.keep_said(handover.answer);
        StepState::Waiting
    };
    let leftovers = left.into_iter().map(|step| Leftover {
        branch: id.clone(),
        place: place.clone(),
        step: Some(step),
    });
    saved.leftovers.extend(leftovers);
    if let Some((branch, record)) = saved.branch_mut(id) {
        if let Some(screen) = handover.screen {
            branch.screens.push(screen);
        }
        record.last_writer = Some(step_id.clone());
        if joined {
            record.forget_obstacles();
        }
    }
}
