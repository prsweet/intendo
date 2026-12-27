//! How plans stand, and what whoever asks could do now.

use agent_hub_client::{
    Agent, Audience, Base, Branch, BranchState, InstalledCli, Merging, Plan, PlanId, PlanState,
    ProjectState, Refusal, Standing, Step, StepState, Tool, now_ms, tokens_in_words,
};

use super::words::{some_of, status};

/// How many characters of an answer are shown among those of others. Whoever leads the
/// work got all of it when it was done, and looks here often.
const BEGINNING: usize = 400;

/// The plans that are not over. `audience`: who asks.
pub fn open_plans(project: &ProjectState, audience: Audience) -> String {
    let plans = project.plans.iter();
    let plans = plans.filter(|plan| {
        plan.state.is_open() || matches!(plan.state, PlanState::ChangesWanted { .. })
    });
    let plans = plans.map(|plan| report_plan(plan, project, audience));
    match plans.collect::<Vec<_>>() {
        plans if plans.is_empty() => "There is no open plan.".to_owned(),
        plans => plans.join("\n\n"),
    }
}

pub fn report_plan(plan: &Plan, project: &ProjectState, audience: Audience) -> String {
    let Plan { id, title, .. } = plan;
    let agents = &project.agents;
    let has_open_branches = plan.branches.iter().any(|branch| !branch.state.is_over());
    let how = match &plan.state {
        PlanState::Proposed => "waits for the user to decide. Nothing has started",
        PlanState::ChangesWanted { .. } => "is not approved, because the user wants changes",
        PlanState::Running if plan.change.is_some() && !has_open_branches => "has no work running",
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
    if plan.state == PlanState::Running && has_open_branches {
        parts.extend(what_holds_it_back(plan, &project.clis, now_ms()));
    }
    if let Some(next) = next_in_plan(plan, agents, audience) {
        parts.push(next);
    }
    parts.join("\n")
}

/// Whoever leads would otherwise look for a mistake in what only has to wait.
fn what_holds_it_back(plan: &Plan, clis: &[InstalledCli], now_ms: u64) -> Vec<String> {
    let used_up = plan.budget.tokens.filter(|_| plan.is_used_up());
    let used_up = used_up.map(|tokens| {
        format!(
            "Nothing new begins, because the plan has used up its {} tokens. Only the user can give \
             it more, below the plan.",
            tokens_in_words(tokens)
        )
    });
    let limits = clis.iter().flat_map(|cli| {
        let limits = cli.account.iter().flat_map(|account| &account.limits);
        limits.map(move |limit| (cli, limit))
    });
    let limits = limits.filter_map(|(cli, limit)| {
        limit.used_up_until(now_ms)?;
        Some(format!(
            "The subscription for {} is used up ({}). Whoever needs it begins or goes on by \
             itself when it is new.",
            cli.name,
            limit.in_words(now_ms)
        ))
    });
    used_up.into_iter().chain(limits).collect()
}

fn branch_in_plan(plan: PlanId, branch: &Branch, agents: &[Agent]) -> String {
    let Branch { id, title, .. } = branch;
    let standing = in_words(branch.standing(plan, agents));
    let mut text = format!("- {id}, \"{title}\": {standing}");
    if let Some(target) = destination(branch) {
        text.push_str(&format!(", {target}"));
    }
    match &branch.state {
        BranchState::Ready { summary: said, .. } | BranchState::Failed { reason: said } => {
            text.push_str(&format!(". {}", indented(said)));
            if let Some(Merging::Refused(Refusal { reason, .. })) = branch.merging() {
                let refused = format!("The user wanted to merge it. Nothing was merged: {reason}");
                text.push_str(&format!("\n  {}", indented(&refused)));
            }
        }
        BranchState::Waiting if !branch.after.is_empty() => {
            let after = some_of(branch.after.iter().map(|id| id.0.as_str()));
            text.push_str(&format!(", comes after {after}"));
        }
        _ => {}
    }
    for note in &branch.notes {
        text.push_str(&format!("\n  - Note: {note}"));
    }
    // A stopped step keeps the state it was in when the user stopped it.
    if branch.state == BranchState::Dropped {
        for step in &branch.steps {
            if let Some(commit) = step.commit() {
                text.push_str(&format!(
                    "\n  - Last accepted commit of `{}`: {commit}",
                    step.draft.id
                ));
            }
        }
        return text;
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
            true => report_step_of(step, agents, beginning),
            false => format!("{}: {}", step.draft.id, in_words(step.standing(agents))),
        };
        text.push_str(&format!("\n  - {}", indented(&step)));
    }
    text
}

fn destination(branch: &Branch) -> Option<String> {
    if let BranchState::Merged { into, commit, .. } = &branch.state {
        let mut text = match into {
            Some(target) => format!("merged into `{target}`"),
            None => "merged (destination not recorded)".to_owned(),
        };
        if let Some(commit) = commit {
            text.push_str(&format!(" at {commit}"));
        }
        return Some(text);
    }
    if branch.state.is_over() || branch.only_looks() {
        return None;
    }
    if let Some(place) = &branch.place {
        return Some(format!(
            "`{}` merges into `{}`",
            place.git_branch, place.into
        ));
    }
    match &branch.from {
        Base::Commit(name) => Some(format!(
            "starts_from `{name}` (a local branch is also the merge destination)"
        )),
        _ => None,
    }
}

/// What there is to do for whoever proposed the plan.
fn next_in_plan(plan: &Plan, agents: &[Agent], audience: Audience) -> Option<String> {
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
            let can_send_back = Tool::SendBack.is_for(audience);
            let mut next = Vec::new();
            let ready = named(Standing::Ready);
            if !ready.is_empty() {
                next.push(match can_send_back {
                    true => format!(
                        "Compare {ready} with what the user asked for. Then tell the user what they \
                         can look at now, or use send_back."
                    ),
                    false => format!("The user can look at {ready} now."),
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
    if let Some(target) = destination(branch) {
        parts.push(format!("{target}."));
    }
    let staffing = branch.staffing.iter();
    parts.extend(staffing.map(|staffing| format!("Who does the work: {staffing}")));
    let notes = branch.notes.iter();
    parts.extend(notes.map(|note| format!("Note: {note}")));
    let steps = branch.steps.iter();
    let steps = steps.map(|step| report_step_of(step, agents, beginning));
    parts.extend(steps.map(|step| format!("- {}", indented(&step))));
    let mut said = branch.steps.iter().filter_map(said);
    if said.any(|said| said.chars().nth(BEGINNING).is_some()) {
        parts.push("To read all of an answer, call check_branch with its step.".to_owned());
    }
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

/// With everything that was said.
pub fn report_step(step: &Step, agents: &[Agent]) -> String {
    report_step_of(step, agents, str::to_owned)
}

/// `shown`: what is shown of its answer, or of why it failed.
fn report_step_of(step: &Step, agents: &[Agent], shown: fn(&str) -> String) -> String {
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
        (StepState::Failed { reason }, _) => {
            text.push_str(&format!(". {}", shown(reason)));
        }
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
        text.push_str(&format!("\n{}", shown(answer)));
    }
    text
}

/// Its answer, or why it failed.
fn said(step: &Step) -> Option<&str> {
    match &step.state {
        StepState::Failed { reason } => Some(reason.trim()),
        state => state.answer().map(str::trim),
    }
}

/// Up to the end of a word.
fn beginning(text: &str) -> String {
    let text = text.trim();
    let Some((end, _)) = text.char_indices().nth(BEGINNING) else {
        return text.to_owned();
    };
    let cut = &text[..end];
    let end = cut.rfind(char::is_whitespace).unwrap_or(end);
    format!("{} …", text[..end].trim_end())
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
        Standing::Found => "done, found that something has to change",
        Standing::Done => "done",
        Standing::Dropped => "closed without merging",
    }
}

/// Keeps text of several lines inside of its point in a list.
fn indented(text: &str) -> String {
    text.trim().replace('\n', "\n  ")
}
