//! What the whole plan may use. The user can change it before the plan runs and while it
//! does.

use agent_hub_client::{
    AdviceStatus, BranchState, Budget, PlanState, SetBudget, time_in_words, tokens_in_words,
};
use ui::prelude::*;

use crate::PlanView;
use crate::buttons::step_button;
use crate::decide::Decides;
use crate::sending::send;
use crate::tree::{Tree, TreeBranch};
use crate::words::waits_for;

/// More than anybody could follow, or any subscription would last for.
const MOST_AT_ONCE: u32 = 30;

/// The user steps through these times 1,000, and times ten of that, and so on.
const ROUND_TOKENS: [u64; 6] = [10, 15, 20, 30, 50, 70];

impl PlanView {
    pub(crate) fn render_budget(&self, tree: &Tree, cx: &mut Context<Self>) -> impl IntoElement {
        let plan = tree.plan.id;
        let budget = tree.plan.budget;
        let button = |id, icon, label, chosen: Option<Budget>| {
            let is_possible = chosen.is_some_and(|chosen| chosen != budget);
            let choose = cx.listener(move |this, _, _, cx| {
                if let Some(chosen) = chosen {
                    this.set_budget(
                        SetBudget {
                            plan,
                            before: budget,
                            budget: chosen,
                        },
                        cx,
                    );
                }
            });
            step_button(id, id.into(), icon, label, is_possible, choose)
        };
        let at_once = |at_once: u32| {
            let is_possible = (1..=MOST_AT_ONCE).contains(&at_once);
            is_possible.then_some(Budget { at_once, ..budget })
        };
        let number = |number: String| Label::new(number).size(LabelSize::Small);
        let agents = h_flex()
            .gap_1p5()
            .child(
                Icon::new(IconName::Settings)
                    .size(IconSize::Small)
                    .color(Color::Muted),
            )
            .child(button(
                "fewer-agents",
                IconName::Dash,
                "Reduce the maximum number of agents",
                at_once(budget.at_once.saturating_sub(1)),
            ))
            .child(number(budget.at_once.to_string()))
            .child(button(
                "more-agents",
                IconName::Plus,
                "Increase the maximum number of agents",
                at_once(budget.at_once.saturating_add(1)),
            ))
            .child(muted(match budget.at_once {
                1 => "agent max",
                _ => "agents max",
            }));
        let tokens = budget.tokens.map(|tokens| {
            let chosen = |tokens| {
                Some(Budget {
                    tokens: Some(tokens),
                    ..budget
                })
            };
            h_flex()
                .gap_1p5()
                .child(button(
                    "fewer-tokens",
                    IconName::Dash,
                    "Fewer tokens",
                    round_below(tokens).and_then(chosen),
                ))
                .child(number(tokens_in_words(tokens)))
                .child(button(
                    "more-tokens",
                    IconName::Plus,
                    "More tokens",
                    round_above(tokens).and_then(chosen),
                ))
                .child(muted("token limit"))
        });
        v_flex()
            .debug_selector(|| "budget".into())
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_3()
                    .child(agents)
                    .children(tokens),
            )
            .children(self.budget_warning(tree).map(|warning| {
                div()
                    .debug_selector(|| "budget-warning".into())
                    .child(muted(warning).color(Color::Warning))
            }))
    }

    fn budget_warning(&self, tree: &Tree) -> Option<&'static str> {
        let plan = &tree.plan;
        match plan.state {
            PlanState::Running if plan.is_used_up() => {
                Some("The plan has used its tokens. Nothing new starts until you allow more.")
            }
            PlanState::Proposed => {
                let expected = self.tokens_expected_of(tree.proposal.as_deref()?);
                let is_short = plan.budget.tokens.is_some_and(|tokens| tokens < expected);
                is_short.then_some("The plan is expected to use more tokens than that.")
            }
            _ => None,
        }
    }

    /// What keeps a branch from beginning although its turn has come.
    pub(crate) fn held_back(&self, branch: &TreeBranch, now_ms: u64) -> Option<String> {
        let tree = self.tree.as_ref()?;
        let plan = &tree.plan;
        let is_its_turn = plan.state == PlanState::Running
            && branch.branch.state == BranchState::Waiting
            && waits_for(branch, tree).is_none();
        if !is_its_turn {
            return None;
        }
        if plan.is_used_up() {
            return Some("Waits until you allow more tokens".into());
        }
        let first = branch.branch.begins_with();
        let used_up = first.map(|who| self.options.used_up_until(who, now_ms));
        let used_up = used_up.collect::<Option<Vec<_>>>().unwrap_or_default();
        if let Some((cli, until_ms)) = used_up.into_iter().min_by_key(|(_, until_ms)| *until_ms) {
            let left = time_in_words(until_ms.saturating_sub(now_ms));
            return Some(format!("{cli} is used up, new in {left}"));
        }
        let waits_for_advice = |branch: &agent_hub_client::Branch| {
            branch
                .steps
                .iter()
                .any(|step| matches!(step.advice_status, Some(AdviceStatus::Waiting)))
        };
        (!plan.has_room_for_a_branch(waits_for_advice))
            .then(|| "Waits until others are done".into())
    }

    fn set_budget(&mut self, call: SetBudget, cx: &mut Context<Self>) {
        let plan = call.plan;
        send(
            self,
            move |this| this.sending_of(plan),
            Decides::Budget,
            call,
            |_, _| {},
            cx,
        );
    }
}

fn round_tokens() -> impl Iterator<Item = u64> {
    (3..9).flat_map(|zeros| ROUND_TOKENS.map(|tokens| tokens * 10_u64.pow(zeros)))
}

fn round_below(tokens: u64) -> Option<u64> {
    round_tokens().take_while(|round| *round < tokens).last()
}

fn round_above(tokens: u64) -> Option<u64> {
    round_tokens().find(|round| *round > tokens)
}

fn muted(text: impl Into<SharedString>) -> Label {
    Label::new(text).size(LabelSize::Small).color(Color::Muted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_go_from_one_round_number_to_the_next() {
        assert_eq!(round_above(270_000), Some(300_000));
        assert_eq!(round_above(300_000), Some(500_000));
        assert_eq!(round_above(700_000), Some(1_000_000));
        assert_eq!(round_below(270_000), Some(200_000));
        assert_eq!(round_below(1_000_000), Some(700_000));
        assert_eq!(round_below(10_000), None);
    }
}
