//! The calls about plans: proposing one and deciding about it.

use agent_files::AgentFile;
use agent_hub_client::{
    AgentChoice, Branch, BranchDecision, BranchDraft, BranchId, BranchState, ChosenAgent,
    DecideBranch, DecidePlan, Decision, Merging, NewAgent, Plan, PlanId, PlanState, ProposePlan,
    StepDraft, StepKind, Tool,
};
use anyhow::{Context as _, Result, bail};

use super::merging::{first_phase, leave, set_merging};
use super::past::What;
use super::records::{Leftover, LeftoverStep, SavedPlan};
use super::returns::send_branch_back;
use super::{Answer, Caller, Core, Effect, Job, Ticket};

impl Core {
    pub fn propose(&mut self, caller: &Caller, proposal: ProposePlan, now_ms: u64) -> Result<Plan> {
        self.allow(caller, Tool::ProposePlan)?;
        self.require_herdr()?;
        let by = self.party_of(caller)?;
        let (_, project) = self.place_of(caller, None)?;
        let title = proposal.title.trim().to_owned();
        if title.is_empty() {
            bail!("the plan needs a title");
        }
        let branches = proposal
            .branches
            .into_iter()
            .map(|mut draft| {
                self.tidy(project.id(), &mut draft);
                Branch::new(draft)
            })
            .collect::<Vec<_>>();
        self.check_branches(project.id(), &branches)?;
        let former = self
            .plans
            .iter()
            .filter(|(_, saved)| {
                saved.plan.project == project.id()
                    && self.has_proposed(caller, &by, saved)
                    && matches!(
                        saved.plan.state,
                        PlanState::Proposed | PlanState::ChangesWanted { .. }
                    )
            })
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in former {
            self.change_plan_of(id, |_, saved| saved.plan.state = PlanState::Cancelled);
        }
        let id = self.next_plan();
        let project_id = project.id().to_owned();
        let mut plan = Plan {
            why_team: proposal.why_team.trim().to_owned(),
            ..Plan::new(id, project_id, title, by, now_ms, branches)
        };
        plan.budget.tokens = Some(self.enough_tokens(&plan));
        let mut saved = SavedPlan::new(plan.clone(), project.root().to_owned());
        saved.begun_ms = self.turn_began_ms(caller).unwrap_or(now_ms);
        if let Caller::Assistant { chat, .. } = caller {
            saved.chat = chat.clone();
        }
        if let Some(asked) = What::quoted(&proposal.asked) {
            saved.keep(now_ms, None, None, asked);
        }
        self.add_plan(saved);
        self.has_answered(caller);
        self.advance(now_ms);
        Ok(plan)
    }

    pub(super) fn next_plan(&mut self) -> PlanId {
        self.last_plan += 1;
        PlanId(self.last_plan)
    }

    pub(super) fn add_plan(&mut self, saved: SavedPlan) {
        self.changed_plans.insert(saved.plan.id);
        self.plans.insert(saved.plan.id, saved);
    }

    /// Settles what a proposal says in more than one way.
    pub(super) fn tidy(&self, project: &str, draft: &mut BranchDraft) {
        draft.manager = draft
            .manager
            .take()
            .map(|choice| self.settled(project, choice));
        for step in &mut draft.steps {
            self.tidy_step(project, step);
        }
    }

    pub(super) fn tidy_step(&self, project: &str, step: &mut StepDraft) {
        step.who = self.settled(project, step.who.clone());
        if let StepKind::Write { check } = &mut step.kind
            && check.as_ref().is_some_and(|it| it.trim().is_empty())
        {
            *check = None;
        }
    }

    /// The new agents that an approval needs, which have to be saved before
    /// [`Core::decide_plan`].
    pub fn agents_to_save(&self, decide: &DecidePlan) -> Result<Vec<AgentFile>> {
        let Decision::Approve { choices, .. } = &decide.decision else {
            return Ok(Vec::new());
        };
        let saved = self
            .plans
            .get(&decide.id)
            .with_context(|| format!("there is no plan {}", decide.id))?;
        let proposed = match &saved.plan.change {
            Some(change) => saved.plan.follow(change.branches.clone()),
            None => saved.plan.branches.clone(),
        };
        let branches = chosen(&proposed, choices)?;
        self.check_branches(&saved.plan.project, &branches)?;
        let everybody = branches.iter().flat_map(|branch| {
            let manager = branch.manager.iter().map(|it| &it.choice);
            manager.chain(branch.steps.iter().map(|step| &step.draft.who))
        });
        self.new_among(&saved.plan.project, everybody)
    }

    /// Those that are not saved yet, as they are to be saved.
    pub(super) fn new_among<'a>(
        &self,
        project: &str,
        everybody: impl Iterator<Item = &'a AgentChoice>,
    ) -> Result<Vec<AgentFile>> {
        let mut new = Vec::<NewAgent>::new();
        for choice in everybody {
            let AgentChoice::New(agent) = choice else {
                continue;
            };
            match new.iter().find(|it| it.name == agent.name) {
                None => new.push(agent.clone()),
                Some(other) if other.is_same(agent) => {}
                Some(_) => bail!("two different new agents are called {}", agent.name),
            }
        }
        Ok(new
            .into_iter()
            .filter(|agent| self.find_saved(project, &agent.name).is_none())
            .map(|agent| AgentFile {
                name: agent.name,
                description: String::new(),
                program: agent_files::Program::Cli {
                    id: agent.cli,
                    model: agent.model,
                    effort: agent.effort,
                },
                instructions: agent.instructions,
                for_all_projects: false,
            })
            .collect())
    }

    /// The project manager would otherwise go by what it proposed.
    pub(super) fn tell_what_differs(
        &mut self,
        plan: &Plan,
        proposed: &[Branch],
        approved: &[Branch],
    ) {
        let differences = proposed
            .iter()
            .zip(approved)
            .flat_map(|(proposed, approved)| differences(proposed, approved))
            .collect::<Vec<_>>();
        if !differences.is_empty() {
            let sentence = format!(
                "The user approved plan {} with changes: {}.",
                plan.id,
                differences.join(", ")
            );
            self.user_did(&plan.project, sentence);
        }
    }

    /// New agents are saved by the time a plan runs.
    pub(super) fn saved_now(&self, project: &str, branches: &mut [Branch]) {
        let everybody = branches.iter_mut().flat_map(|branch| {
            let manager = branch.manager.iter_mut().map(|it| &mut it.choice);
            manager.chain(branch.steps.iter_mut().map(|step| &mut step.draft.who))
        });
        for choice in everybody {
            if let AgentChoice::New(agent) = choice {
                *choice = self.once_saved(project, agent.clone());
            }
        }
    }

    pub fn decide_plan(
        &mut self,
        caller: &Caller,
        decide: DecidePlan,
        now_ms: u64,
    ) -> Result<Plan> {
        if *caller != Caller::Editor {
            bail!("only the user decides about a plan");
        }
        let DecidePlan { id, decision } = decide;
        let plan = self.plan(id)?.clone();
        let kept = What::decided(&decision, plan.change.is_some());
        if plan.change.is_some() {
            let is_discarded = decision == Decision::Cancel;
            self.decide_change(&plan, decision, now_ms)?;
            if is_discarded {
                let sentence = format!("The user discarded the change to plan {id}.");
                self.user_did(&plan.project, sentence);
            }
            self.change_plan_of(id, |_, saved| saved.keep(now_ms, None, None, kept));
            self.advance(now_ms);
            return Ok(self.plan(id)?.clone());
        }
        match decision {
            Decision::Approve { choices, limits } => {
                if plan.state != PlanState::Proposed {
                    bail!("plan {id} does not wait to be approved");
                }
                self.require_herdr()?;
                let mut branches = chosen(&plan.branches, &choices)?;
                for (branch, limit) in limits {
                    let found = branches.iter_mut().find(|it| it.id == branch);
                    found
                        .with_context(|| format!("there is no branch {branch}"))?
                        .limit = limit;
                }
                self.check_branches(&plan.project, &branches)?;
                self.tell_what_differs(&plan, &plan.branches, &branches);
                self.saved_now(&plan.project, &mut branches);
                self.change_plan_of(id, |_, saved| {
                    saved.plan.branches = branches;
                    saved.plan.state = PlanState::Running;
                });
            }
            Decision::AskForChanges { note } => {
                if plan.state != PlanState::Proposed {
                    bail!("plan {id} does not wait to be approved");
                }
                let note = note.trim().to_owned();
                if note.is_empty() {
                    bail!("say what should be different");
                }
                self.change_plan_of(id, |_, saved| {
                    saved.letters.push(format!(
                        "The user wants plan {id} changed:\n{note}\n\nPropose it again with \
                         `propose_plan`."
                    ));
                    saved.plan.state = PlanState::ChangesWanted { note };
                });
            }
            Decision::Cancel => {
                if !plan.state.is_open() {
                    bail!("plan {id} is over already");
                }
                self.change_plan_of(id, |core, saved| {
                    let ids = saved.plan.branches.iter().map(|it| it.id.clone());
                    for branch in ids.collect::<Vec<_>>() {
                        core.drop_branch(saved, &branch);
                    }
                    saved.plan.state = PlanState::Cancelled;
                });
                let mut news = format!("The user stopped plan {id}.");
                for branch in &plan.branches {
                    if let Some(place) = &branch.place
                        && branch.steps.iter().any(|step| step.commit().is_some())
                    {
                        news.push_str(&format!(
                            " Accepted work on `{}` was on `{}`. Stopping did not merge it into `{}`.",
                            branch.id, place.git_branch, place.into
                        ));
                    }
                }
                self.user_did(&plan.project, news);
            }
        }
        self.change_plan_of(id, |_, saved| saved.keep(now_ms, None, None, kept));
        self.advance(now_ms);
        Ok(self.plan(id)?.clone())
    }

    /// Answered with [`Effect::Answer`], for a push once git is done. How a merge goes
    /// is in the state of the branch.
    pub fn decide_branch(
        &mut self,
        caller: &Caller,
        decide: DecideBranch,
        now_ms: u64,
    ) -> Result<Ticket> {
        let DecideBranch {
            plan,
            branch,
            decision,
        } = decide;
        if *caller != Caller::Editor {
            let is_send_back = matches!(decision, BranchDecision::SendBack { .. });
            let is_proposer = self.party_of(caller)?.is(&self.plan(plan)?.by);
            if !(is_send_back && is_proposer) {
                bail!("only the user decides about a branch");
            }
            self.allow(caller, Tool::SendBack)?;
        }
        let project_plan = self.plan(plan)?;
        if project_plan.state != PlanState::Running {
            bail!("plan {plan} is not running");
        }
        let found = project_plan.branch(&branch);
        let found = found
            .with_context(|| format!("there is no branch {branch}"))?
            .clone();
        if found.state.is_over() {
            bail!("{branch} is closed already");
        }
        // The user can still think better of it while the checks run.
        let is_checking = found.merging() == Some(&Merging::Checking);
        if found.is_merging() && !(is_checking && *caller == Caller::Editor) {
            bail!("{branch} is being merged");
        }
        let ready = || match (&found.state, &found.place) {
            (BranchState::Ready { .. }, _) if found.only_looks() => {
                bail!("{branch} changed nothing, so there is nothing to merge or push")
            }
            (BranchState::Ready { .. }, Some(place)) => Ok(place.clone()),
            _ => bail!("only a branch that is ready can be merged or pushed"),
        };
        let project_plan_id = project_plan.project.clone();
        let ticket = match decision {
            BranchDecision::Merge | BranchDecision::MergeUnchecked => {
                ready()?;
                let is_unchecked = decision == BranchDecision::MergeUnchecked;
                let phase = first_phase(&found, is_unchecked);
                self.change_plan_of(plan, |_, saved| {
                    if let Some((_, record)) = saved.branch_mut(&branch) {
                        record.forget_obstacles();
                    }
                    set_merging(saved, &branch, Some(phase));
                });
                self.answer_now(plan)?
            }
            BranchDecision::StopMerge => {
                if !is_checking {
                    bail!("{branch} is not being checked, so there is nothing to stop");
                }
                self.change_plan_of(plan, |_, saved| set_merging(saved, &branch, None));
                self.answer_now(plan)?
            }
            BranchDecision::Push => {
                let place = ready()?;
                let job = Job::Push {
                    branch: place,
                    from: found.from.clone(),
                };
                self.change_plan_of(plan, |core, saved| {
                    if core.has_job(saved.plan.id, &branch, None) {
                        bail!("git is busy with {branch}, try again in a moment");
                    }
                    Ok(core.start_job(saved, &branch, None, job))
                })
                .context("that plan is gone")??
            }
            BranchDecision::SendBack { note } => {
                let note = note.trim().to_owned();
                if note.is_empty() {
                    bail!("say what should be different");
                }
                let who = self.sender(caller)?;
                let send = |saved: &mut SavedPlan| send_branch_back(saved, &branch, &who, &note);
                self.change_plan_of(plan, |_, saved| send(saved))
                    .context("that plan is gone")??;
                if *caller == Caller::Editor {
                    self.keep_of(plan, &branch, What::said(&note), now_ms);
                    let sentence = format!("The user sent `{branch}` back: {note}");
                    self.user_did(&project_plan_id, sentence);
                }
                self.has_answered(caller);
                self.answer_now(plan)?
            }
            BranchDecision::Close => {
                let is_ready = matches!(found.state, BranchState::Ready { .. });
                if !is_ready || !found.only_looks() {
                    bail!(
                        "only a branch that is ready and changed nothing can be closed like this"
                    );
                }
                self.change_plan_of(plan, |_, saved| {
                    leave(saved, &branch, |summary| BranchState::Finished { summary });
                });
                self.keep_of(plan, &branch, What::Closed, now_ms);
                let sentence = format!("The user has read `{branch}` and closed it.");
                self.user_did(&project_plan_id, sentence);
                self.answer_now(plan)?
            }
            BranchDecision::Drop => {
                self.change_plan_of(plan, |core, saved| core.drop_branch(saved, &branch));
                self.keep_of(plan, &branch, What::Dropped, now_ms);
                let sentence = format!("The user discarded `{branch}`.");
                self.user_did(&project_plan_id, sentence);
                self.answer_now(plan)?
            }
        };
        self.advance(now_ms);
        Ok(ticket)
    }

    fn keep_of(&mut self, plan: PlanId, branch: &BranchId, what: What, now_ms: u64) {
        self.change_plan_of(plan, |_, saved| {
            saved.keep(now_ms, Some(branch), None, what);
        });
    }

    fn answer_now(&mut self, plan: PlanId) -> Result<Ticket> {
        let answer = Answer::Plan(self.plan(plan)?.clone());
        let ticket = self.next_ticket();
        self.effects.push(Effect::Answer(ticket, Ok(answer)));
        Ok(ticket)
    }

    /// Stops everybody who works on a branch. Its folders go, its git branch stays.
    pub(super) fn drop_branch(&mut self, saved: &mut SavedPlan, id: &BranchId) {
        self.call_off(&saved.manager_seat(id));
        let Some((branch, record)) = saved.branch_mut(id) else {
            return;
        };
        if branch.state.is_over() {
            return;
        }
        branch.state = BranchState::Dropped;
        if let Some(manager) = &mut branch.manager {
            manager.agent = None;
        }
        record.forget_changes();
        record.talk.end();
        let place = branch.place.take();
        let mut left = Vec::new();
        let mut steps = Vec::new();
        for step in &mut branch.steps {
            steps.push(step.draft.id.clone());
            step.agent = None;
            if let Some(step_record) = record.steps.get_mut(&step.draft.id) {
                step_record.handover = None;
                step_record.talk.end();
                left.extend(LeftoverStep::of(step, step_record));
            }
        }
        for step in steps {
            self.call_off(&saved.employee_seat(id, &step));
        }
        let steps = left.into_iter().map(|step| Leftover {
            branch: id.clone(),
            place: place.clone(),
            step: Some(step),
        });
        saved.leftovers.extend(steps);
        if place.is_some() {
            saved.leftovers.push(Leftover {
                branch: id.clone(),
                place,
                step: None,
            });
        }
    }
}

/// What the user decided about a branch, both of which have the same steps.
fn differences(proposed: &Branch, approved: &Branch) -> Vec<String> {
    let id = &approved.id;
    let leads = |branch: &Branch| branch.manager.as_ref().map(|it| it.choice.clone());
    let leader = leads(approved)
        .filter(|choice| !leads(proposed).is_some_and(|before| before.runs_like(choice)));
    let steps = proposed.steps.iter().zip(&approved.steps);
    let steps = steps
        .filter(|(proposed, approved)| !proposed.draft.who.runs_like(&approved.draft.who))
        .map(|(_, step)| {
            let who = in_words(&step.draft.who);
            format!("step `{}` of `{id}` goes to {who}", step.draft.id)
        });
    let limit = (proposed.limit != approved.limit)
        .then(|| format!("`{id}` has up to {} agents at once", approved.limit));
    leader
        .map(|leader| format!("`{id}` is led by {}", in_words(&leader)))
        .into_iter()
        .chain(steps)
        .chain(limit)
        .collect()
}

fn in_words(choice: &AgentChoice) -> String {
    let (name, model, effort) = match choice {
        AgentChoice::Saved {
            name,
            model,
            effort,
            ..
        } => (name, model, effort),
        AgentChoice::New(agent) => (&agent.name, &agent.model, &agent.effort),
    };
    let model = model.iter().map(|model| format!(" on {model}"));
    let effort = effort.iter().map(|effort| format!(" with {effort} effort"));
    std::iter::once(format!("`{name}`"))
        .chain(model)
        .chain(effort)
        .collect()
}

/// The branches with whoever the user gave a branch or step to.
pub(super) fn chosen(branches: &[Branch], choices: &[ChosenAgent]) -> Result<Vec<Branch>> {
    let mut branches = branches.to_vec();
    for ChosenAgent { branch, step, who } in choices {
        let found = branches
            .iter_mut()
            .find(|it| it.id == *branch)
            .with_context(|| format!("there is no branch {branch}"))?;
        match step {
            Some(step) => {
                let step = found
                    .steps
                    .iter_mut()
                    .find(|it| it.draft.id == *step)
                    .with_context(|| format!("there is no step {step}"))?;
                step.draft.who = who.clone();
                step.is_users_choice = true;
            }
            None => {
                found
                    .manager
                    .as_mut()
                    .with_context(|| format!("{branch} has no manager"))?
                    .choice = who.clone();
            }
        }
    }
    Ok(branches)
}
