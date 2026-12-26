//! The rows for the project manager and the branches of a project.

use agent_hub_client::{Agent, Branch, BranchState, Plan, PlanState, ProjectState, StepState};
use agent_hub_store::{merging_in_words, need_in_words};

use super::*;

pub(super) struct TreeRow {
    pub(super) opens: Opens,
    pub(super) text: RowText,
    pub(super) standing: Option<Standing>,
}

pub(super) fn rows(state: &ProjectState) -> Vec<TreeRow> {
    let branches = branches(state).map(|(plan, branch)| TreeRow {
        opens: Opens::Branch(plan.id, branch.id.clone()),
        text: RowText::new(branch.title.clone(), detail(plan, branch, state)),
        standing: Some(branch.standing(plan.id, &state.agents)),
    });
    std::iter::once(manager(state)).chain(branches).collect()
}

/// Those that have a row.
pub(super) fn branches(state: &ProjectState) -> impl Iterator<Item = (&Plan, &Branch)> {
    state
        .plans
        .iter()
        .filter(|plan| plan.state == PlanState::Running)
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
    let to_merge = plan_view::to_merge(&state.plans);
    let (detail, standing) = match state.project_manager() {
        _ if is_proposed => (
            Some("A plan waits for you".into()),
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
        manager if to_merge.is_some() => {
            let is_working =
                manager.is_some_and(|agent| agent.status == agent_hub_client::AgentStatus::Working);
            let standing = match is_working {
                true => Standing::Working,
                false => Standing::Ready,
            };
            (to_merge, Some(standing))
        }
        None => (Some("Not started".into()), None),
        Some(agent) => {
            let is_working = agent.status == agent_hub_client::AgentStatus::Working;
            (None, is_working.then_some(Standing::Working))
        }
    };
    TreeRow {
        opens: Opens::ProjectManager,
        text: RowText::new("Project manager", detail),
        standing,
    }
}

fn detail(plan: &Plan, branch: &Branch, state: &ProjectState) -> Option<String> {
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
                .filter(|before| {
                    !matches!(
                        before.state,
                        BranchState::Ready { .. } | BranchState::Merged { .. }
                    )
                })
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
            merging_in_words(branch).or_else(|| Some("Ready to look at and merge".into()))
        }
        BranchState::Failed { reason } => Some(reason.clone()),
        BranchState::Merged { .. } | BranchState::Dropped => None,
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
            who: AgentChoice::Saved {
                name: "writer".into(),
                model: None,
                effort: None,
            },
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
                id: PlanId(3),
                project: "app".into(),
                title: "Everything".into(),
                by: Party {
                    address: None,
                    name: "manager".into(),
                },
                proposed_ms: 0,
                state,
                branches,
                change: None,
                why_team: String::new(),
                used: Vec::new(),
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
        let waits = row("A plan waits for you", Some(Standing::NeedsYou));
        assert_eq!(
            shown(&state),
            std::slice::from_ref(&waits),
            "nothing of it runs yet"
        );

        let plan = &mut state.plans[0];
        plan.state = PlanState::Done;
        plan.change = Some(PlanChange {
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
    fn a_branch_says_how_far_it_is_and_what_is_in_its_way() {
        let mut first = branch("a", 2, &[]);
        let mut failed = first.clone();
        let mut merged = branch("d", 1, &[]);
        merged.state = BranchState::Merged {
            summary: String::new(),
            commit: None,
        };
        let set = |step: &mut Step, state| step.state = state;
        set(
            &mut first.steps[0],
            StepState::Done {
                answer: "ok".into(),
            },
        );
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
