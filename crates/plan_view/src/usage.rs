//! What a plan uses of the user's limits: expected first, and real once that is known.

use agent_hub_client::{
    AgentChoice, Basis, BranchDraft, Known, Role, Seat, Share, StepState, tokens_in_words,
};
use ui::prelude::*;

use crate::PlanView;
use crate::layout::Spot;
use crate::tree::{Mark, Tree};

/// Above this many percent of a limit, a plan may not get to its end.
const TIGHT_PERCENT: u8 = 80;

const HOW_COUNTED: &str = "Counted as the companies price them: writing counts five times, \
                           reading something again a tenth.";

/// What the agent of one card uses.
pub(crate) struct Tokens {
    pub(crate) label: SharedString,
    pub(crate) explained: SharedString,
}

/// What is left for the CLIs of a plan.
pub(crate) struct LimitsLeft {
    pub(crate) text: SharedString,
    pub(crate) is_tight: bool,
}

impl PlanView {
    fn known(&self) -> Known<'_> {
        Known {
            typical: &self.typical,
            saved: &self.options.saved,
            rules: self.rules.as_ref(),
        }
    }

    /// Something that the user can make cheaper for all plans.
    pub(crate) fn heavy_rules(&self) -> Option<String> {
        let rules = self.rules.as_ref().filter(|rules| rules.are_heavy())?;
        let rules = rules.in_words();
        Some(format!(
            "{rules} The project manager can plan to shorten it."
        ))
    }

    /// Of whoever sits on this card. `None` if nobody knows and nobody will.
    pub(crate) fn tokens_of(&self, spot: &Spot) -> Option<Tokens> {
        let tree = self.tree.as_ref()?;
        let plan = &tree.plan;
        let is_open = plan.state.is_open();
        let (seat, role, choice, is_to_come) = match spot {
            Spot::ProjectManager => (Seat::ProjectManager, Role::ProjectManager, None, is_open),
            Spot::ToBePlanned(_) => {
                let roles = [Role::Writer, Role::Reviewer].into_iter();
                let tokens = roles.map(|role| self.known().estimate(role, None).tokens);
                return Some(expected(tokens.sum(), Basis::Guess));
            }
            Spot::At(place) => {
                let (branch, step) = self.find(place)?;
                let (plan, id) = (plan.id, branch.branch.id.clone());
                match step {
                    Some(step) => (
                        Seat::Employee {
                            plan,
                            branch: id,
                            step: step.step.draft.id.clone(),
                        },
                        step.step.draft.kind.role(),
                        Some(self.edits().agent(place, &step.step.draft.who)),
                        !matches!(step.step.state, StepState::Done { .. })
                            && step.mark != Mark::Gone,
                    ),
                    None => {
                        let manager = branch.branch.manager.as_ref()?;
                        (
                            Seat::BranchManager { plan, branch: id },
                            Role::BranchManager,
                            Some(self.edits().agent(place, &manager.choice)),
                            !branch.branch.state.is_over() && branch.mark != Mark::Gone,
                        )
                    }
                }
            }
        };
        if let Some(spent) = plan.used_by(|used| used.seat == seat) {
            let tokens = tokens_in_words(spent.tokens());
            return Some(Tokens {
                explained: format!("{tokens} tokens used so far. {HOW_COUNTED}").into(),
                label: tokens.into(),
            });
        }
        let estimate = self.known().estimate(role, choice);
        (is_open && is_to_come).then(|| expected(estimate.tokens, estimate.basis))
    }

    /// What the proposal will use, as the user has it now, in one or two sentences.
    pub(crate) fn expected_of(&self, proposal: &[BranchDraft]) -> String {
        let known = self.known();
        let branches = self.edits().applied(proposal);
        let share = known.of_plan(branches.iter());
        let managers = branches
            .iter()
            .filter_map(|branch| branch.manager.as_ref())
            .map(|manager| known.estimate(Role::BranchManager, Some(manager)).tokens)
            .sum::<u64>();
        in_parts(share, managers)
    }

    pub(crate) fn tokens_expected_of(&self, proposal: &[BranchDraft]) -> u64 {
        let branches = self.edits().applied(proposal);
        self.known().of_plan(branches.iter()).all()
    }

    /// What a running plan used so far, and what it will have used in the end.
    pub(crate) fn used_and_expected(&self, tree: &Tree) -> String {
        let branches = tree.plan.branches.iter().map(|branch| branch.draft());
        let branches = branches.collect::<Vec<_>>();
        let expected = self.known().of_plan(branches.iter()).all();
        let in_words = tokens_in_words(expected);
        match used_so_far(tree) {
            None => format!("about {in_words} tokens expected"),
            Some(used) if used < expected => format!(
                "{} tokens used, about {in_words} expected",
                tokens_in_words(used)
            ),
            Some(used) => format!("{} tokens used", tokens_in_words(used)),
        }
    }

    /// Of each CLI that works on `branches`, as far as it says.
    pub(crate) fn limits_left(&self, branches: &[BranchDraft], now_ms: u64) -> Vec<LimitsLeft> {
        let branches = self.edits().applied(branches);
        let mut clis = Vec::new();
        for choice in branches.iter().flat_map(agents_of) {
            if let Some(cli) = self.options.cli_of(choice)
                && !clis.contains(&cli)
            {
                clis.push(cli);
            }
        }
        let left = clis.into_iter().filter_map(|cli| {
            let account = cli.account.as_ref()?;
            let limits = account.limits.iter().map(|limit| limit.in_words(now_ms));
            let limits = limits.collect::<Vec<_>>().join(" · ");
            let name = account.plan.as_ref().unwrap_or(&cli.name);
            let mut used = account.limits.iter().map(|limit| limit.used_percent);
            let mut all = account.limits.iter();
            let text = match all.any(|limit| limit.used_up_until(now_ms).is_some()) {
                true => format!("{name}: {limits}. Who needs that waits until it is new."),
                false => format!("{name}: {limits}"),
            };
            (!limits.is_empty()).then(|| LimitsLeft {
                text: text.into(),
                is_tight: used.any(|percent| percent >= TIGHT_PERCENT),
            })
        });
        left.collect()
    }
}

/// `None` if no CLI says.
pub(crate) fn used_so_far(tree: &Tree) -> Option<u64> {
    Some(tree.plan.used_by(|_| true)?.tokens())
}

fn agents_of(branch: &BranchDraft) -> impl Iterator<Item = &AgentChoice> {
    let steps = branch.steps.iter().map(|step| &step.who);
    branch.manager.iter().chain(steps)
}

fn expected(tokens: u64, basis: Basis) -> Tokens {
    let tokens = tokens_in_words(tokens);
    let basis = match basis {
        Basis::SameModel => "as this model used for such work before",
        Basis::OtherModels => "as other models used for such work before",
        Basis::Guess => "which is a first guess, as nobody did such work here yet",
    };
    Tokens {
        label: format!("~{tokens}").into(),
        explained: format!("About {tokens} tokens, {basis}. {HOW_COUNTED}").into(),
    }
}

fn in_parts(share: Share, branch_managers: u64) -> String {
    let parts = [
        (share.writing, "writing"),
        (share.reviewing, "reviewing"),
        (share.testing, "testing"),
        (share.managing, "managing"),
    ];
    let parts = parts
        .into_iter()
        .filter(|(tokens, _)| *tokens > 0)
        .map(|(tokens, what)| format!("{} {what}", tokens_in_words(tokens)));
    let parts = parts.collect::<Vec<_>>().join(", ");
    let all = tokens_in_words(share.all());
    match branch_managers {
        0 => format!("About {all} tokens: {parts}."),
        managers => format!(
            "About {all} tokens: {parts}. Without branch managers about {}.",
            tokens_in_words(share.all() - managers)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cost_of_branch_managers_is_seen() {
        let share = Share {
            writing: 140_000,
            reviewing: 50_000,
            testing: 0,
            managing: 130_000,
        };
        assert_eq!(
            in_parts(share, 65_000),
            "About 320k tokens: 140k writing, 50k reviewing, 130k managing. Without branch \
             managers about 255k."
        );
        let share = Share {
            reviewing: 0,
            testing: 40_000,
            ..share
        };
        assert_eq!(
            in_parts(share, 0),
            "About 310k tokens: 140k writing, 40k testing, 130k managing."
        );
    }
}
