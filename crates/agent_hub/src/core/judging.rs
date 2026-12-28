//! Steps that judge what others made: the copy of the work that they do it in, and what
//! they are told about it.

use agent_hub_client::{
    Branch, BranchId, BranchPlace, BranchState, Step, StepDraft, StepId, StepKind,
};
use agent_hub_client::{StepState, Verdict};
use agent_worktrees::Changed;

use super::changed::{SHOWN_AT_MOST, what_changed};
use super::handover::fail_step;
use super::records::{CopyOfWork, Leftover, LeftoverStep, SavedPlan, StepRecord, comes_after};
use super::{Core, Done, Job};

const HAND_IN: &str = "Call `finish` with what you found and the verdict `good` or \
                       `needs_changes`.";

impl StepRecord {
    /// Whether whoever judges the work has it before them as it is now.
    pub(super) fn has_copy(&self) -> bool {
        self.copy.as_ref().is_some_and(|copy| !copy.is_old)
    }
}

impl Core {
    /// Asked every time, as for the folder of a step that writes.
    pub(super) fn copy_work(&mut self, saved: &mut SavedPlan, id: &BranchId, step_id: &StepId) {
        let Some(branch) = saved.plan.branch(id) else {
            return;
        };
        let (Some((step, record)), Some(place)) = (saved.step(id, step_id), &branch.place) else {
            return;
        };
        if branch.state != BranchState::Working
            || step.state != StepState::Working
            || record.has_copy()
            || saved.has_leftover(id, step_id)
            || self.has_job(saved.plan.id, id, Some(step_id))
        {
            return;
        }
        let work = match &step.draft.kind {
            StepKind::Review { reviews } => branch.step(reviews).and_then(|it| it.folder.clone()),
            StepKind::Test => Some(place.folder.clone()),
            StepKind::Write { .. } | StepKind::Read => None,
        };
        let Some(work) = work else {
            return;
        };
        let job = Job::Copy {
            branch: place.clone(),
            id: step_id.0.clone(),
            work,
            before: record.copy.as_ref().map(|copy| copy.commit.clone()),
        };
        self.start_job(saved, id, Some(step_id), job);
    }
}

pub(super) fn has_copied(
    saved: &mut SavedPlan,
    id: &BranchId,
    step_id: &StepId,
    place: Option<BranchPlace>,
    before: Option<&str>,
    result: Result<Done, String>,
) {
    let (copy, changed, since) = match result {
        Ok(Done::Copied {
            copy,
            changed,
            since,
        }) => (copy, changed, since),
        Err(reason) => return fail_step(saved, id, step_id, reason),
        Ok(other) => return log::error!("a copy for {step_id} came back as {other:?}"),
    };
    let is_open = saved.plan.branch(id).is_some_and(|it| !it.state.is_over());
    let is_wanted = saved.step(id, step_id).is_some_and(|(step, _)| {
        is_open && (step.state == StepState::Working || step.folder.is_some())
    });
    let heard = saved.told_about(id, step_id);
    let Some((step, record)) = saved.step_mut(id, step_id).filter(|_| is_wanted) else {
        return saved.leftovers.push(Leftover {
            branch: id.clone(),
            place,
            step: Some(LeftoverStep {
                id: step_id.clone(),
                folder: copy.folder,
                git_branch: None,
            }),
        });
    };
    if let Some(before) = before.filter(|_| record.talk.has_begun) {
        let news = look_again(before, &copy.commit, &since);
        let letter = [Some(news), heard, Some(HAND_IN.to_owned())];
        let letter = letter.into_iter().flatten().collect::<Vec<_>>();
        record.talk.letters.push(letter.join("\n\n"));
    }
    step.folder = Some(copy.folder);
    record.copy = Some(CopyOfWork {
        commit: copy.commit,
        started_from: copy.started_from,
        changed,
        is_old: false,
    });
}

/// `since`: what is different from the commit `before`, which was judged last time.
fn look_again(before: &str, commit: &str, since: &[Changed]) -> String {
    if before == commit {
        return "Look at the work again. It is as it was.".to_owned();
    }
    let news = "The work was changed. Your folder has it as it is now, without what you did \
                there. Look at it again, at your points first.";
    match changes("What is new since then:", since, before) {
        Some(changes) => format!("{news}\n\n{changes}"),
        None => news.to_owned(),
    }
}

/// What a step that judges is told about the work when it begins.
pub(super) fn what_is_judged(
    saved: &SavedPlan,
    id: &BranchId,
    step: &Step,
    record: &StepRecord,
) -> Option<String> {
    let branch = saved.plan.branch(id)?;
    let (check, whose) = match &step.draft.kind {
        StepKind::Review { reviews } => {
            let task = &branch.step(reviews)?.draft.task;
            let whose = format!("You review step `{reviews}`. Its task was:\n{task}");
            (branch.step(reviews)?.draft.kind.check(), Some(whose))
        }
        _ => (
            saved.passed(saved.record(id)?).map(|(check, _)| check),
            None,
        ),
    };
    let passed = check.map(|check| format!("`{check}` has succeeded on what is in your folder."));
    let copy = record.copy.as_ref()?;
    let parts = [
        whose,
        saved.told_about(id, &step.draft.id),
        passed,
        changes("What was changed:", &copy.changed, &copy.started_from),
        Some(HAND_IN.to_owned()),
    ];
    Some(parts.into_iter().flatten().collect::<Vec<_>>().join("\n\n"))
}

fn changes(heading: &str, changed: &[Changed], since: &str) -> Option<String> {
    let mut text = what_changed(heading, changed.iter(), SHOWN_AT_MOST)?;
    if changed.iter().any(|changed| changed.patch.is_none()) {
        text.push_str(&format!(" `git diff {since} HEAD` shows all of it."));
    }
    Some(text)
}

impl SavedPlan {
    /// For the review of a step: what whoever did that says about it, and what the
    /// manager told them.
    fn told_about(&self, id: &BranchId, review: &StepId) -> Option<String> {
        let (review, _) = self.step(id, review)?;
        let StepKind::Review { reviews } = &review.draft.kind else {
            return None;
        };
        let (step, record) = self.step(id, reviews)?;
        let answer = step.state.answer().unwrap_or_default();
        let mut text = format!("Its answer:\n{answer}");
        if !record.heard.is_empty() {
            text.push_str(&format!(
                "\n\nThe manager told whoever did it the following. Go by it too:\n{}",
                record.heard.join("\n\n")
            ));
        }
        Some(text)
    }
}

/// The tests that say nothing about a branch any more once `step` is done again in it:
/// those that tried it, and those that found something which that may have sorted out.
pub(super) fn outdated_tests(branch: &Branch, step: &StepId) -> Vec<StepId> {
    let tests = branch.steps.iter().filter(|test| {
        let id = &test.draft.id;
        let is_done = matches!(test.state, StepState::Done { .. });
        test.draft.kind == StepKind::Test
            && is_done
            && (test.state.found().is_some() || comes_after(branch, id, step))
    });
    tests.map(|test| test.draft.id.clone()).collect()
}

/// The test that `new` would only repeat: it found something, so the same agent does it
/// again by itself once anything has changed.
pub(super) fn repeated_by<'a>(branch: &'a Branch, new: &StepDraft) -> Option<&'a StepId> {
    let mut tests = branch.steps.iter().filter(|test| {
        test.draft.kind == StepKind::Test
            && test.state.found().is_some()
            && test.draft.who.name() == new.who.name()
    });
    let repeated = tests.next().filter(|_| new.kind == StepKind::Test)?;
    Some(&repeated.draft.id)
}

/// What a step says, for others. `name`: what they know it by.
pub(super) fn said_by(name: &str, step: &Step) -> Option<String> {
    let answer = step.state.answer()?;
    Some(match step.state.found() {
        Some(_) => format!("{name} found that something has to change: {answer}"),
        None => format!("{name}: {answer}"),
    })
}

/// The verdict of a step that the user or its manager has settled.
pub(super) fn settled(kind: &StepKind) -> Option<Verdict> {
    kind.judges().then_some(Verdict::Good)
}
