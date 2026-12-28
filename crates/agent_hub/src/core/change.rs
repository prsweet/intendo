//! Changing what runs: the plan, or the steps of one branch.

use std::collections::BTreeSet;
use std::path::PathBuf;

use agent_files::AgentFile;
use agent_hub_client::{
    AgentChoice, Branch, BranchId, BranchManager, BranchState, ChangeBranch, ChangePlan,
    ChooseAgent, ChosenAgent, Decision, Outcome, Plan, PlanChange, PlanId, PlanState, Seat, Step,
    StepId, StepState,
};
use anyhow::{Context as _, Result, bail};

use super::judging::repeated_by;
use super::past::What;
use super::records::{Leftover, LeftoverStep, SavedPlan, is_done, reviewed_by};
use super::terminals::End;
use super::tree::chosen;
use super::{Caller, Core};

impl Core {
    /// From whoever proposed a plan that runs, or the project manager. It waits for
    /// the user.
    pub fn change_plan(
        &mut self,
        caller: &Caller,
        change: ChangePlan,
        now_ms: u64,
    ) -> Result<Plan> {
        self.require_herdr()?;
        let by = self.party_of(caller)?;
        let ChangePlan {
            id,
            asked,
            why,
            mut branches,
        } = change;
        let plan = self.plan(id)?.clone();
        let is_own = self
            .plans
            .get(&id)
            .is_some_and(|saved| self.has_proposed(caller, &by, saved));
        let is_manager = match caller {
            Caller::Agent(address) => {
                self.seat_of(address) == Some(Seat::ProjectManager)
                    && self.place_of(caller, None)?.1.id() == plan.project
            }
            _ => false,
        };
        if !(is_manager || is_own) {
            bail!("only whoever proposed plan {id}, or the project manager, can change it");
        }
        if plan.state != PlanState::Running {
            bail!("plan {id} is not running, so propose it anew with `propose_plan`");
        }
        let why = why.trim().to_owned();
        if why.is_empty() {
            bail!("say why it should change");
        }
        for draft in &mut branches {
            self.tidy(&plan.project, draft);
        }
        let proposed = plan.follow(branches.clone());
        self.check_advisers(&plan.project, &by, &proposed, Some(&plan))?;
        self.check_branches(&plan.project, &proposed)?;
        let number = self
            .plans
            .get(&id)
            .and_then(|saved| saved.last_change.checked_add(1))
            .context("no more change numbers are available")?;
        self.change_plan_of(id, |_, saved| {
            if let Some(asked) = What::quoted(&asked) {
                saved.keep(now_ms, None, None, asked);
            }
            saved.last_change = number;
            saved.plan.change = Some(PlanChange {
                number,
                by,
                why,
                branches,
                proposed_ms: now_ms,
            });
        });
        self.has_answered(caller);
        self.advance(now_ms);
        Ok(self.plan(id)?.clone())
    }

    pub(super) fn decide_change(
        &mut self,
        plan: &Plan,
        decision: Decision,
        now_ms: u64,
    ) -> Result<()> {
        let id = plan.id;
        let Some(change) = &plan.change else {
            bail!("nothing waits to be approved in plan {id}");
        };
        match decision {
            Decision::Approve { choices, limits } => {
                self.require_herdr()?;
                let proposed = plan.follow(change.branches.clone());
                let mut branches = chosen(&proposed, &choices)?;
                for (branch, limit) in limits {
                    let found = branches.iter_mut().find(|it| it.id == branch);
                    found
                        .with_context(|| format!("there is no branch {branch}"))?
                        .limit = limit;
                }
                self.check_branches(&plan.project, &branches)?;
                self.tell_what_differs(plan, &proposed, &branches);
                self.saved_now(&plan.project, &mut branches);
                self.change_plan_of(id, |core, saved| {
                    core.apply_change(saved, branches, now_ms);
                    saved.plan.change = None;
                });
                self.raise_budget(id);
            }
            Decision::AskForChanges { note } => {
                let note = note.trim().to_owned();
                if note.is_empty() {
                    bail!("say what should be different");
                }
                self.change_plan_of(id, |_, saved| {
                    saved.letters.push(format!(
                        "The user wants your change to plan {id} done differently:\n{note}\n\n\
                         Propose it again with `change_plan`."
                    ));
                    saved.plan.change = None;
                });
            }
            Decision::Stop => bail!(super::STALE),
            Decision::Cancel => {
                self.change_plan_of(id, |_, saved| {
                    saved.letters.push(format!(
                        "The user did not take your change to plan {id}. It goes on as it was."
                    ));
                    saved.plan.change = None;
                });
            }
        }
        Ok(())
    }

    /// The new agent that the user gives a step or a branch to, if it is one.
    pub fn agent_of_choice(&self, choose: &ChooseAgent) -> Result<Vec<AgentFile>> {
        let branches = self.with_choice(choose)?;
        let project = &self.plan(choose.plan)?.project;
        self.check_branches(project, &branches)?;
        self.new_among(project, std::iter::once(&choose.chosen.who))
    }

    /// The user gives a step or the lead of a branch to somebody else, while the plan runs.
    /// A new agent is saved by now.
    pub fn choose_agent(&mut self, choose: ChooseAgent, now_ms: u64) -> Result<Plan> {
        let mut branches = self.with_choice(&choose)?;
        let ChooseAgent {
            plan: id, chosen, ..
        } = choose;
        let project = self.plan(id)?.project.clone();
        self.check_branches(&project, &branches)?;
        self.saved_now(&project, &mut branches);
        let name = chosen.who.name().to_owned();
        self.change_plan_of(id, |core, saved| {
            let branch_id = &chosen.branch;
            let Some(branch) = branches.into_iter().find(|it| it.id == *branch_id) else {
                return;
            };
            let Some(step) = &chosen.step else {
                let choice = branch.manager.map(|manager| manager.choice);
                return core.give_lead(saved, branch_id, choice);
            };
            core.replace_steps(saved, branch_id, branch.steps, now_ms);
            if let Some((branch, record)) = saved.branch_mut(branch_id)
                && branch.manager.is_some()
                && branch.state != BranchState::Waiting
            {
                record.talk.letters.push(format!(
                    "The user gave step `{step}` to `{name}`. It stays theirs, also if you \
                     change the step."
                ));
            }
        });
        let what = match &chosen.step {
            Some(step) => format!("step `{step}` of `{}`", chosen.branch),
            None => format!("the lead of `{}`", chosen.branch),
        };
        self.user_did(&project, format!("The user gave {what} to `{name}`."));
        self.advance(now_ms);
        Ok(self.plan(id)?.clone())
    }

    fn with_choice(&self, choose: &ChooseAgent) -> Result<Vec<Branch>> {
        let plan = self.plan(choose.plan)?;
        if plan.state != PlanState::Running {
            bail!("plan {} is not running", plan.id);
        }
        if plan.change.is_some() {
            bail!("a change to the plan waits for you, so decide about that first");
        }
        let ChosenAgent { branch, step, .. } = &choose.chosen;
        let found = plan.branch(branch);
        let found = found.with_context(|| format!("there is no branch {branch}"))?;
        if found.revision != choose.revision {
            bail!(super::STALE);
        }
        if found.state.is_over() {
            bail!("{branch} is over");
        }
        if let Some(step) = step {
            let state = found.step(step).map(|step| &step.state);
            let state = state.with_context(|| format!("there is no such step in {branch}"))?;
            if let StepState::Done { .. } = state {
                bail!("{step} is done");
            }
            if !state.can_change_hands() {
                bail!("what {step} handed in is being looked at, so wait for that first");
            }
        }
        chosen(&plan.branches, std::slice::from_ref(&choose.chosen))
    }

    /// Whoever comes next goes on with what is there, once the one in this seat is gone.
    fn pass_on(&mut self, saved: &mut SavedPlan, seat: &Seat) {
        self.call_off(seat);
        saved.has_left(seat, End::Lost);
    }

    /// Somebody else leads the branch from now on, or nobody.
    fn give_lead(&mut self, saved: &mut SavedPlan, id: &BranchId, choice: Option<AgentChoice>) {
        self.pass_on(saved, &saved.manager_seat(id));
        let Some((branch, record)) = saved.branch_mut(id) else {
            return;
        };
        branch.manager = choice.map(|choice| BranchManager {
            choice,
            agent: None,
        });
        if let BranchState::Failed { .. } = branch.state {
            branch.state = BranchState::Working;
            record.is_told = false;
        }
    }

    /// Makes the plan into `branches`, which is what it follows the change to.
    fn apply_change(&mut self, saved: &mut SavedPlan, branches: Vec<Branch>, now_ms: u64) {
        for old in saved.plan.branches.clone() {
            let Some(new) = branches.iter().find(|it| it.id == old.id) else {
                continue;
            };
            if old.state.is_over() {
                continue;
            }
            match new.state {
                BranchState::Dropped => self.drop_branch(saved, &old.id),
                _ => self.replace_branch(saved, &old, new, now_ms),
            }
        }
        saved.plan.branches = branches
            .into_iter()
            .map(|new| saved.plan.branch(&new.id).cloned().unwrap_or(new))
            .collect();
        saved.match_records();
    }

    fn replace_branch(&mut self, saved: &mut SavedPlan, old: &Branch, new: &Branch, now_ms: u64) {
        let id = &old.id;
        self.replace_steps(saved, id, new.steps.clone(), now_ms);
        let leader = new.manager.as_ref().map(|it| &it.choice);
        let is_led_anew = match (&old.manager, leader) {
            (Some(old), Some(leader)) => !old.choice.runs_like(leader),
            (old, leader) => old.is_some() != leader.is_some(),
        };
        if is_led_anew {
            self.give_lead(saved, id, leader.cloned());
        }
        let Some((branch, record)) = saved.branch_mut(id) else {
            return;
        };
        let mut altered = Vec::new();
        if branch.goal != new.goal {
            altered.push(format!("The goal is now: {}", new.goal));
        }
        if branch.staffing != new.staffing {
            let staffing = new.staffing.as_deref().unwrap_or("whoever you choose");
            altered.push(format!("Who does the work now: {staffing}"));
        }
        if branch.limit != new.limit {
            altered.push(format!("At most {} employees work at once now.", new.limit));
        }
        if branch
            .steps
            .iter()
            .map(|it| &it.draft)
            .ne(old.steps.iter().map(|it| &it.draft))
        {
            altered.push(steps_in_words(&branch.steps));
        }
        if !is_led_anew
            && branch.manager.is_some()
            && branch.state != BranchState::Waiting
            && !altered.is_empty()
        {
            record.talk.letters.push(format!(
                "The plan of your branch was changed, and the user approved it.\n{}",
                altered.join("\n")
            ));
        }
        branch.title = new.title.clone();
        branch.goal = new.goal.clone();
        branch.staffing = new.staffing.clone();
        branch.after = new.after.clone();
        branch.limit = new.limit;
        if branch.place.is_none() {
            branch.from = new.from.clone();
        }
        if new.state == BranchState::Working && branch.state != BranchState::Working {
            branch.state = BranchState::Working;
            record.is_told = false;
        }
    }

    /// Ends whoever worked on a step that is not there any more or is another one now.
    fn replace_steps(
        &mut self,
        saved: &mut SavedPlan,
        id: &BranchId,
        steps: Vec<Step>,
        now_ms: u64,
    ) {
        let Some(branch) = saved.plan.branch(id).cloned() else {
            return;
        };
        let drafts = steps.iter().map(|it| &it.draft);
        if drafts.eq(branch.steps.iter().map(|it| &it.draft)) {
            return;
        }
        let goes_on = |new: &Step| {
            let old = branch.step(&new.draft.id);
            old.is_some_and(|old| old.goes_on_with(&new.draft))
        };
        let mut changed = steps
            .iter()
            .filter(|new| !goes_on(new))
            .map(|new| new.draft.id.clone())
            .collect::<BTreeSet<StepId>>();
        // Its reviews have to look at what comes of it now.
        let reviews = steps
            .iter()
            .filter(|it| reviewed_by(it).is_some_and(|reviewed| changed.contains(reviewed)))
            .map(|it| it.draft.id.clone())
            .collect::<Vec<_>>();
        changed.extend(reviews);
        for old in &branch.steps {
            let step_id = &old.draft.id;
            let new = steps.iter().find(|it| it.draft.id == *step_id);
            if new.is_none_or(|new| !old.is_still(&new.draft)) {
                saved.keep(now_ms, Some(id), Some(step_id), What::Replaced);
            }
            let is_kept =
                !changed.contains(step_id) && steps.iter().any(|it| it.draft.id == *step_id);
            if is_kept {
                continue;
            }
            self.call_off(&saved.employee_seat(id, step_id));
            let Some(record) = saved.branches.get_mut(id) else {
                continue;
            };
            let left = record.steps.remove(step_id);
            // A review starts over when the work changes, even if its question hasn't.
            if let Some(asked) = left.as_ref().and_then(|record| record.asked)
                && let Some(new) = new
                && (old.draft == new.draft
                    || (old.draft.task == new.draft.task
                        && old.draft.advice == new.draft.advice
                        && self.advice(&saved.plan.project, asked).is_ok()))
            {
                record.steps.entry(step_id.clone()).or_default().asked = Some(asked);
            }
            let left = left.and_then(|mut left| LeftoverStep::of(&mut old.clone(), &mut left));
            if let (Some(place), Some(left)) = (&branch.place, left) {
                saved.leftovers.push(Leftover {
                    branch: id.clone(),
                    place: Some(place.clone()),
                    step: Some(left),
                });
            }
        }
        let steps = steps
            .into_iter()
            .map(|new| match branch.step(&new.draft.id) {
                Some(old) => Step {
                    is_users_choice: new.is_users_choice,
                    why_later: new.why_later,
                    ..match changed.contains(&new.draft.id) {
                        true => old.anew(new.draft),
                        false => old.follow(new.draft),
                    }
                },
                None => new,
            })
            .collect::<Vec<_>>();
        if let Some((branch, record)) = saved.branch_mut(id) {
            branch.screens = branch.screens_for(&steps);
            branch.steps = steps;
            record.is_told = false;
            // It is more than what the user commented on now.
            if !changed.is_empty() {
                record.corrected = None;
            }
            if branch.state != BranchState::Waiting && !branch.steps.iter().all(is_done) {
                branch.state = BranchState::Working;
            }
        }
        saved.match_records();
        for old in &branch.steps {
            let step_id = &old.draft.id;
            let Some((step, record)) = saved.step_mut(id, step_id) else {
                continue;
            };
            if changed.contains(step_id) || step.draft.who == old.draft.who {
                continue;
            }
            // A queued question still names the previous employee.
            if record
                .asked
                .and_then(|id| self.request(id))
                .is_some_and(|request| request.outcome == Outcome::Waiting)
            {
                record.asked = None;
            }
            if let StepState::Failed { reason } = &old.state {
                let letter = format!("The step has failed before: {reason}");
                record.talk.letters.push(letter);
                record.is_told = false;
            }
            self.pass_on(saved, &saved.employee_seat(id, step_id));
        }
    }

    /// The new agents that a branch manager's steps need, and the project's folder.
    pub fn agents_of_change(
        &self,
        caller: &Caller,
        change: &ChangeBranch,
    ) -> Result<(PathBuf, Vec<AgentFile>)> {
        let (plan, branch) = self.managed_branch(caller)?;
        let saved = self.plans.get(&plan).context("that plan is gone")?;
        let branch = saved.plan.branch(&branch).context("your branch is gone")?;
        Self::check_branch_questions(branch, &change.steps)?;
        let everybody = change.steps.iter().map(|step| &step.who);
        let new = self.new_among(&saved.plan.project, everybody)?;
        Ok((saved.root.clone(), new))
    }

    pub(super) fn managed_branch(&self, caller: &Caller) -> Result<(PlanId, BranchId)> {
        let seat = match caller {
            Caller::Agent(address) => self.seat_of(address),
            _ => None,
        };
        match seat {
            Some(Seat::BranchManager { plan, branch }) => Ok((plan, branch)),
            _ => bail!("only the manager of a branch plans its steps"),
        }
    }

    /// A branch manager's steps, as they should be from now on. The new agents are
    /// saved by now.
    pub fn change_branch(
        &mut self,
        caller: &Caller,
        change: ChangeBranch,
        now_ms: u64,
    ) -> Result<Plan> {
        let (id, branch_id) = self.managed_branch(caller)?;
        let plan = self.plan(id)?.clone();
        if plan.state != PlanState::Running {
            bail!("plan {id} is not running");
        }
        let mut steps = change.steps;
        let mut branches = plan.branches.clone();
        let branch = branches
            .iter_mut()
            .find(|it| it.id == branch_id)
            .context("your branch is gone")?;
        if branch.state.is_over() {
            bail!("your branch is closed");
        }
        for step in &mut steps {
            self.tidy_step(&plan.project, step);
            // The user gave it to somebody, and only the user takes it back.
            if let Some(known) = branch.step(&step.id)
                && known.is_users_choice
            {
                step.who = known.draft.who.clone();
            }
        }
        Self::check_branch_questions(branch, &steps)?;
        let why = change.why.trim();
        let is_first_plan = branch.steps.is_empty();
        let mut followed = branch.follow_steps(steps);
        for step in &mut followed {
            let known = branch.step(&step.draft.id);
            let is_same = known.is_some_and(|known| known.draft == step.draft);
            if is_same || is_first_plan {
                continue;
            }
            if why.is_empty() {
                bail!(
                    "the branch has steps already, so say in `why` what is new or different \
                     and why. The user reads it"
                );
            }
            if known.is_none()
                && let Some(repeated) = repeated_by(branch, &step.draft)
            {
                bail!(
                    "`{}` would only repeat `{repeated}`, which `{}` does again by itself as soon \
                     as something has changed. So leave it out. If more has to be tried, change \
                     the task of `{repeated}` and name the new steps in its `after`",
                    step.draft.id,
                    step.draft.who.name()
                );
            }
            step.why_later = Some(why.to_owned());
        }
        branch.steps = followed;
        if !branch.steps.iter().all(is_done) {
            branch.state = BranchState::Working;
        }
        self.check_branches(&plan.project, &branches)?;
        self.saved_now(&plan.project, &mut branches);
        let steps = branches
            .into_iter()
            .find(|it| it.id == branch_id)
            .context("your branch is gone")?
            .steps;
        let former = self.plan(id)?.branch(&branch_id).map(Branch::draft);
        self.change_plan_of(id, |core, saved| {
            if saved
                .plan
                .branch(&branch_id)
                .is_some_and(Branch::is_merging)
            {
                bail!("your branch is being merged, so nothing can change now");
            }
            core.replace_steps(saved, &branch_id, steps, now_ms);
            let now = saved.plan.branch(&branch_id).map(Branch::draft);
            // A change that waits for the user must not take this back.
            if let (Some(change), Some(former), Some(now)) = (&mut saved.plan.change, &former, now)
            {
                for draft in &mut change.branches {
                    if draft.id == branch_id && draft.steps == former.steps {
                        draft.steps = now.steps.clone();
                    }
                }
            }
            Ok(())
        })
        .context("that plan is gone")??;
        if self.plan(id)?.branch(&branch_id).map(Branch::draft) != former {
            self.has_answered(caller);
        }
        self.advance(now_ms);
        Ok(self.plan(id)?.clone())
    }
}

fn steps_in_words(steps: &[Step]) -> String {
    let steps = steps.iter();
    let steps = steps.map(|step| format!("- `{}`: {}", step.draft.id, step.draft.title));
    format!(
        "The steps are now:\n{}",
        steps.collect::<Vec<_>>().join("\n")
    )
}
