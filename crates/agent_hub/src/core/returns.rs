//! Work that is in the branch already and has to be done again.

use agent_hub_client::{Branch, BranchId, BranchState, Merging, Step, StepId, StepKind, StepState};
use anyhow::{Context as _, Result, bail};

use super::handover::RETURN_LIMIT;
use super::records::{BranchRecord, SAY_WHAT_IS_NEW, SavedPlan, StepRecord, reviewed_by};

/// To its manager, who plans what has to be done. Without one, whoever wrote last does
/// their step again. So does whoever wrote what does not go together with what is new
/// in the project, as with every other check that does not pass.
pub(super) fn send_branch_back(
    saved: &mut SavedPlan,
    id: &BranchId,
    who: &str,
    note: &str,
) -> Result<()> {
    let (branch, record) = saved.branch_mut(id).context("that branch is gone")?;
    if branch.place.is_none() {
        bail!("{id} has not started, so there is nothing to send back");
    }
    let mut letter = format!("The branch is sent back to you by {who}:\n{note}");
    let refusal = match branch.merging() {
        Some(Merging::Refused(refusal)) => Some(refusal.clone()),
        _ => None,
    };
    if let Some(refusal) = &refusal {
        letter.push_str(&format!("\n\nIt was not merged: {}.", refusal.reason));
        if let Some(printed) = &refusal.printed {
            letter.push_str(&format!("\n\n{printed}"));
        }
    }
    let has_manager = branch.manager.is_some();
    if has_manager && !record.needs_joining() {
        record.talk.letters.push(letter);
    } else {
        if !record.conflicts.is_empty() {
            letter.push_str("\n\nYou find both versions in these files.");
        } else if record.fails_joined_in.is_some() {
            letter.push_str("\n\nYour folder has what is new in the project too.");
        }
        let last = record
            .fails_joined_in
            .as_ref()
            .or(record.last_writer.as_ref());
        let step = last
            .and_then(|id| branch.steps.iter().position(|step| step.draft.id == *id))
            .or_else(|| branch.steps.len().checked_sub(1))
            .and_then(|index| branch.steps.get_mut(index))
            .context("there is nobody to send it back to")?;
        step.returned = 0;
        let step_id = step.draft.id.clone();
        do_again(branch, record, &step_id, letter);
        // A manager looks at it itself, and plans another review if it needs one.
        if !has_manager {
            review_again(branch, &step_id);
        } else {
            let reason = refusal.map(|it| format!("It was not merged: {}.\n", it.reason));
            record.past_manager = Some(format!(
                "The branch was sent back by {who}: {note}\n{}That went straight to whoever does \
                 `{step_id}`.",
                reason.unwrap_or_default()
            ));
        }
    }
    branch.state = BranchState::Working;
    record.is_told = false;
    Ok(())
}

/// What tests found goes back to whoever wrote last, if there is no manager to decide
/// about it. Says no if there is nothing to go back, or it was often enough.
pub(super) fn send_tested_back(saved: &mut SavedPlan, id: &BranchId) -> bool {
    let Some((branch, record)) = saved.branch_mut(id) else {
        return false;
    };
    let steps = branch.steps.iter();
    let found = steps.filter_map(|step| Some((&step.draft.title, step.state.found()?)));
    let found = found.map(|(title, found)| format!("\n\n{title}:\n{found}"));
    let found = found.collect::<String>();
    let last = record.last_writer.clone();
    let mut steps = branch.steps.iter_mut();
    let writer = steps.find(|step| Some(&step.draft.id) == last.as_ref());
    let Some(writer) = writer.filter(|step| step.returned + 1 < RETURN_LIMIT) else {
        return false;
    };
    if found.is_empty() {
        return false;
    }
    writer.returned += 1;
    let writer = writer.draft.id.clone();
    let letter = format!("A test of the branch found that something has to change.{found}");
    do_again(branch, record, &writer, letter);
    review_again(branch, &writer);
    true
}

/// A step is done again, whatever it is at, with what this letter says.
pub(super) fn go_back(
    saved: &mut SavedPlan,
    id: &BranchId,
    step_id: &StepId,
    mut letter: String,
) -> Result<()> {
    let is_at_review = saved.plan.branch(id).is_some_and(|branch| {
        let step = branch.step(step_id);
        step.is_some_and(|step| matches!(step.state, StepState::InReview { .. }))
    });
    let (step, record) = saved
        .step_mut(id, step_id)
        .with_context(|| format!("there is no step {step_id}"))?;
    match &step.state {
        StepState::Waiting if step.attempts.is_empty() => {
            bail!("{step_id} has not started. It can be changed in the plan")
        }
        StepState::Waiting => {}
        StepState::Working | StepState::Checking | StepState::InReview { .. } => {
            step.state = StepState::Working;
        }
        StepState::Done { .. } => {
            say_what_was_said(step, record, &mut letter);
            step.state = StepState::Waiting;
        }
        StepState::Failed { .. } => step.begin_again(),
    }
    record.take_back();
    record.is_told = false;
    record.talk.is_reminded = false;
    record.talk.question = None;
    record.talk.letters.push(letter);
    // They look at what is not there any more.
    if is_at_review && let Some((branch, _)) = saved.branch_mut(id) {
        review_again(branch, step_id);
    }
    Ok(())
}

fn do_again(branch: &mut Branch, record: &mut BranchRecord, id: &StepId, mut letter: String) {
    let step = branch.steps.iter_mut().find(|step| step.draft.id == *id);
    let (Some(step), Some(record)) = (step, record.steps.get_mut(id)) else {
        return;
    };
    if !matches!(step.draft.kind, StepKind::Write { .. }) {
        letter.push_str("\n\nYou have answered already, so answer again with this in mind.");
    }
    say_what_was_said(step, record, &mut letter);
    step.state = StepState::Waiting;
    record.talk.letters.push(letter);
    record.is_told = false;
}

/// Whoever judges says it all again. What was written is still there, and so is what was
/// said about it.
fn say_what_was_said(step: &Step, record: &mut StepRecord, letter: &mut String) {
    let Some(former) = step.state.answer() else {
        return;
    };
    if matches!(step.draft.kind, StepKind::Write { .. }) {
        letter.push_str(&format!("\n\nCall `finish` again then. {SAY_WHAT_IS_NEW}"));
        // Whoever has not said it themselves is told with their first words.
        record.talk.keep_said(former.to_owned());
    } else {
        letter.push_str(&format!("\n\nWhat was said last time:\n{former}"));
    }
}

fn review_again(branch: &mut Branch, id: &StepId) {
    let reviews = branch.steps.iter_mut();
    for review in reviews.filter(|step| reviewed_by(step) == Some(id)) {
        review.state = StepState::Waiting;
    }
}
