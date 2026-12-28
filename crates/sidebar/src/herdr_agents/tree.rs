//! The rows for the project manager of a project and what is done for it.

use agent_hub_client::{
    Agent, Branch, BranchState, OpenTryOut, Plan, PlanState, ProjectState, StepState,
};
use agent_hub_store::{merging_in_words, need_in_words};

use super::*;

pub(super) struct TreeRow {
    pub(super) opens: Opens,
    pub(super) text: RowText,
    pub(super) standing: Option<Standing>,
    pub(super) depth: usize,
}

pub(super) fn rows(state: &ProjectState) -> Vec<TreeRow> {
    let branches = branches(state).map(|(plan, branch)| TreeRow {
        opens: Opens::Branch(plan.id, branch.id.clone()),
        text: RowText::new(branch.title.clone(), detail(plan, branch, state)),
        standing: Some(if plan.state == PlanState::Proposed {
            Standing::Waiting
        } else {
            branch.standing(plan.id, &state.agents)
        }),
        depth: 1,
    });
    let try_outs = state.try_outs.iter().map(|it| try_out(it, state));
    let below = try_outs.chain(branches);
    std::iter::once(manager(state)).chain(below).collect()
}

/// Somebody finds out whether something is so.
fn try_out(try_out: &OpenTryOut, state: &ProjectState) -> TreeRow {
    let runner = state.runner(try_out.id);
    let need = runner.and_then(need_in_words).map(capitalized);
    let (detail, standing) = match (runner, need) {
        (_, Some(need)) => (need, Standing::NeedsYou),
        (Some(_), None) => ("Being tried out".into(), Standing::Working),
        (None, None) => ("Will be tried out".into(), Standing::Waiting),
    };
    TreeRow {
        opens: Opens::TryOut {
            id: try_out.id,
            runner: runner.map(|runner| runner.address.clone()),
        },
        // They are for the agents, and only noise in a row.
        text: RowText::new(try_out.claim.replace('`', ""), Some(detail)),
        standing: Some(standing),
        depth: 1,
    }
}

/// Those that have a row.
pub(super) fn branches(state: &ProjectState) -> impl Iterator<Item = (&Plan, &Branch)> {
    state
        .plans
        .iter()
        .filter(|plan| matches!(plan.state, PlanState::Running | PlanState::Proposed))
        .flat_map(|plan| plan.branches.iter().map(move |branch| (plan, branch)))
        .filter(|(_, branch)| !branch.state.is_over())
}

/// Always there, as this is where the user says what they want.
fn manager(state: &ProjectState) -> TreeRow {
    let is_proposed = state
        .plans
        .iter()
        .any(|plan| plan.state == PlanState::Proposed);
    let is_change_proposed = state.plans.iter().any(|plan| plan.change.is_some());
    let left_for_user = plan_view::left_for_user(&state.plans);
    let (detail, standing) = match state.project_manager() {
        _ if is_proposed => (
            Some("Plan ready for review".into()),
            Some(Standing::NeedsYou),
        ),
        _ if is_change_proposed => (
            Some("A change waits for you".into()),
            Some(Standing::NeedsYou),
        ),
        Some(agent) if agent.status.needs_user() => (
            need_in_words(agent).map(capitalized),
            Some(Standing::NeedsYou),
        ),
        manager if left_for_user.is_some() => {
            let is_working =
                manager.is_some_and(|agent| agent.status == agent_hub_client::AgentStatus::Working);
            let standing = match is_working {
                true => Standing::Working,
                false => Standing::Ready,
            };
            (left_for_user, Some(standing))
        }
        None => (Some("Not started".into()), None),
        Some(agent) => {
            let is_working = agent.status == agent_hub_client::AgentStatus::Working;
            let detail = match branches(state).count() {
                0 => None,
                1 => Some("Following 1 branch".into()),
                count => Some(format!("Following {count} branches")),
            };
            (detail, is_working.then_some(Standing::Working))
        }
    };
    TreeRow {
        opens: Opens::ProjectManager,
        text: RowText::new("Project manager", detail),
        standing,
        depth: 0,
    }
}

fn detail(plan: &Plan, branch: &Branch, state: &ProjectState) -> Option<String> {
    if plan.state == PlanState::Proposed {
        return Some(match branch.steps.len() {
            0 => "Proposed · Steps to be planned".into(),
            1 => "Proposed · 1 step".into(),
            count => format!("Proposed · {count} steps"),
        });
    }
    let need = |agent: &Agent| Some(format!("{} {}", agent.name, need_in_words(agent)?));
    let agents = state
        .branch_manager(plan.id, &branch.id)
        .into_iter()
        .chain(state.employees(plan.id, &branch.id));
    if let Some(need) = agents.into_iter().find_map(need) {
        return Some(need);
    }
    match &branch.state {
        BranchState::Waiting => {
            let missing = branch.after.iter().filter_map(|id| plan.branch(id));
            let missing = missing
                .filter(|before| !before.state.can_be_built_on())
                .map(|before| before.title.as_str())
                .collect::<Vec<_>>();
            (!missing.is_empty()).then(|| format!("After {}", missing.join(", ")))
        }
        BranchState::Working => {
            let failed = branch.steps.iter().find_map(|step| match &step.state {
                StepState::Failed { reason } if branch.manager.is_none() => {
                    Some(format!("{}: {reason}", step.draft.title))
                }
                _ => None,
            });
            let total = branch.steps.len();
            let done = branch
                .steps
                .iter()
                .filter(|step| matches!(step.state, StepState::Done { .. }))
                .count();
            Some(failed.unwrap_or_else(|| match total {
                0 => "Planning".into(),
                1 => format!("{done} of 1 step done"),
                _ => format!("{done} of {total} steps done"),
            }))
        }
        BranchState::Ready { .. } => {
            let ready = match branch.only_looks() {
                true => "Ready to read",
                false => "Ready to look at and merge",
            };
            merging_in_words(branch).or_else(|| Some(ready.into()))
        }
        BranchState::Failed { reason } => Some(reason.clone()),
        BranchState::Merged { .. } | BranchState::Finished { .. } | BranchState::Dropped => None,
    }
}

fn capitalized(text: String) -> String {
    let mut letters = text.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{
        AgentChoice, AgentStatus, Base, BranchDraft, Need, Party, PlanChange, Seat, Step,
        StepDraft, StepId, StepKind,
    };

    use super::*;

    fn branch(id: &str, steps: usize, after: &[&str]) -> Branch {
        let step = |number: usize| StepDraft {
            id: StepId(format!("step-{number}")),
            title: format!("Step {number}"),
            task: "Do it".into(),
            advice: None,
            who: AgentChoice::saved("writer"),
            kind: StepKind::Write { check: None },
            after: vec![],
        };
        let mut branch = Branch::new(BranchDraft {
            id: BranchId(id.into()),
            title: format!("Branch {id}"),
            goal: "Works".into(),
            staffing: None,
            manager: None,
            steps: (1..=steps).map(step).collect(),
            after: after.iter().map(|id| BranchId((*id).into())).collect(),
            from: Base::Project,
            limit: 3,
        });
        if after.is_empty() {
            branch.state = BranchState::Working;
        }
        branch
    }

    fn state(state: PlanState, branches: Vec<Branch>) -> ProjectState {
        ProjectState {
            plans: vec![Plan {
                state,
                ..Plan::new(
                    PlanId(3),
                    "app".into(),
                    "Everything".into(),
                    Party {
                        address: None,
                        name: "manager".into(),
                    },
                    0,
                    branches,
                )
            }],
            ..ProjectState::default()
        }
    }

    fn shown(state: &ProjectState) -> Vec<(String, String, Option<Standing>)> {
        rows(state)
            .into_iter()
            .map(|row| {
                let detail = row.text.detail.map(String::from).unwrap_or_default();
                (row.text.name.to_string(), detail, row.standing)
            })
            .collect()
    }

    #[test]
    fn the_manager_is_always_there_and_says_when_a_plan_waits() {
        let row = |detail: &str, standing| ("Project manager".into(), detail.into(), standing);
        assert_eq!(shown(&ProjectState::default()), [row("Not started", None)]);

        let mut state = state(PlanState::Proposed, vec![branch("a", 1, &[])]);
        assert_eq!(
            shown(&state),
            [
                row("Plan ready for review", Some(Standing::NeedsYou)),
                (
                    "Branch a".into(),
                    "Proposed · 1 step".into(),
                    Some(Standing::Waiting)
                ),
            ]
        );

        let plan = &mut state.plans[0];
        plan.state = PlanState::Done;
        plan.change = Some(PlanChange {
            number: 1,
            by: plan.by.clone(),
            why: "One more".into(),
            branches: vec![],
            proposed_ms: 1,
        });
        assert_eq!(
            shown(&state),
            [row("A change waits for you", Some(Standing::NeedsYou))]
        );

        state.plans.clear();
        state.agents.push(Agent {
            address: "t1".into(),
            seat: Some(Seat::ProjectManager),
            status: AgentStatus::NeedsUser(Need::Screen),
            ..Agent::default()
        });
        assert_eq!(
            shown(&state),
            [row("Asks something", Some(Standing::NeedsYou))]
        );
    }

    #[test]
    fn what_is_tried_out_is_below_the_manager_until_it_is_known() {
        let mut state = ProjectState {
            try_outs: vec![OpenTryOut {
                id: PlanId(3),
                claim: "The cart adds up".into(),
            }],
            ..ProjectState::default()
        };
        let row = |detail: &str, standing| {
            let name = "The cart adds up".to_owned();
            (name, detail.to_owned(), Some(standing))
        };
        assert_eq!(
            shown(&state)[1..],
            [row("Will be tried out", Standing::Waiting)]
        );
        let ids = |state: &ProjectState| {
            let rows = rows(state).into_iter();
            rows.map(|row| row.opens.id()).collect::<Vec<_>>()
        };
        let before = ids(&state);
        assert_eq!(before, ["manager", "try-out-3"]);
        state.agents.push(Agent {
            address: "t4".into(),
            seat: Some(Seat::Employee {
                plan: PlanId(3),
                branch: BranchId("try-out".into()),
                step: StepId("runner".into()),
            }),
            status: AgentStatus::Working,
            ..Agent::default()
        });
        assert_eq!(
            shown(&state)[1..],
            [row("Being tried out", Standing::Working)]
        );
        assert_eq!(ids(&state), before);
        let opens = Opens::TryOut {
            id: PlanId(3),
            runner: Some("t4".into()),
        };
        assert_eq!(rows(&state)[1].opens, opens);
        state.agents[0].status = AgentStatus::NeedsUser(Need::Screen);
        assert_eq!(
            shown(&state)[1..],
            [row("Asks something", Standing::NeedsYou)]
        );
    }

    #[test]
    fn a_branch_says_how_far_it_is_and_what_is_in_its_way() {
        let mut first = branch("a", 2, &[]);
        let mut failed = first.clone();
        let mut merged = branch("d", 1, &[]);
        merged.state = BranchState::Merged {
            into: None,
            summary: String::new(),
            commit: None,
        };
        let set = |step: &mut Step, state| step.state = state;
        set(&mut first.steps[0], StepState::done("ok"));
        failed.id = BranchId("c".into());
        failed.title = "Branch c".into();
        set(
            &mut failed.steps[1],
            StepState::Failed {
                reason: "its program ended".into(),
            },
        );
        let mut state = state(
            PlanState::Running,
            vec![first, branch("b", 0, &["a"]), failed, merged],
        );
        assert_eq!(
            shown(&state)[1..],
            [
                (
                    "Branch a".into(),
                    "1 of 2 steps done".into(),
                    Some(Standing::Working)
                ),
                (
                    "Branch b".into(),
                    "After Branch a".into(),
                    Some(Standing::Waiting)
                ),
                (
                    "Branch c".into(),
                    "Step 2: its program ended".into(),
                    Some(Standing::Failed)
                ),
            ]
        );

        state.agents.push(Agent {
            address: "t4".into(),
            name: "a-step-2".into(),
            seat: Some(Seat::Employee {
                plan: PlanId(3),
                branch: BranchId("a".into()),
                step: StepId("step-2".into()),
            }),
            status: AgentStatus::NeedsUser(Need::Unfinished),
            ..Agent::default()
        });
        assert_eq!(
            shown(&state)[1],
            (
                "Branch a".into(),
                "a-step-2 stopped without handing in its work".into(),
                Some(Standing::NeedsYou)
            )
        );
    }
}
