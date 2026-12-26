//! What keeps work from beginning though its turn has come: the budget of its plan, and
//! a subscription that is used up.

use agent_hub_client::{
    AgentChoice, Branch, Known, Plan, PlanId, PlanState, SetBudget, tokens_in_words,
};
use anyhow::{Result, bail};

use super::records::SavedPlan;
use super::usage::{RunsOn, who_sits};
use super::{Caller, Core};

/// A plan may use this many times of what is expected, because that is a guess.
const MARGIN: u64 = 2;

impl Core {
    pub fn set_budget(&mut self, caller: &Caller, set: SetBudget, now_ms: u64) -> Result<Plan> {
        let SetBudget { plan: id, budget } = set;
        if *caller != Caller::Editor {
            bail!("only the user decides what a plan may use");
        }
        let plan = self.plan(id)?;
        if !plan.state.is_open() {
            bail!("plan {id} is over");
        }
        if budget.at_once == 0 {
            bail!("at least one agent has to be able to work");
        }
        let is_running = plan.state == PlanState::Running;
        if is_running && plan.budget != budget {
            let project = plan.project.clone();
            let tokens = budget.tokens.map_or_else(
                || "as many tokens as it needs".to_owned(),
                |tokens| format!("{} tokens", tokens_in_words(tokens)),
            );
            let sentence = format!(
                "The user lets plan {id} use {tokens}, with at most {} at work at once.",
                budget.at_once
            );
            self.user_did(&project, sentence);
        }
        self.change_plan_of(id, |_, saved| saved.plan.budget = budget);
        self.advance(now_ms);
        Ok(self.plan(id)?.clone())
    }

    /// The tokens that a plan should do with: what it used, and some more than what is
    /// expected for all that is not over.
    pub(super) fn enough_tokens(&self, plan: &Plan) -> u64 {
        let saved = self.saved_in(&plan.project);
        let files = self.files.get(&plan.project);
        let known = Known {
            typical: &self.typical.of(&plan.project),
            saved: &saved,
            rules: files.and_then(|files| files.rules.as_ref()),
        };
        let open = plan.branches.iter().filter(|it| !it.state.is_over());
        let open = open.map(Branch::draft).collect::<Vec<_>>();
        let used = plan.used_by(|_| true).map_or(0, |spent| spent.tokens());
        used + MARGIN * known.of_plan(open.iter()).all()
    }

    /// Whoever approves more work wants it done too.
    pub(super) fn raise_budget(&mut self, id: PlanId) {
        let Some(saved) = self.plans.get(&id) else {
            return;
        };
        let enough = self.enough_tokens(&saved.plan);
        self.change_plan_of(id, |_, saved| {
            if let Some(tokens) = &mut saved.plan.budget.tokens {
                *tokens = enough.max(*tokens);
            }
        });
    }

    pub(super) fn may_begin_step(
        &mut self,
        saved: &SavedPlan,
        who: &AgentChoice,
        now_ms: u64,
    ) -> bool {
        saved.plan.has_room()
            && !saved.plan.is_used_up()
            && self.has_limits_left(&saved.plan.project, who, now_ms)
    }

    /// A branch that has begun keeps its place, so one that nobody could work on yet
    /// waits.
    pub(super) fn may_begin_branch(
        &mut self,
        saved: &SavedPlan,
        branch: &Branch,
        now_ms: u64,
    ) -> bool {
        if !saved.plan.has_room_for_a_branch() || saved.plan.is_used_up() {
            return false;
        }
        let project = &saved.plan.project;
        let mut first = branch.begins_with();
        first.any(|who| self.has_limits_left(project, who, now_ms))
    }

    /// Whether an agent could do anything now. If not, it is looked again once it can.
    pub(super) fn has_limits_left(
        &mut self,
        project: &str,
        who: &AgentChoice,
        now_ms: u64,
    ) -> bool {
        let RunsOn { cli, model } = self.runs_on(project, who);
        let until_ms = self.used_up_until(cli.as_deref(), model.as_deref(), now_ms);
        if let Some(until_ms) = until_ms {
            self.wait_for_limits(until_ms);
        }
        until_ms.is_none()
    }

    /// Until when the agent that runs there can't do anything.
    pub(super) fn waits_until(&self, address: &str, now_ms: u64) -> Option<u64> {
        let RunsOn { cli, model } = self.runs_on_now(address);
        self.used_up_until(cli.as_deref(), model.as_deref(), now_ms)
    }

    /// What the agent that runs there is, by its program. Whoever stops right after they
    /// began has not shown that yet, and then the plan says it.
    pub(super) fn runs_on_now(&self, address: &str) -> RunsOn {
        let planned = self.plan_of_seat(address).and_then(|(plan, seat)| {
            let saved = self.plans.get(&plan)?;
            let (_, choice) = who_sits(saved, &seat)?;
            Some(self.runs_on(&saved.plan.project, choice?))
        });
        let shown = self.terminals.get(address).and_then(|it| it.last_cli);
        let shown = shown.map(|cli| cli.id.to_owned());
        match planned {
            Some(RunsOn { cli, model }) => RunsOn {
                cli: shown.or(cli),
                model,
            },
            None => RunsOn {
                cli: shown,
                model: None,
            },
        }
    }

    pub(super) fn wait_for_limits(&mut self, until_ms: u64) {
        self.waits_for_limits = true;
        self.wake_at(until_ms);
    }

    /// Whether something has to wait for the user's limits. They can be new again before
    /// their time, for example after the user paid for more.
    pub fn waits_for_limits(&self) -> bool {
        self.waits_for_limits
    }

    fn used_up_until(&self, cli: Option<&str>, model: Option<&str>, now_ms: u64) -> Option<u64> {
        let cli = self.clis.iter().find(|it| Some(it.id.as_str()) == cli)?;
        cli.account.as_ref()?.used_up_until(model, now_ms)
    }
}
