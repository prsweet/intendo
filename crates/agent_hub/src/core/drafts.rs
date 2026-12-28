//! What a proposal has to be before the user sees it. Every mistake is named at
//! once, so that whoever made it corrects all of them in one turn.

use std::collections::{BTreeMap, BTreeSet};

use agent_hub_client::{Branch, BranchId, Role, StepKind};
use anyhow::{Result, bail};

use super::Core;
use super::records::{comes_after, is_done};

const BRANCH_LIMIT: usize = 12;
const STEP_LIMIT: usize = 20;
/// The folder of a branch itself has this name, so no step may.
const RESERVED_STEP: &str = "branch";

impl Core {
    pub(super) fn check_branches(&self, project: &str, branches: &[Branch]) -> Result<()> {
        let mut mistakes = Vec::new();
        let open = branches.iter().filter(|it| !it.state.is_over()).count();
        if open == 0 {
            mistakes.push("there is no branch to work on".to_owned());
        }
        if open > BRANCH_LIMIT {
            mistakes.push(format!("{open} branches, but {BRANCH_LIMIT} at most"));
        }
        let mut seen = BTreeSet::new();
        for branch in branches.iter().filter(|it| !it.state.is_over()) {
            let id = &branch.id;
            if !seen.insert(id) {
                mistakes.push(format!("two branches are called {id}"));
            }
            self.check_branch(project, branch, &mut mistakes);
            for after in &branch.after {
                if !branches.iter().any(|it| it.id == *after) {
                    mistakes.push(format!("{id} comes after {after}, which is no branch"));
                }
            }
        }
        let after = branches
            .iter()
            .map(|branch| (&branch.id, branch.after.iter().collect::<Vec<_>>()))
            .collect::<BTreeMap<&BranchId, _>>();
        if let Some(circle) = circle_in(&after) {
            mistakes.push(format!("{circle} waits for itself through `after`"));
        }
        if !mistakes.is_empty() {
            bail!(
                "the plan can't be taken as it is:\n- {}",
                mistakes.join("\n- ")
            );
        }
        Ok(())
    }

    fn check_branch(&self, project: &str, branch: &Branch, mistakes: &mut Vec<String>) {
        let id = &branch.id;
        if !is_id(&id.0) {
            mistakes.push(format!(
                "{id} is no id: use small letters, digits and dashes, such as pr-1"
            ));
        }
        if branch.title.trim().is_empty() || branch.goal.trim().is_empty() {
            mistakes.push(format!("{id} needs a title and a goal"));
        }
        if branch.limit == 0 {
            mistakes.push(format!("{id} has a limit of 0, so nobody could work in it"));
        }
        match &branch.manager {
            Some(manager) => {
                if let Err(error) = self.check_choice(project, &manager.choice, Role::BranchManager)
                {
                    mistakes.push(format!("the manager of {id}: {error}"));
                }
            }
            None if branch.steps.is_empty() => {
                mistakes.push(format!("{id} has no steps and no manager to plan them"));
            }
            None => {}
        }
        if branch.steps.len() > STEP_LIMIT {
            mistakes.push(format!("{id} has more than {STEP_LIMIT} steps"));
        }
        let mut seen = BTreeSet::new();
        for step in &branch.steps {
            let draft = &step.draft;
            let step_id = &draft.id;
            let name = format!("{id}/{step_id}");
            if !seen.insert(step_id) {
                mistakes.push(format!("two steps of {id} are called {step_id}"));
            }
            if is_done(step) {
                continue;
            }
            if !is_id(&step_id.0) || step_id.0 == RESERVED_STEP {
                mistakes.push(format!(
                    "{name} is no id for a step: use small letters, digits and dashes, and not \
                     `{RESERVED_STEP}`"
                ));
            }
            if draft.title.trim().is_empty() || draft.task.trim().is_empty() {
                mistakes.push(format!("{name} needs a title and a task"));
            }
            if let Some(id) = draft
                .advice
                .as_ref()
                .and_then(|advice| advice.request(None))
                && let Err(error) = self.advice(project, id)
            {
                mistakes.push(format!("{name}: {error}"));
            }
            if let Err(error) = self.check_choice(project, &draft.who, draft.kind.role()) {
                mistakes.push(format!("{name}: {error}"));
            }
            for after in &draft.after {
                if branch.step(after).is_none() {
                    mistakes.push(format!(
                        "{name} comes after {after}, which is no step there"
                    ));
                }
            }
            // It would begin before there is anything to try.
            let is_too_early = draft.kind == StepKind::Test
                && branch.steps.iter().any(|it| {
                    let writes = matches!(it.draft.kind, StepKind::Write { .. });
                    writes && !is_done(it) && !comes_after(branch, &it.draft.id, step_id)
                })
                && draft.after.is_empty();
            if is_too_early {
                mistakes.push(format!(
                    "{name} tests what others write, so name in `after` the steps whose result \
                     it tries"
                ));
            }
            if let StepKind::Review { reviews } = &draft.kind {
                match branch.step(reviews) {
                    Some(reviewed)
                        if matches!(reviewed.draft.kind, StepKind::Write { .. })
                            && !is_done(reviewed) => {}
                    Some(_) => mistakes.push(format!(
                        "{name} reviews {reviews}, which is done or does not write"
                    )),
                    None => mistakes.push(format!("{name} reviews {reviews}, which is no step")),
                }
            }
        }
        // A review starts while the step it reviews still waits for it, which is not
        // waiting for it to be done. Others wait for both.
        let after = branch
            .steps
            .iter()
            .map(|step| {
                let mut after = step.draft.after.iter().collect::<Vec<_>>();
                if let StepKind::Review { reviews } = &step.draft.kind {
                    after.push(reviews);
                }
                (&step.draft.id, after)
            })
            .collect::<BTreeMap<_, _>>();
        if let Some(circle) = circle_in(&after) {
            mistakes.push(format!("{id}/{circle} waits for itself through `after`"));
        }
    }
}

fn is_id(text: &str) -> bool {
    agent_launch::agent_name(text).as_deref() == Some(text)
}

/// One of those that wait for themselves, if any does.
fn circle_in<'a, Id: Ord>(after: &BTreeMap<&'a Id, Vec<&'a Id>>) -> Option<&'a Id> {
    let mut finished = BTreeSet::new();
    loop {
        let next = after.iter().find(|(id, waits)| {
            !finished.contains(*id)
                && waits
                    .iter()
                    .all(|it| finished.contains(it) || !after.contains_key(it))
        });
        match next {
            Some((id, _)) => finished.insert(*id),
            None => break,
        };
    }
    after.keys().find(|id| !finished.contains(*id)).copied()
}
