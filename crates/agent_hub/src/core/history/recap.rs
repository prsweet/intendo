use std::cmp::Reverse;
use std::collections::BTreeSet;

use agent_files::{Fact, Origin};
use agent_hub_client::{BranchState, PlanState, Recap, RecapEvent, RecapMemory, RecapOutcome};

use super::{Core, What};

const LIMIT: usize = 20;

impl Core {
    pub(crate) fn recap(
        &self,
        project: &str,
        since_ms: u64,
        memory: Vec<Fact>,
        answers: u64,
    ) -> Recap {
        let mut outcomes = Vec::new();
        for saved in self.plans_in(project) {
            let plan = &saved.plan;
            let mut seen = BTreeSet::new();
            for moment in saved.past.iter().rev() {
                if moment.at_ms <= since_ms || moment.step.is_some() {
                    continue;
                }
                let Some(id) = &moment.branch else { continue };
                let Some(branch) = plan.branch(id) else {
                    continue;
                };
                let outcome = match (&moment.what, &branch.state) {
                    (What::Merged { .. }, BranchState::Merged { .. }) => {
                        RecapOutcome::BranchMerged(id.clone())
                    }
                    (What::Closed, BranchState::Finished { .. }) => {
                        RecapOutcome::BranchFinished(id.clone())
                    }
                    (What::Dropped, BranchState::Dropped) => {
                        RecapOutcome::BranchDropped(id.clone())
                    }
                    _ => continue,
                };
                if seen.insert(id) {
                    outcomes.push(RecapEvent {
                        plan: plan.id,
                        title: branch.title.clone(),
                        at_ms: moment.at_ms,
                        outcome,
                    });
                }
            }

            // A pending plan change can keep the plan open past the last branch.
            let Some(last) = saved.past.last().filter(|last| last.at_ms > since_ms) else {
                continue;
            };
            let outcome = match (&plan.state, &last.what) {
                (PlanState::Cancelled, What::Stopped) => RecapOutcome::PlanDropped,
                (
                    PlanState::Done,
                    What::Closed | What::Merged { .. } | What::Dropped | What::ChangeDiscarded,
                ) => RecapOutcome::PlanFinished,
                (PlanState::Done, What::Said { .. })
                    if last.branch.is_none() && saved.last_change > 0 =>
                {
                    RecapOutcome::PlanFinished
                }
                _ => continue,
            };
            outcomes.push(RecapEvent {
                plan: plan.id,
                title: plan.title.clone(),
                at_ms: last.at_ms,
                outcome,
            });
        }
        outcomes.sort_by_key(|event| Reverse(event.at_ms));
        let more_outcomes = outcomes.len().saturating_sub(LIMIT);
        outcomes.truncate(LIMIT);
        let more_memory = memory.len().saturating_sub(LIMIT);
        let memory = memory
            .into_iter()
            .take(LIMIT)
            .map(|fact| {
                let Fact { text, origin } = fact;
                match origin {
                    Origin::FoundOut => RecapMemory::Fact { text },
                    Origin::Decided { day, words } => RecapMemory::Decision { text, day, words },
                }
            })
            .collect();
        Recap {
            outcomes,
            more_outcomes,
            memory,
            more_memory,
            answers,
        }
    }
}
