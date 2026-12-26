//! What the user decides about a single step: it is good enough, or it goes back.

use agent_hub_client::{
    Branch, BranchId, BranchState, DecideStep, Plan, PlanState, StepDecision, StepId, StepKind,
    StepState, Tool,
};
use anyhow::{Context as _, Result, bail};

use super::judging::settled;
use super::records::{Handover, Needs, SavedPlan, Stage, is_done, reviewed_by, reviews_of};
use super::{Caller, Core};

const ACCEPTED: &str = "Accepted by the user as it is.";

impl Core {
    /// The user accepts a step as it is or sends it back. A branch manager may send
    /// one of its own back.
    pub fn decide_step(
        &mut self,
        caller: &Caller,
        decide: DecideStep,
        now_ms: u64,
    ) -> Result<Plan> {
        let DecideStep {
            plan,
            branch,
            step,
            decision,
        } = decide;
        if *caller != Caller::Editor {
            let is_send_back = matches!(decision, StepDecision::SendBack { .. });
            let is_own = self.managed_branch(caller).ok() == Some((plan, branch.clone()));
            if !(is_send_back && is_own) {
                bail!(
                    "only the user decides about a step, except that a branch manager may send \
                     one of its own branch back"
                );
            }
            self.allow(caller, Tool::SendBack)?;
        }
        if self.plan(plan)?.state != PlanState::Running {
            bail!("plan {plan} is not running");
        }
        let found = self.plan(plan)?.branch(&branch);
        let found = found.with_context(|| format!("there is no branch {branch}"))?;
        if found.state.is_over() {
            bail!("{branch} is closed already");
        }
        if found.step(&step).is_none() {
            bail!("there is no step {step} in {branch}");
        }
        let project = self.plan(plan)?.project.clone();
        let sentence = match &decision {
            StepDecision::Accept => format!("The user accepted step `{step}` of `{branch}`."),
            StepDecision::SendBack { note } => {
                let note = note.trim();
                format!("The user sent step `{step}` of `{branch}` back: {note}")
            }
        };
        let who = self.sender(caller)?;
        self.change_plan_of(plan, |core, saved| {
            if saved.plan.branch(&branch).is_some_and(Branch::is_merging) {
                bail!("{branch} is being merged");
            }
            match decision {
                StepDecision::Accept => core.accept_step(saved, &branch, &step),
                StepDecision::SendBack { note } => {
                    send_step_back(saved, &branch, &step, &who, note.trim())
                }
            }
        })
        .context("that plan is gone")??;
        if *caller == Caller::Editor {
            self.user_did(&project, sentence);
        }
        self.advance(now_ms);
        Ok(self.plan(plan)?.clone())
    }

    /// Who sends something back, in words. Nobody should take what another agent wants
    /// for what the user wants.
    pub(super) fn sender(&self, caller: &Caller) -> Result<String> {
        Ok(match caller {
            Caller::Editor => "the user".to_owned(),
            _ => format!("{}, not by the user", self.party_of(caller)?.name),
        })
    }

    fn accept_step(
        &mut self,
        saved: &mut SavedPlan,
        id: &BranchId,
        step_id: &StepId,
    ) -> Result<()> {
        let Some(branch) = saved.plan.branch(id) else {
            bail!("there is no branch {id}");
        };
        let reviews = reviews_of(branch, step_id);
        let Some((step, record)) = saved.step_mut(id, step_id) else {
            bail!("there is no step {step_id}");
        };
        match step.state {
            StepState::Waiting => bail!("{step_id} has not started, so there is nothing to accept"),
            StepState::Done { .. } => bail!("{step_id} is done already"),
            _ => {}
        }
        let answer = step
            .state
            .answer()
            .map(str::to_owned)
            .or_else(|| record.handover.as_ref().map(|it| it.answer.clone()))
            .unwrap_or_else(|| ACCEPTED.to_owned());
        record.talk.question = None;
        record.is_told = false;
        if !matches!(step.draft.kind, StepKind::Write { .. }) {
            let verdict = settled(&step.draft.kind);
            step.state = StepState::Done { answer, verdict };
            step.agent = None;
            self.call_off(&saved.employee_seat(id, step_id));
            return Ok(());
        }
        if step.folder.is_none() || record.git_branch.is_none() {
            bail!("{step_id} has no folder, so there is nothing to accept");
        }
        step.state = StepState::Checking;
        record.handover = Some(Handover {
            answer,
            stage: Stage::Commit,
            needs: Needs::Nothing,
        });
        for review in reviews {
            self.call_off(&saved.employee_seat(id, &review));
            if let Some((step, _)) = saved.step_mut(id, &review) {
                step.state = StepState::Done {
                    answer: "Not needed: the step was accepted as it is.".into(),
                    verdict: settled(&step.draft.kind),
                };
                step.agent = None;
            }
        }
        Ok(())
    }
}

fn send_step_back(
    saved: &mut SavedPlan,
    id: &BranchId,
    step_id: &StepId,
    who: &str,
    note: &str,
) -> Result<()> {
    if note.is_empty() {
        bail!("say what should be different");
    }
    let Some(branch) = saved.plan.branch(id) else {
        bail!("there is no branch {id}");
    };
    let reviews = reviews_of(branch, step_id);
    let is_reviewing_done = branch
        .step(step_id)
        .and_then(reviewed_by)
        .and_then(|reviewed| branch.step(reviewed))
        .is_some_and(is_done);
    if is_reviewing_done {
        bail!("what {step_id} reviewed is in the branch already: send that step back instead");
    }
    let Some((step, record)) = saved.step_mut(id, step_id) else {
        bail!("there is no step {step_id}");
    };
    let mut letter = format!("Your step is sent back by {who}:\n{note}");
    let writes = matches!(step.draft.kind, StepKind::Write { .. });
    match &step.state {
        StepState::Waiting => bail!("{step_id} has not started. It can be changed in the plan"),
        StepState::Working | StepState::Checking | StepState::InReview { .. } => {
            step.state = StepState::Working;
        }
        StepState::Done { answer, .. } => {
            letter.push_str(&format!("\n\nWhat was said last time:\n{answer}"));
            step.state = StepState::Waiting;
        }
        StepState::Failed { .. } => {
            step.returned = 0;
            step.state = match writes && step.folder.is_none() {
                true => StepState::Waiting,
                false => StepState::Working,
            };
        }
    }
    record.handover = None;
    record.is_told = false;
    record.talk.is_reminded = false;
    record.talk.question = None;
    record.talk.letters.push(letter);
    for review in reviews {
        if let Some((step, _)) = saved.step_mut(id, &review) {
            step.state = StepState::Waiting;
        }
    }
    if let Some((branch, record)) = saved.branch_mut(id)
        && matches!(branch.state, BranchState::Ready { .. })
    {
        branch.state = BranchState::Working;
        record.is_told = false;
    }
    Ok(())
}
