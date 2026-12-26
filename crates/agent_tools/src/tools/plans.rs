//! Planning work, and doing a part of a plan.

use agent_hub_client::{
    AskManager, Branch, BranchDecision, BranchId, ChangeBranch, ChangePlan, DecideBranch,
    DecideStep, Finish, HearUser, Plan, PlanId, PlanState, ProjectState, ProposePlan, Remember,
    Role, Seat, Step, StepDecision, StepId, Tell, Tool, Verdict,
};
use agent_launch::agent_name;
use anyhow::{Context as _, Result, bail};

use super::reports::{open_plans, report_branch, report_plan, report_step};
use super::schema::Problems;
use super::words::{name_of, some_of};
use super::{Tools, drafts, input};

impl Tools {
    pub(super) fn propose_plan(
        &self,
        input: input::ProposePlan,
        mut problems: Problems,
        project: &ProjectState,
    ) -> Result<String> {
        let branches = drafts::branches(input.branches, None, project, &mut problems);
        problems.check()?;
        let plan = self.hub.call(ProposePlan {
            title: input.title,
            why_team: input.why_this_team,
            branches,
        })?;
        Ok(self.after_news(format!(
            "This is plan {}. The user sees it now and decides about it in the app. Nothing starts \
             before that. {}",
            plan.id,
            self.what_comes(plan.id)
        )))
    }

    /// `answer` with what the user did since the project manager last heard in front of
    /// it. The hub forgets what it tells, so this asks only once there is an answer.
    fn after_news(&self, answer: String) -> String {
        if !self.tools().contains(&Tool::ProposePlan) {
            return answer;
        }
        match self.hub.call(HearUser {}) {
            Ok(news) if !news.is_empty() => format!("{}\n\n{answer}", news.join("\n")),
            Ok(_) => answer,
            // What was asked for is done, so failing now would have it done twice.
            Err(error) => {
                log::warn!("hearing what the user did: {error:#}");
                answer
            }
        }
    }

    pub(super) fn change_plan(
        &self,
        input: input::ChangePlan,
        mut problems: Problems,
        project: &ProjectState,
    ) -> Result<String> {
        let id = PlanId(input.plan);
        // That the number is missing is a problem of its own.
        let plan = match input.plan {
            0 => None,
            _ => Some(plan(project, id)?),
        };
        let branches = drafts::branches(
            input.branches,
            plan.map(|plan| (plan, input.drop.as_slice())),
            project,
            &mut problems,
        );
        problems.check()?;
        let plan = self.hub.call(ChangePlan {
            id,
            why: input.why,
            branches,
        })?;
        Ok(format!(
            "The user sees the change to plan {} now and decides about it in the app. Until then \
             everything goes on as it was planned. {}",
            plan.id,
            self.what_comes(plan.id)
        ))
    }

    fn what_comes(&self, plan: PlanId) -> String {
        match self.hub.has_terminal() {
            true => "End your turn now. You get a message when there is something for you to do."
                .to_owned(),
            false => format!("Call check_plan with plan {plan} to see what was decided."),
        }
    }

    pub(super) fn check_plan(
        &self,
        input: input::CheckPlan,
        project: &ProjectState,
    ) -> Result<String> {
        let report = match input.plan {
            Some(id) => report_plan(plan(project, PlanId(id))?, &project.agents, self.tools()),
            None => open_plans(project, self.tools()),
        };
        Ok(self.after_news(report))
    }

    pub(super) fn plan_branch(
        &self,
        input: input::PlanBranch,
        mut problems: Problems,
        project: &ProjectState,
    ) -> Result<String> {
        let (_, branch) = self.own_branch(project)?;
        let steps = drafts::steps(input.steps, &input.drop, branch, project, &mut problems);
        problems.check()?;
        let why = input.why.unwrap_or_default();
        let plan = self.hub.call(ChangeBranch { steps, why })?;
        let steps = plan.branch(&branch.id).into_iter();
        let steps = steps.flat_map(|branch| branch.steps.iter());
        Ok(format!(
            "{} is planned with these steps: {}. They start by themselves, each as soon as what it \
             comes after is done. End your turn now. You get a message when all are done, when one \
             can't go on or when somebody asks you something.",
            branch.id,
            some_of(steps.map(|step| step.draft.id.0.as_str()))
        ))
    }

    pub(super) fn check_branch(
        &self,
        input: input::CheckBranch,
        project: &ProjectState,
    ) -> Result<String> {
        let (plan, branch) = self.own_branch(project)?;
        Ok(match input.step {
            Some(step) => report_step(step_of(branch, &step)?, &project.agents),
            None => report_branch(plan, branch, &project.agents),
        })
    }

    pub(super) fn send_back(
        &self,
        input: input::SendBack,
        project: &ProjectState,
    ) -> Result<String> {
        let input::SendBack { what, note } = input;
        let who = if self.role == Some(Role::BranchManager) {
            let (plan, branch) = self.own_branch(project)?;
            let step = step_of(branch, &what)?;
            self.hub.call(DecideStep {
                plan,
                branch: branch.id.clone(),
                step: step.draft.id.clone(),
                decision: StepDecision::SendBack { note },
            })?;
            format!("{} goes back to {}", step.draft.id, step.draft.who.name())
        } else {
            let (plan, branch) = running_branch(project, &what)?;
            self.hub.call(DecideBranch {
                plan,
                branch: branch.id.clone(),
                decision: BranchDecision::SendBack { note },
            })?;
            format!("{} is worked on again", branch.id)
        };
        Ok(format!(
            "{who}. End your turn now. You get a message when it is done."
        ))
    }

    pub(super) fn tell(&self, input: input::Tell) -> Result<String> {
        let input::Tell { to, message } = input;
        let told = self.hub.call(Tell { to, message })?;
        Ok(format!("{} gets your message.", told.name))
    }

    pub(super) fn ask_manager(&self, input: input::AskManager) -> Result<String> {
        let question = input.question;
        let asked = self.hub.call(AskManager { question })?;
        Ok(format!(
            "Your question goes to {}. End your turn now. The answer comes to you as a message.",
            name_of(asked.manager.as_ref())
        ))
    }

    pub(super) fn finish(&self, answer: String, verdict: Option<Verdict>) -> Result<String> {
        self.hub.call(Finish { answer, verdict })?;
        Ok(
            "Handed in. End your turn now. If something has to be changed, you get a message."
                .to_owned(),
        )
    }

    pub(super) fn remember(&self, input: input::Remember) -> Result<String> {
        self.hub.call(Remember { fact: input.fact })?;
        Ok("You will be told this the next time you work here.".to_owned())
    }

    /// The branch that the caller leads.
    fn own_branch<'a>(&self, project: &'a ProjectState) -> Result<(PlanId, &'a Branch)> {
        let seat = self
            .hub
            .caller_in(project)
            .and_then(|agent| agent.seat.as_ref());
        let Some(Seat::BranchManager { plan: id, branch }) = seat else {
            bail!("you don't lead a branch");
        };
        let branch = plan(project, *id)?.branch(branch);
        Ok((
            *id,
            branch.context("your branch is not in the plan any more")?,
        ))
    }
}

fn plan(project: &ProjectState, id: PlanId) -> Result<&Plan> {
    let mut plans = project.plans.iter();
    plans
        .find(|plan| plan.id == id)
        .with_context(|| format!("there is no plan {id} in this project"))
}

fn step_of<'a>(branch: &'a Branch, id: &str) -> Result<&'a Step> {
    let step = agent_name(id).map(StepId);
    step.and_then(|id| branch.step(&id)).with_context(|| {
        let steps = branch.steps.iter().map(|step| step.draft.id.0.as_str());
        format!("there is no step \"{id}\". There is: {}", some_of(steps))
    })
}

fn running_branch<'a>(project: &'a ProjectState, id: &str) -> Result<(PlanId, &'a Branch)> {
    let plans = project.plans.iter();
    let plans = plans.filter(|plan| plan.state == PlanState::Running);
    let branches = plans.flat_map(|plan| plan.branches.iter().map(|branch| (plan.id, branch)));
    let branches = branches.filter(|(_, branch)| !branch.state.is_over());
    let wanted = agent_name(id).map(BranchId);
    let mut found = branches
        .clone()
        .filter(|(_, branch)| Some(&branch.id) == wanted.as_ref());
    match (found.next(), found.next()) {
        (Some(found), None) => Ok(found),
        (Some((first, _)), Some((second, _))) => {
            bail!("plan {first} and plan {second} both have a branch {id}")
        }
        (None, _) => bail!(
            "there is no branch \"{id}\" at work. There is: {}",
            some_of(branches.map(|(_, branch)| branch.id.0.as_str()))
        ),
    }
}
