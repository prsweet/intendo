//! Planning work, and doing a part of a plan.

use agent_hub_client::{
    About, AskManager, Base, Branch, BranchDecision, BranchId, ChangeBranch, ChangePlan,
    DecideBranch, DecideStep, Finish, HearUser, Plan, PlanId, PlanState, ProjectState, ProposePlan,
    Remember, Role, Seat, Step, StepDecision, StepId, Tell, TellUser, TryOut, Verdict,
};
use agent_launch::agent_name;
use anyhow::{Context as _, Result, bail};

use super::definitions::{Context, Draft, Input};
use super::reports::{open_plans, report_branch, report_plan, report_step};
use super::schema::Problems;
use super::words::{name_of, some_of};
use super::{ToolOutput, Tools, drafts, input};

impl Draft for input::ProposePlan {
    type Ready = ProposePlan;

    fn check(self, context: &Context, problems: &mut Problems) -> Result<ProposePlan> {
        Ok(ProposePlan {
            title: self.title,
            asked: self.user_asked,
            why_team: self.why_this_team,
            branches: drafts::branches(self.branches, None, context.project, problems),
        })
    }

    fn run(ready: ProposePlan, Context { tools, .. }: Context) -> Result<ToolOutput> {
        let plan = tools.hub.call(ready)?;
        Ok(tools.after_news(format!(
            "This is plan {}. The user sees it now and decides about it in the app. Nothing starts \
             before that. {}",
            plan.id,
            tools.what_comes(&plan)
        )))
    }
}

impl Draft for input::ChangePlan {
    type Ready = ChangePlan;

    fn check(self, context: &Context, problems: &mut Problems) -> Result<ChangePlan> {
        let project = context.project;
        let id = PlanId(self.plan);
        // That the number is missing is a problem of its own.
        let plan = match self.plan {
            0 => None,
            _ => Some((plan(project, id)?, self.drop.as_slice())),
        };
        Ok(ChangePlan {
            id,
            asked: self.user_asked.unwrap_or_default(),
            why: self.why,
            branches: drafts::branches(self.branches, plan, project, problems),
        })
    }

    fn run(ready: ChangePlan, Context { tools, .. }: Context) -> Result<ToolOutput> {
        let plan = tools.hub.call(ready)?;
        Ok(tools.after_news(format!(
            "The user sees the change to plan {} now and decides about it in the app. Until then \
             everything goes on as it was planned. {}",
            plan.id,
            tools.what_comes(&plan)
        )))
    }
}

impl Input for input::CheckPlan {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let Context { tools, project, .. } = context;
        let audience = tools.audience();
        let report = match self.plan {
            Some(id) => report_plan(plan(project, PlanId(id))?, project, audience),
            None => open_plans(project, audience),
        };
        Ok(tools.after_news(report))
    }
}

impl Draft for input::TryOut {
    /// `None` only with a problem.
    type Ready = Option<TryOut>;

    fn check(self, context: &Context, problems: &mut Problems) -> Result<Option<TryOut>> {
        let who = drafts::agent(self.agent, Role::Runner, context.project, problems);
        Ok(who.map(|who| TryOut {
            claim: self.claim,
            how: self.how.unwrap_or_default(),
            who,
        }))
    }

    fn run(ready: Option<TryOut>, context: Context) -> Result<ToolOutput> {
        let Context { tools, project, .. } = context;
        tools
            .hub
            .call(ready.context("nobody is named who tries it")?)?;
        let stopped = project.try_outs.iter();
        let stopped = stopped.map(|it| format!("This stopped the one before: {}\n", it.claim));
        Ok(format!(
            "{}Somebody tries it out now, in a copy of the project as it is at this moment. Say so \
             in one sentence and end your turn. The answer comes to you as a message.",
            stopped.collect::<String>()
        )
        .into())
    }
}

impl Draft for input::PlanBranch {
    type Ready = ChangeBranch;

    fn check(self, context: &Context, problems: &mut Problems) -> Result<ChangeBranch> {
        let project = context.project;
        let (_, branch) = context.tools.own_branch(project)?;
        Ok(ChangeBranch {
            steps: drafts::steps(self.steps, &self.drop, branch, project, problems),
            why: self.why.unwrap_or_default(),
        })
    }

    fn run(ready: ChangeBranch, Context { tools, project, .. }: Context) -> Result<ToolOutput> {
        let (_, branch) = tools.own_branch(project)?;
        let plan = tools.hub.call(ready)?;
        let steps = plan.branch(&branch.id).into_iter();
        let steps = steps.flat_map(|branch| branch.steps.iter());
        Ok(format!(
            "{} is planned with these steps: {}. They start by themselves, each as soon as what it \
             comes after is done. The user sees them in the app, so end your turn now without \
             describing them. You get a message when all are done, when one can't go on or when \
             somebody asks you something.",
            branch.id,
            some_of(steps.map(|step| step.draft.id.0.as_str()))
        )
        .into())
    }
}

impl Input for input::CheckBranch {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let Context { tools, project, .. } = context;
        let (plan, branch) = tools.own_branch(project)?;
        let report = match self.step {
            Some(step) => report_step(step_of(branch, &step)?, &project.agents),
            None => report_branch(plan, branch, &project.agents),
        };
        Ok(report.into())
    }
}

const COMES_BACK: &str = "End your turn now. You get a message when it is done.";

impl Input for input::SendStepBack {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let Context { tools, project, .. } = context;
        let (plan, branch) = tools.own_branch(project)?;
        let input::SendBack { what, note } = self.0;
        let step = &step_of(branch, &what)?.draft;
        tools.hub.call(DecideStep {
            plan,
            branch: branch.id.clone(),
            step: step.id.clone(),
            decision: StepDecision::SendBack { note },
        })?;
        let who = step.who.name();
        Ok(format!("{} goes back to {who}. {COMES_BACK}", step.id).into())
    }
}

impl Input for input::SendBranchBack {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let Context { tools, project, .. } = context;
        let input::SendBack { what, note } = self.0;
        let (plan, branch) = running_branch(project, &what)?;
        tools.hub.call(DecideBranch {
            plan,
            branch: branch.id.clone(),
            decision: BranchDecision::SendBack { note },
        })?;
        Ok(format!("{} is worked on again. {COMES_BACK}", branch.id).into())
    }
}

impl Input for input::Tell {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let Self { to, message } = self;
        let told = context.tools.hub.call(Tell { to, message })?;
        Ok(format!("{} gets your message.", told.name).into())
    }
}

impl Input for input::TellUser {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let text = self.message;
        context.tools.hub.call(TellUser { text })?;
        Ok("The user has it. End your turn, unless there is more to do.".into())
    }
}

impl Input for input::AskManager {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let question = self.question;
        let asked = context.tools.hub.call(AskManager { question })?;
        Ok(format!(
            "Your question goes to {}. End your turn now. The answer comes to you as a message.",
            name_of(asked.manager.as_ref())
        )
        .into())
    }
}

impl Input for input::Finish {
    fn run(self, context: Context) -> Result<ToolOutput> {
        context.tools.finish(self.answer, None)
    }
}

impl Input for input::FinishBranch {
    fn run(self, context: Context) -> Result<ToolOutput> {
        context.tools.finish(self.answer, None)
    }
}

impl Input for input::FinishVerdict {
    fn run(self, context: Context) -> Result<ToolOutput> {
        context.tools.finish(self.answer, self.verdict)
    }
}

impl Input for input::FinishTryOut {
    fn run(self, context: Context) -> Result<ToolOutput> {
        context.tools.finish(self.answer, self.is_so.verdict())
    }
}

impl Input for input::Remember {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let about = self.about.unwrap_or_default();
        let tools = context.tools;
        tools.remember(self.fact, self.instead_of, about, &self.users_words)
    }
}

impl Input for input::RememberOnBranch {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let about = self.about.unwrap_or_default();
        let tools = context.tools;
        tools.remember(self.fact, self.instead_of, about, &self.users_words)
    }
}

impl Input for input::RememberForAll {
    fn run(self, context: Context) -> Result<ToolOutput> {
        let tools = context.tools;
        let about = About::Project;
        tools.remember(self.fact, self.instead_of, about, &self.users_words)
    }
}

impl Tools {
    /// `answer` with what the user did since the project manager last heard in front of
    /// it. The hub forgets what it tells, so this asks only once there is an answer.
    fn after_news(&self, answer: String) -> ToolOutput {
        match self.hub.call(HearUser {}) {
            Ok(news) if !news.is_empty() => format!("{}\n\n{answer}", news.join("\n")).into(),
            Ok(_) => answer.into(),
            // What was asked for is done, so failing now would have it done twice.
            Err(error) => {
                log::warn!("hearing what the user did: {error:#}");
                answer.into()
            }
        }
    }

    fn what_comes(&self, plan: &Plan) -> String {
        let next = match self.hub.has_terminal() {
            true => "Everything in it is shown there, so don't describe it. End your turn now, \
                     with no more than what the user has to know or decide and can't see there. You \
                     get a message when there is something for you to do."
                .to_owned(),
            false => format!("Call check_plan with plan {} to see what was decided.", plan.id),
        };
        let named_base = match &plan.change {
            Some(change) => change.branches.iter().any(|branch| {
                matches!(branch.from, Base::Commit(_))
                    && plan
                        .branch(&branch.id)
                        .is_none_or(|old| old.from != branch.from)
            }),
            None => plan
                .branches
                .iter()
                .any(|branch| matches!(branch.from, Base::Commit(_))),
        };
        if named_base {
            return format!(
                "When starts_from selects a local git branch, merging updates that branch alone. \
                 Check the destination with check_plan once the branch starts. {next}"
            );
        }
        next
    }

    fn finish(&self, answer: String, verdict: Option<Verdict>) -> Result<ToolOutput> {
        self.look.finish(|screen| {
            self.hub.call(Finish {
                answer,
                verdict,
                screen,
            })
        })?;
        Ok(
            "Handed in. End your turn now, without saying any of it again. If something has to be \
             changed, you get a message."
                .into(),
        )
    }

    fn remember(
        &self,
        fact: String,
        instead_of: Option<String>,
        about: About,
        users_words: &str,
    ) -> Result<ToolOutput> {
        let is_only_taken_back = fact.trim().is_empty();
        let users_words = match users_words.trim() {
            words if words.eq_ignore_ascii_case("none") => String::new(),
            words => words.to_owned(),
        };
        self.hub.call(Remember {
            fact,
            instead_of,
            about,
            users_words,
        })?;
        Ok(match about {
            _ if is_only_taken_back => "Nobody who starts from now on is told that any more.",
            About::Project => "Everybody who starts in this project from now on is told this.",
            About::Branch => "Everybody who starts on this branch from now on is told this.",
            About::Yourself => "You are told this whenever you start in this project.",
        }
        .into())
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

pub(super) fn running_branch<'a>(
    project: &'a ProjectState,
    id: &str,
) -> Result<(PlanId, &'a Branch)> {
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
        (None, _) => {
            let previous = project
                .plans
                .iter()
                .rev()
                .find(|plan| wanted.as_ref().is_some_and(|id| plan.branch(id).is_some()));
            if let Some(plan) = previous {
                let reason = match plan.state {
                    PlanState::Cancelled => "was cancelled",
                    PlanState::Proposed | PlanState::ChangesWanted { .. } => {
                        "has not been approved"
                    }
                    PlanState::Running | PlanState::Done => "has closed this branch",
                };
                bail!(
                    "branch \"{id}\" is not at work. Plan {} {reason}. Call check_plan with plan {} for details.",
                    plan.id,
                    plan.id
                );
            }
            let names = some_of(branches.map(|(_, branch)| branch.id.0.as_str()));
            if names.is_empty() {
                bail!("there are no branches at work");
            }
            bail!("there is no branch \"{id}\" at work. There is: {names}");
        }
    }
}
