//! How plans stand, and what whoever asks could do now.

use agent_hub_client::{
    Agent, Branch, BranchState, Plan, PlanId, PlanState, ProjectState, Standing, Step, StepState,
    Tool,
};

use super::words::{some_of, status};

/// The plans that are not over. `tools`: what the caller has.
pub fn open_plans(project: &ProjectState, tools: &[Tool]) -> String {
    let plans = project.plans.iter();
    let plans = plans.filter(|plan| {
        plan.state.is_open() || matches!(plan.state, PlanState::ChangesWanted { .. })
    });
    let plans = plans.map(|plan| report_plan(plan, &project.agents, tools));
    match plans.collect::<Vec<_>>() {
        plans if plans.is_empty() => "There is no open plan.".to_owned(),
        plans => plans.join("\n\n"),
    }
}

pub fn report_plan(plan: &Plan, agents: &[Agent], tools: &[Tool]) -> String {
    let Plan { id, title, .. } = plan;
    let how = match &plan.state {
        PlanState::Proposed => "waits for the user to decide. Nothing has started",
        PlanState::ChangesWanted { .. } => "is not approved, because the user wants changes",
        PlanState::Running => "is running",
        PlanState::Done => "is done",
        PlanState::Cancelled => "was cancelled",
    };
    let mut parts = vec![format!("Plan {id}, \"{title}\", {how}.")];
    if let Some(change) = &plan.change {
        parts.push(format!("A change to it waits for the user: {}", change.why));
    }
    let branches = plan.branches.iter();
    parts.extend(branches.map(|branch| branch_in_plan(plan.id, branch, agents)));
    if let Some(next) = next_in_plan(plan, agents, tools) {
        parts.push(next);
    }
    parts.join("\n")
}

fn branch_in_plan(plan: PlanId, branch: &Branch, agents: &[Agent]) -> String {
    let Branch { id, title, .. } = branch;
    let standing = in_words(branch.standing(plan, agents));
    let mut text = format!("- {id}, \"{title}\": {standing}");
    match &branch.state {
        BranchState::Ready { summary: said } | BranchState::Failed { reason: said } => {
            text.push_str(&format!(". {}", indented(said)));
        }
        BranchState::Waiting if !branch.after.is_empty() => {
            let after = some_of(branch.after.iter().map(|id| id.0.as_str()));
            text.push_str(&format!(", comes after {after}"));
        }
        _ => {}
    }
    for agent in agents {
        let is_here = agent.seat.as_ref();
        if is_here.is_some_and(|seat| seat.is_in(plan, id)) && agent.status.needs_user() {
            let status = status(&agent.status);
            text.push_str(&format!("\n  - {} {status}", agent.name));
        }
    }
    // The answers of its steps are for whoever leads it, who then sums them up.
    let shows_answers =
        branch.manager.is_none() && !matches!(branch.state, BranchState::Ready { .. });
    for step in &branch.steps {
        let step = match shows_answers {
            true => step_with_answer(step, agents),
            false => format!("{}: {}", step.draft.id, in_words(step.standing(agents))),
        };
        text.push_str(&format!("\n  - {}", indented(&step)));
    }
    text
}

/// What there is to do for whoever proposed the plan.
fn next_in_plan(plan: &Plan, agents: &[Agent], tools: &[Tool]) -> Option<String> {
    match &plan.state {
        PlanState::ChangesWanted { note } => Some(format!(
            "What the user wants: {note}\nCall propose_plan with the plan as it should be."
        )),
        PlanState::Running => {
            let named = |wanted: Standing| {
                let branches = plan.branches.iter();
                let branches = branches.filter(|branch| branch.standing(plan.id, agents) == wanted);
                some_of(branches.map(|branch| branch.id.0.as_str()))
            };
            let can_send_back = tools.contains(&Tool::SendBack);
            let mut next = Vec::new();
            let ready = named(Standing::Ready);
            if !ready.is_empty() {
                next.push(match can_send_back {
                    true => format!(
                        "Compare {ready} with what the user asked for. Then tell the user that it \
                         can be merged, or use send_back."
                    ),
                    false => format!("The user can look at {ready} and merge it."),
                });
            }
            let failed = named(Standing::Failed);
            if !failed.is_empty() {
                next.push(match can_send_back {
                    true => format!(
                        "{failed} can't go on. Use send_back with what to do differently, or \
                         change_plan."
                    ),
                    false => format!("{failed} can't go on. The user can decide what to do."),
                });
            }
            if next.is_empty() {
                next.push("There is nothing for you to do now.".to_owned());
            }
            Some(next.join("\n"))
        }
        PlanState::Proposed | PlanState::Done | PlanState::Cancelled => None,
    }
}

/// For whoever leads the branch.
pub fn report_branch(plan: PlanId, branch: &Branch, agents: &[Agent]) -> String {
    let Branch { id, title, .. } = branch;
    let standing = in_words(branch.standing(plan, agents));
    let mut parts = vec![
        format!("Branch {id}, \"{title}\": {standing}."),
        format!("Goal: {}", branch.goal),
    ];
    let staffing = branch.staffing.iter();
    parts.extend(staffing.map(|staffing| format!("Who does the work: {staffing}")));
    let steps = branch.steps.iter();
    parts.extend(steps.map(|step| format!("- {}", indented(&step_with_answer(step, agents)))));
    parts.push(next_in_branch(branch).to_owned());
    parts.join("\n")
}

fn next_in_branch(branch: &Branch) -> &'static str {
    let steps = &branch.steps;
    if matches!(branch.state, BranchState::Ready { .. }) {
        "You have handed it in. The user looks at it now."
    } else if steps.is_empty() {
        "Nothing is planned yet. Call plan_branch with the steps."
    } else if steps
        .iter()
        .any(|step| matches!(step.state, StepState::Failed { .. }))
    {
        "A step can't go on. Use send_back with what to do differently, or plan_branch to change it."
    } else if steps
        .iter()
        .all(|step| matches!(step.state, StepState::Done { .. }))
    {
        "All steps are done. Compare the result with the goal. Then call finish, or use send_back or \
         plan_branch for what is missing."
    } else {
        "There is nothing for you to do now. End your turn: you get a message when there is."
    }
}

fn step_with_answer(step: &Step, agents: &[Agent]) -> String {
    let mut text = format!(
        "{}, \"{}\", by {}: {}",
        step.draft.id,
        step.draft.title,
        step.draft.who.name(),
        in_words(step.standing(agents))
    );
    let agent = step.agent.as_ref().and_then(|party| {
        let mut agents = agents.iter();
        agents.find(|agent| Some(&agent.address) == party.address.as_ref())
    });
    match (&step.state, agent) {
        (StepState::Failed { reason }, _) => text.push_str(&format!(". {reason}")),
        (_, Some(agent)) if agent.status.needs_user() => {
            text.push_str(&format!(". It {}", status(&agent.status)));
        }
        (StepState::Waiting, _) if !step.draft.after.is_empty() => {
            let after = some_of(step.draft.after.iter().map(|id| id.0.as_str()));
            text.push_str(&format!(", comes after {after}"));
        }
        _ => {}
    }
    match step.returned {
        0 => {}
        1 => text.push_str(", was sent back once"),
        times => text.push_str(&format!(", was sent back {times} times")),
    }
    if let Some(answer) = step.state.answer() {
        text.push_str(&format!("\n{answer}"));
    }
    text
}

fn in_words(standing: Standing) -> &'static str {
    match standing {
        Standing::NeedsYou => "needs the user",
        Standing::Failed => "can't go on",
        Standing::Ready => "ready",
        Standing::InReview => "in review",
        Standing::Checking => "its check runs",
        Standing::Working => "working",
        Standing::Waiting => "waiting",
        Standing::Done => "done",
        Standing::Dropped => "closed without merging",
    }
}

/// Keeps text of several lines inside of its point in a list.
fn indented(text: &str) -> String {
    text.trim().replace('\n', "\n  ")
}
