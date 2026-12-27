//! What somebody on a plan is told first.

use agent_hub_client::{Branch, BranchId, BranchState, Plan, Step, StepId, StepKind};

use super::judging::{said_by, what_is_judged};
use super::records::{SavedPlan, reviewed_by};
use super::try_out;

pub(super) fn manager_begins(plan: &Plan, branch: &Branch) -> String {
    let mut text = format!(
        "You manage branch `{}`: {}\n\nGoal: {}\n\nAt most {} of your employees work at once.",
        branch.id, branch.title, branch.goal, branch.limit
    );
    if let Some(staffing) = &branch.staffing {
        text.push_str(&format!("\nWho does the work: {staffing}"));
    }
    let builds_on = plan.builds_on(branch);
    if !builds_on.is_empty() {
        let names = builds_on.iter().map(|it| format!("`{}`", it.id));
        text.push_str(&format!(
            "\nIt builds on {}.",
            names.collect::<Vec<_>>().join(", ")
        ));
    }
    text.push_str(&found_before(plan, branch));
    match branch.steps.is_empty() {
        true => text.push_str("\n\nNo steps are planned yet. Plan them with `plan_branch`."),
        false => {
            let steps = branch.steps.iter();
            let steps = steps.map(|step| format!("- `{}`: {}", step.draft.id, step.draft.title));
            text.push_str(&format!(
                "\n\nThese steps are planned and run by themselves:\n{}\n\nYou are told what \
                 happens to them. There is nothing to do until then.",
                steps.collect::<Vec<_>>().join("\n")
            ));
        }
    }
    text
}

/// What came out of the branches before it that changed nothing. Their answer is all there
/// is of them: it can't be seen in the files, as the work of the others can.
fn found_before(plan: &Plan, branch: &Branch) -> String {
    let before = branch.after.iter().filter_map(|id| plan.branch(id));
    let looked = before.filter(|before| before.only_looks());
    let found = looked.filter_map(|before| match &before.state {
        BranchState::Ready { summary, .. } | BranchState::Finished { summary } => Some(format!(
            "\n\nFound before, in branch `{}`:\n{summary}",
            before.id
        )),
        _ => None,
    });
    found.collect()
}

/// Whoever gets this has a small thing to do, and would otherwise read as much for it as
/// for the whole step.
fn done_again(branch: &Branch, step: &Step, said: &[String]) -> String {
    let mut text = format!(
        "You go on with a step whose work is in the branch already, and in your folder: {}\n\n\
         Something about it has to be different, which you are told below. Change only that. \
         Read only what you need for it: the rest is done, checked, and stays as it is.\n\n\
         The goal of the branch: {}\n\nThe task of the step was:\n{}",
        step.draft.title, branch.goal, step.draft.task
    );
    if !said.is_empty() {
        text.push_str(&format!(
            "\n\nWhat was said last time:\n{}",
            said.join("\n\n")
        ));
    }
    text
}

/// The same for whoever did the step and still has that conversation. It pays again for all
/// that it is told twice.
pub(super) fn employee_goes_on(branch: &Branch, step: &Step) -> String {
    format!(
        "You go on with the step that you handed in: {}\n\nSomething about it has to be \
         different, which you are told below. Change only that. What you were told about the \
         step still holds, and your folder has your work as it was committed.\n\nThe goal of \
         the branch as it is now: {}",
        step.draft.title, branch.goal
    )
}

pub(super) fn employee_begins(
    saved: &SavedPlan,
    id: &BranchId,
    step_id: &StepId,
) -> Option<String> {
    let branch = saved.plan.branch(id)?;
    let (step, record) = saved.step(id, step_id)?;
    if saved.is_try_out {
        return Some(try_out::begins(step));
    }
    let is_in_the_branch = !step.attempts.is_empty();
    let mut text = match is_in_the_branch {
        true => done_again(branch, step, &record.talk.said),
        false => format!(
            "Your step: {}\n\nThe goal of the branch: {}\n\n{}",
            step.draft.title, branch.goal, step.draft.task
        ),
    };
    let before = step.draft.after.iter().filter(|_| !is_in_the_branch);
    for before in before {
        if Some(before) != reviewed_by(step)
            && let Some(before) = branch.step(before)
        {
            let answer = said_by(&format!("`{}`", before.draft.id), before);
            text.push_str(&format!(
                "\n\nDone before you, {}",
                answer.unwrap_or_default()
            ));
        }
    }
    // The others hear of it from those before them.
    if step.draft.after.is_empty() && reviewed_by(step).is_none() && !is_in_the_branch {
        text.push_str(&found_before(&saved.plan, branch));
    }
    match &step.draft.kind {
        StepKind::Write { check } => {
            if let Some(check) = check {
                text.push_str(&format!(
                    "\n\nThis command has to succeed in your folder. It is run when you \
                     finish, on your work as Intendo committed it: `{check}`"
                ));
            }
            text.push_str(
                "\n\nWhen done, call `finish` with your answer in a few sentences: what you did, \
                 and what is open or different from the task. Your changes are shown with it, so \
                 don't go through them. Intendo commits what is in your folder: don't commit, and \
                 don't report it as uncommitted.",
            );
        }
        StepKind::Review { .. } | StepKind::Test => {
            text.push_str(&format!("\n\n{}", what_is_judged(saved, id, step, record)?));
        }
        StepKind::Read => text.push_str("\n\nWhen done, call `finish` with your answer."),
    }
    Some(text)
}
