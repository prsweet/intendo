//! What becomes of a job that is over.

use std::path::PathBuf;

use agent_hub_client::{BranchId, BranchState, PlanState, StepId, StepState};
use agent_worktrees::BroughtIn;

use super::handover::{check_failed, fail_step, set_stage};
use super::records::{Handover, Leftover, LeftoverStep, Needs, SavedPlan, Stage, reviews_of};
use super::run::{Running, names_of};
use super::{Answer, Core, Done, Effect, Job, Merge, Ticket};

impl Core {
    /// A job is over. An error is what a person should read about it.
    pub fn done(&mut self, ticket: Ticket, result: Result<Done, String>, now_ms: u64) {
        let Some(running) = self.jobs.remove(&ticket) else {
            return;
        };
        if !running.is_stopped {
            self.change_plan_of(running.plan, |core, saved| {
                core.has_done(saved, ticket, running, result);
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
    ) {
        let id = &running.branch;
        let is_running = saved.plan.state == PlanState::Running;
        match (&running.job, &running.step) {
            (Job::StartBranch { .. }, _) => self.has_branch_folder(saved, id, is_running, result),
            (Job::StartStep { branch, .. }, Some(step)) => {
                let branch = branch.clone();
                has_step_folder(saved, id, step, branch, is_running, result);
            }
            (Job::Merge { .. }, _) => self.has_merged(saved, ticket, id, result),
            (Job::Push { .. }, _) => self.has_pushed(saved, ticket, id, result),
            (Job::RemoveStep { .. } | Job::RemoveBranch { .. }, step) => {
                if let Err(error) = result {
                    log::error!("removing a folder of {id}: {error}");
                }
                saved.leftovers.retain(|leftover| {
                    leftover.branch != *id
                        || leftover.step.as_ref().map(|it| &it.id) != step.as_ref()
                });
            }
            (Job::RemoveAbandoned { name, .. }, _) => {
                if let Err(error) = result {
                    log::warn!("removing the folder {name} of {id}: {error}");
                }
            }
            (job, Some(step)) => has_handled(saved, id, step, job, result),
            (_, None) => {}
        }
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
                        place,
                        step: None,
                    });
                }
            }
            Err(reason) => branch.state = BranchState::Failed { reason },
            Ok(other) => log::error!("a folder for {id} came back as {other:?}"),
        }
    }

    fn has_merged(
        &mut self,
        saved: &mut SavedPlan,
        ticket: Ticket,
        id: &BranchId,
        result: Result<Done, String>,
    ) {
        let answer = match result {
            Ok(Done::Merged(Merge::Done(commit))) => {
                merged(saved, id, commit);
                let project = saved.plan.project.clone();
                self.user_did(&project, format!("The user merged `{id}`."));
                Ok(())
            }
            Ok(Done::Merged(Merge::Conflict(files))) => {
                let names = names_of(&files);
                if let Some((_, record)) = saved.branch_mut(id) {
                    record.conflicts = files;
                }
                Err(format!(
                    "nothing was merged: the branch and yours both changed the same lines in \
                     {names}. Send it back to have that sorted out"
                ))
            }
            Ok(other) => Err(format!("the merge came back as {other:?}")),
            Err(error) => Err(error),
        };
        if let Some((_, record)) = saved.branch_mut(id) {
            record.is_merging = false;
        }
        let answer = answer.map(|()| Answer::Plan(saved.plan.clone()));
        self.effects.push(Effect::Answer(ticket, answer));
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
                    place: branch,
                    step: Some(LeftoverStep {
                        id: step_id.clone(),
                        folder: place.folder,
                        git_branch: place.git_branch,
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
) {
    let Some((_, record)) = saved.step(id, step_id) else {
        return;
    };
    let Some(handover) = record.handover.clone() else {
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
    match result {
        Ok(Done::Committed) => {
            let next = match handover.needs {
                Needs::CheckAndReviews => Stage::BringIn,
                Needs::Nothing => Stage::Accept,
            };
            set_stage(saved, id, step_id, next);
        }
        Ok(Done::BroughtIn(BroughtIn::NothingNew | BroughtIn::Joined)) => {
            set_stage(saved, id, step_id, Stage::Check);
        }
        Ok(Done::Moved(BroughtIn::NothingNew | BroughtIn::Joined)) => {
            let next = match handover.needs {
                Needs::CheckAndReviews => Stage::Check,
                Needs::Nothing => Stage::Accept,
            };
            set_stage(saved, id, step_id, next);
        }
        Ok(
            Done::BroughtIn(BroughtIn::Conflict(files)) | Done::Moved(BroughtIn::Conflict(files)),
        ) => {
            if let Some((step, record)) = saved.step_mut(id, step_id) {
                step.state = StepState::Working;
                record.handover = None;
                record
                    .talk
                    .letters
                    .push(format!("{} Then call `finish` again.", sort_out(&files)));
            }
        }
        Ok(Done::Passed) => set_stage(saved, id, step_id, Stage::Review),
        Ok(Done::Accepted(commit)) => accepted(saved, id, step_id, handover, commit),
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
    commit: Option<String>,
) {
    let Some(branch) = saved.plan.branch(id) else {
        return;
    };
    let reviews = reviews_of(branch, step_id);
    let place = branch.place.clone();
    for review in reviews {
        if let Some((step, record)) = saved.step_mut(id, &review) {
            step.agent = None;
            record.talk = Default::default();
        }
    }
    let Some((step, record)) = saved.step_mut(id, step_id) else {
        return;
    };
    step.state = StepState::Done {
        answer: handover.answer,
    };
    step.agent = None;
    step.commit = commit.or(step.commit.take());
    let folder = step.folder.take();
    let git_branch = record.git_branch.take();
    let joined = record.joins;
    record.joins = false;
    record.handover = None;
    record.is_told = false;
    record.talk = Default::default();
    if let (Some(place), Some(folder), Some(git_branch)) = (place, folder, git_branch) {
        saved.leftovers.push(Leftover {
            branch: id.clone(),
            place,
            step: Some(LeftoverStep {
                id: step_id.clone(),
                folder,
                git_branch,
            }),
        });
    }
    if let Some((_, record)) = saved.branch_mut(id) {
        record.last_writer = Some(step_id.clone());
        if joined {
            record.conflicts.clear();
        }
    }
}

/// The branch is in the project. Nothing of it is needed any more.
fn merged(saved: &mut SavedPlan, id: &BranchId, commit: Option<String>) {
    let Some((branch, record)) = saved.branch_mut(id) else {
        return;
    };
    let summary = match &mut branch.state {
        BranchState::Ready { summary } => std::mem::take(summary),
        _ => String::new(),
    };
    branch.state = BranchState::Merged { summary, commit };
    if let Some(manager) = &mut branch.manager {
        manager.agent = None;
    }
    for step in &mut branch.steps {
        step.agent = None;
    }
    let place = branch.place.take();
    record.conflicts.clear();
    record.talk = Default::default();
    if let Some(place) = place {
        saved.leftovers.push(Leftover {
            branch: id.clone(),
            place,
            step: None,
        });
    }
}
