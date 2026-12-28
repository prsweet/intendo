//! What a whole plan may use, and what keeps its work from beginning. The hub goes by
//! this, and the chart shows it.

use serde::{Deserialize, Serialize};

use crate::{Account, AgentChoice, Branch, BranchState, Limit, Plan, PlanId, StepKind, StepState};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    /// How many agents may be at work at the same time, in all branches together.
    pub at_once: u32,
    /// Nothing new begins once this many tokens are used, as [`Spent::tokens`] counts
    /// them. `None` if there is no end.
    ///
    /// [`Spent::tokens`]: crate::Spent::tokens
    #[serde(default)]
    pub tokens: Option<u64>,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            at_once: 6,
            tokens: None,
        }
    }
}

/// Only for the editor: what a plan may use from now on, before it runs or while it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetBudget {
    pub before: Budget,
    pub plan: PlanId,
    pub budget: Budget,
}

impl Branch {
    /// How many agents are at work in it. Whoever leads it counts while it plans the
    /// first steps. After that it mostly waits for the others.
    pub fn at_work(&self) -> u32 {
        if self.state != BranchState::Working {
            return 0;
        }
        if self.steps.is_empty() {
            return 1;
        }
        let working = self.steps.iter();
        let working = working.filter(|step| step.state == StepState::Working);
        working.count() as u32
    }

    /// Who works in it first. It can begin once one of them can.
    pub fn begins_with(&self) -> impl Iterator<Item = &AgentChoice> {
        let manager = self.manager.as_ref().map(|manager| &manager.choice);
        let first = self.steps.iter().map(|step| &step.draft);
        let first = first
            .filter(|step| step.after.is_empty() && !matches!(step.kind, StepKind::Review { .. }));
        let first = first
            .map(|step| &step.who)
            .filter(move |_| manager.is_none());
        manager.into_iter().chain(first)
    }

    /// Whether it has begun, and none of its steps has.
    fn is_about_to_work(&self) -> bool {
        let mut steps = self.steps.iter();
        self.state == BranchState::Working
            && !self.steps.is_empty()
            && steps.all(|step| step.state == StepState::Waiting)
    }
}

impl Plan {
    pub fn at_work(&self) -> u32 {
        self.branches.iter().map(Branch::at_work).sum()
    }

    pub fn has_room(&self) -> bool {
        self.at_work() < self.budget.at_once
    }

    /// Whether there is room for one more branch, which those that have begun and did
    /// not get to work yet need themselves.
    pub fn has_room_for_a_branch(&self, waits_for_advice: impl Fn(&Branch) -> bool) -> bool {
        let branches = self.branches.iter();
        let about_to = branches
            .filter(|branch| branch.is_about_to_work() && !waits_for_advice(branch))
            .count();
        self.at_work() + (about_to as u32) < self.budget.at_once
    }

    /// Whether its tokens are used up, as far as the CLIs say what was used.
    pub fn is_used_up(&self) -> bool {
        let used = self.used_by(|_| true).map_or(0, |spent| spent.tokens());
        self.budget.tokens.is_some_and(|tokens| used >= tokens)
    }
}

impl Limit {
    /// Until when nothing is left of it. `None` also if it is not known when it will be
    /// new: trying is better than waiting for ever.
    pub fn used_up_until(&self, now_ms: u64) -> Option<u64> {
        let resets_ms = self.resets_ms.filter(|_| self.used_percent >= 100);
        resets_ms.filter(|resets_ms| *resets_ms > now_ms)
    }

    /// Whether it counts for `model`, which is `None` if the CLI chooses.
    fn is_for(&self, model: Option<&str>) -> bool {
        let model = model.unwrap_or_default().to_lowercase();
        let mut models = self.only_models.iter();
        self.only_models.is_empty() || models.any(|word| model.contains(word))
    }
}

impl Account {
    /// Until when an agent with this model can't do anything.
    pub fn used_up_until(&self, model: Option<&str>, now_ms: u64) -> Option<u64> {
        let limits = self.limits.iter().filter(|limit| limit.is_for(model));
        limits.filter_map(|limit| limit.used_up_until(now_ms)).max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(used_percent: u8, resets_ms: Option<u64>) -> Limit {
        Limit {
            name: "week".into(),
            used_percent,
            resets_ms,
            only_models: Vec::new(),
        }
    }

    fn until(limits: Vec<Limit>, model: Option<&str>) -> Option<u64> {
        let account = Account { plan: None, limits };
        account.used_up_until(model, 1_000)
    }

    #[test]
    fn a_subscription_is_used_up_until_its_last_full_limit_is_new() {
        assert_eq!(until(vec![limit(99, Some(5_000))], None), None);
        let both = vec![limit(100, Some(5_000)), limit(100, Some(9_000))];
        assert_eq!(until(both, None), Some(9_000));
        // It is new by now, though nobody has asked again.
        assert_eq!(until(vec![limit(100, Some(1_000))], None), None);
        assert_eq!(until(vec![limit(100, None)], None), None);
    }

    #[test]
    fn the_limit_of_one_model_does_not_stop_the_others() {
        let of_opus = Limit {
            only_models: vec!["opus".into()],
            ..limit(100, Some(5_000))
        };
        let until = |model| until(vec![of_opus.clone()], model);
        assert_eq!(until(Some("claude-Opus-5-6")), Some(5_000));
        assert_eq!(until(Some("haiku")), None);
        assert_eq!(until(None), None);
    }
}
