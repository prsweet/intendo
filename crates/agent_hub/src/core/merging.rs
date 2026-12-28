//! Merging a branch. The checks of its steps run on what that would result in first,
//! away from the project, so that it only gets what works together with what is there.

use std::collections::BTreeSet;
use std::path::PathBuf;

use agent_hub_client::{
    Branch, BranchId, BranchPlace, BranchState, Merging, Refusal, StepId, StepKind,
};
use agent_worktrees::MergeCommit;

use super::past::What;
use super::records::{Leftover, SavedPlan, is_done};
use super::run::names_of;
use super::{Core, Done, Effect, Job, Merge, Trial};

/// The check that a step was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepCheck {
    pub step: StepId,
    pub command: String,
}

/// How a merge begins.
pub(super) fn first_phase(branch: &Branch, is_unchecked: bool) -> Merging {
    match is_unchecked || checks_of(branch).is_empty() {
        true => Merging::Joining {
            onto: None,
            work: None,
        },
        false => Merging::Checking,
    }
}

/// Those of all steps, as each was only run before the steps after it.
fn checks_of(branch: &Branch) -> Vec<StepCheck> {
    let mut commands = BTreeSet::new();
    let checks = branch.steps.iter().filter(|step| is_done(step));
    let checks = checks.filter_map(|step| match &step.draft.kind {
        StepKind::Write { check: Some(check) } => commands.insert(check).then(|| StepCheck {
            step: step.draft.id.clone(),
            command: check.clone(),
        }),
        _ => None,
    });
    checks.collect()
}

pub(super) fn set_merging(saved: &mut SavedPlan, id: &BranchId, phase: Option<Merging>) {
    if let Some((branch, record)) = saved.branch_mut(id)
        && let BranchState::Ready { merging, .. } = &mut branch.state
    {
        record.tried_tree = None;
        *merging = phase;
    }
}

impl Core {
    /// Asked every time, so that a merge goes on after the hub was replaced.
    pub(super) fn go_on_merging(
        &mut self,
        saved: &mut SavedPlan,
        branch: &Branch,
        place: BranchPlace,
    ) {
        let id = &branch.id;
        let (BranchState::Ready { summary, merging }, Some(record)) =
            (&branch.state, saved.record(id))
        else {
            return;
        };
        let job = match merging {
            Some(Merging::Checking) => Job::TryMerge {
                branch: place,
                checks: checks_of(branch),
                passed: saved
                    .passed(record)
                    .map(|(check, commit)| (check.to_owned(), commit.to_owned())),
            },
            Some(Merging::Joining {
                onto: Some(_),
                work: None,
            }) => {
                return set_merging(saved, id, Some(Merging::Checking));
            }
            Some(Merging::Joining { onto, work }) => Job::Merge {
                branch: place,
                message: format!("{}\n\n{summary}", branch.title),
                checked: onto.clone().zip(work.clone()),
            },
            Some(Merging::Refused(_)) | None => return,
        };
        if !self.has_job(saved.plan.id, id, None) {
            self.start_job(saved, id, None, job);
        }
    }

    /// Checks can take long, for a merge that the user has thought better of.
    pub(super) fn stop_dead_trials(&mut self) {
        for (ticket, running) in &mut self.jobs {
            if !matches!(running.job, Job::TryMerge { .. }) || running.is_stopped {
                continue;
            }
            let saved = self.plans.get(&running.plan);
            let branch = saved.and_then(|saved| saved.plan.branch(&running.branch));
            if branch.and_then(Branch::merging) != Some(&Merging::Checking) {
                running.is_stopped = true;
                self.effects.push(Effect::Stop(*ticket));
            }
        }
    }

    pub(super) fn has_tried(
        &mut self,
        saved: &mut SavedPlan,
        id: &BranchId,
        result: Result<Done, String>,
        now_ms: u64,
    ) {
        match result {
            Ok(Done::Tried(Trial::NothingNew)) => {
                self.has_merged(saved, id, Ok(Done::Merged(Merge::Done(None))), now_ms);
            }
            Ok(Done::Tried(Trial::Passed { onto, work, tree })) => {
                set_merging(
                    saved,
                    id,
                    Some(Merging::Joining {
                        onto: Some(onto),
                        work: Some(work),
                    }),
                );
                if let Some((_, record)) = saved.branch_mut(id) {
                    record.tried_tree = Some(tree);
                }
            }
            Ok(Done::Tried(Trial::Conflict(files))) => self.conflicts(saved, id, files),
            Ok(Done::Tried(Trial::Failed { check, printed })) => {
                if let Some((_, record)) = saved.branch_mut(id) {
                    record.fails_joined_in = Some(check.step.clone());
                }
                let reason = format!(
                    "the check of `{}` does not pass on the branch together with what is in the \
                     project now",
                    check.step
                );
                self.refuse(saved, id, reason, Some(printed));
            }
            Ok(other) => self.refuse(saved, id, format!("it came back as {other:?}"), None),
            Err(error) => self.refuse(saved, id, error, None),
        }
    }

    pub(super) fn has_merged(
        &mut self,
        saved: &mut SavedPlan,
        id: &BranchId,
        result: Result<Done, String>,
        now_ms: u64,
    ) {
        match result {
            Ok(Done::Merged(Merge::Done(merged))) => {
                keep_merge(saved, id, merged.as_ref(), now_ms);
                let commit = merged.map(|merged| merged.commit);
                let place = saved
                    .plan
                    .branch(id)
                    .and_then(|branch| branch.place.as_ref());
                let into = place.map(|place| place.into.clone());
                let news = match (&commit, &into) {
                    (None, Some(target)) => {
                        format!("`{target}` already contains the work of `{id}`.")
                    }
                    (None, None) => format!("There was nothing new to merge for `{id}`."),
                    (Some(_), Some(target)) => format!("The user merged `{id}` into `{target}`."),
                    (Some(_), None) => format!("The user merged `{id}`."),
                };
                leave(saved, id, |summary| BranchState::Merged {
                    summary,
                    into,
                    commit,
                });
                self.user_did(&saved.plan.project, news);
            }
            Ok(Done::Merged(Merge::Conflict(files))) => self.conflicts(saved, id, files),
            Ok(Done::Merged(Merge::Moved)) => {
                let phase = saved.plan.branch(id).and_then(Branch::merging);
                if matches!(phase, Some(Merging::Joining { onto: Some(_), .. })) {
                    set_merging(saved, id, Some(Merging::Checking));
                }
            }
            Ok(other) => self.refuse(saved, id, format!("it came back as {other:?}"), None),
            Err(error) => self.refuse(saved, id, error, None),
        }
    }

    fn conflicts(&mut self, saved: &mut SavedPlan, id: &BranchId, files: Vec<PathBuf>) {
        let reason = format!(
            "the branch and the project both changed the same lines in {}",
            names_of(&files)
        );
        if let Some((_, record)) = saved.branch_mut(id) {
            record.conflicts = files;
        }
        self.refuse(saved, id, reason, None);
    }

    fn refuse(
        &mut self,
        saved: &mut SavedPlan,
        id: &BranchId,
        reason: String,
        printed: Option<String>,
    ) {
        let project = saved.plan.project.clone();
        let sentence = format!("The user wanted to merge `{id}`. Nothing was merged: {reason}.");
        self.user_did(&project, sentence);
        let refusal = Refusal { reason, printed };
        set_merging(saved, id, Some(Merging::Refused(refusal)));
    }
}

fn keep_merge(saved: &mut SavedPlan, id: &BranchId, merged: Option<&MergeCommit>, now_ms: u64) {
    let Some(branch) = saved.plan.branch(id) else {
        return;
    };
    let tried = saved
        .record(id)
        .and_then(|record| record.tried_tree.as_ref());
    let checked = merged.filter(|merged| Some(&merged.tree) == tried);
    if let Some(merged) = checked {
        for check in checks_of(branch) {
            let what = What::Passed {
                check: check.command,
                commit: merged.commit.clone(),
            };
            saved.keep(now_ms, Some(id), Some(&check.step), what);
        }
    }
    let commit = merged.map(|merged| merged.commit.clone());
    let is_checked = checked.is_some();
    saved.keep(now_ms, Some(id), None, What::Merged { commit, is_checked });
}

/// The branch is in the project, or there is nothing to merge. Nothing of it is needed
/// any more.
pub(super) fn leave(
    saved: &mut SavedPlan,
    id: &BranchId,
    ended: impl FnOnce(String) -> BranchState,
) {
    let Some((branch, record)) = saved.branch_mut(id) else {
        return;
    };
    let summary = match &mut branch.state {
        BranchState::Ready { summary, .. } => std::mem::take(summary),
        _ => String::new(),
    };
    branch.state = ended(summary);
    record.tried_tree = None;
    if let Some(manager) = &mut branch.manager {
        manager.agent = None;
    }
    for step in &mut branch.steps {
        step.agent = None;
        // Its copy goes with the folder of the branch.
        step.folder = None;
    }
    for step in record.steps.values_mut() {
        step.copy = None;
    }
    let place = branch.place.take();
    record.forget_obstacles();
    record.forget_changes();
    record.talk.end();
    if let Some(place) = place {
        saved.leftovers.push(Leftover {
            branch: id.clone(),
            place: Some(place),
            step: None,
        });
    }
}
