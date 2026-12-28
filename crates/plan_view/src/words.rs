use agent_hub_client::{
    Advice, AdviceStatus, Base, BranchState, BranchWait, Plan, ProjectState, Standing, StepKind,
    StepState, WaitingItem,
};
use agent_hub_store::merging_in_words;

use crate::tree::{Mark, Tree, TreeBranch, TreeStep};

/// Before the reason that a manager gives for it.
pub(crate) const NOT_ITS_OWN: &str = "Not on its usual model and effort";

/// What happens when somebody else gets a step or a branch that has begun.
pub(crate) const GOES_ON_NOW: &str = "The work so far stays. Whoever does it now is ended.";
/// There is nothing to lead in a branch that is ready.
pub(crate) const LED_LATER: &str =
    "Whoever leads it now is ended. The next one starts when you send the branch back.";

/// What a step does, or how it goes: the line at the bottom of its card.
pub(crate) fn step_line(step: &TreeStep, branch: &TreeBranch) -> String {
    let draft = &step.step.draft;
    if step.standing == Standing::NeedsYou {
        return need_line(step.need.as_deref());
    }
    match &step.step.state {
        StepState::Waiting if branch.is_at_work() && step.mark == Mark::Same => {
            starts_when(step, branch)
        }
        StepState::Waiting => what_it_does(&draft.kind, branch),
        StepState::Working if step.is_at_limit() => "Goes on when your limit is new".into(),
        StepState::Working => match step.step.returned {
            0 => "Working".into(),
            times => format!("Working again, sent back {}", how_often(times)),
        },
        StepState::Checking => match &draft.kind {
            StepKind::Write { check: Some(check) } => format!("Checking: {}", in_one_line(check)),
            _ => "Checking".into(),
        },
        StepState::InReview { .. } => match step.step.returned {
            0 => "In review".into(),
            times => format!("In review, sent back {}", how_often(times)),
        },
        StepState::Done { answer, .. } => match (step.standing, in_one_line(answer)) {
            (Standing::Found, answer) => format!("Found a problem: {answer}"),
            (_, answer) if answer.is_empty() => "Done".into(),
            (_, answer) => answer,
        },
        StepState::Failed { reason } => format!("Failed: {}", in_one_line(reason)),
    }
}

/// What a step waits for that comes next in a branch that has begun.
fn starts_when(step: &TreeStep, branch: &TreeBranch) -> String {
    if let (Some(Advice::Ask { name, .. }), Some(AdviceStatus::Waiting)) =
        (&step.step.draft.advice, &step.step.advice_status)
    {
        return format!("Waiting for advice from {name}");
    }
    if let StepKind::Review { reviews } = &step.step.draft.kind
        && let Some(reviewed) = branch.step(reviews)
        && !matches!(
            reviewed.step.state,
            StepState::InReview { .. } | StepState::Done { .. }
        )
    {
        let reviewed = reviewed.number.map(|number| vec![number]);
        return format!(
            "Reviews {} once it is written",
            numbered("step", "steps", &reviewed.unwrap_or_default())
        );
    }
    let open = open_before(step, branch);
    match open.len() {
        0 => "Waits for its turn".into(),
        1 => format!("Starts when {} is done", numbered("step", "steps", &open)),
        _ => format!("Starts when {} are done", numbered("step", "steps", &open)),
    }
}

/// The numbers of the steps that it still waits for.
fn open_before(step: &TreeStep, branch: &TreeBranch) -> Vec<usize> {
    let is_open = |before: &&TreeStep| match before.step.state {
        StepState::Done { .. } => false,
        // A review begins then, and what only comes after it doesn't.
        StepState::InReview { .. } => !matches!(step.step.draft.kind, StepKind::Review { .. }),
        _ => true,
    };
    let before = step.comes_after().filter_map(|id| branch.step(id));
    before.filter(is_open).filter_map(|it| it.number).collect()
}

pub(crate) fn what_it_does(kind: &StepKind, branch: &TreeBranch) -> String {
    match kind {
        StepKind::Write { check: Some(check) } => format!("Check: {}", in_one_line(check)),
        StepKind::Write { check: None } => "Changes files, without a check".into(),
        StepKind::Test => "Tries out what the branch has".into(),
        StepKind::Read => "Only reads".into(),
        StepKind::Review { reviews } => match branch.step(reviews).and_then(|step| step.number) {
            Some(number) => format!("Reviews step {number}"),
            None => format!("Reviews {reviews}"),
        },
    }
}

/// What a card is, such as "1 Write".
pub(crate) fn step_name(step: &TreeStep, project: Option<&ProjectState>) -> String {
    let does = match step.step.draft.kind {
        StepKind::Write { .. } => "Write",
        StepKind::Review { .. } => "Review",
        StepKind::Test => "Test",
        StepKind::Read => "Read",
    };
    let name = match step.number {
        Some(number) => format!("{number} {does}"),
        None => does.into(),
    };
    let adviser = match &step.step.draft.advice {
        Some(Advice::Ask { name, .. }) => Some(name),
        Some(Advice::Answer(id)) => project
            .and_then(|project| project.requests.iter().find(|request| request.id == *id))
            .map(|request| &request.to.name),
        None => None,
    };
    match adviser {
        Some(adviser) => format!("{name} with advice from {adviser}"),
        None => name,
    }
}

pub(crate) fn branch_name(branch: &TreeBranch) -> String {
    match branch.number {
        Some(number) => format!("Branch {number}"),
        None => "Branch".into(),
    }
}

/// How a branch goes: the line at the bottom of its card.
pub(crate) fn branch_line(branch: &TreeBranch, tree: &Tree) -> String {
    if let Some(merging) = merging_in_words(&branch.branch) {
        return in_one_line(&merging);
    }
    match (&branch.branch.state, branch.standing) {
        (_, Standing::NeedsYou) => {
            let mut steps = branch.steps.iter();
            match steps.find(|step| step.standing == Standing::NeedsYou) {
                Some(step) if branch.need.is_none() => match step.number {
                    Some(number) => format!("Step {number} needs you"),
                    None => format!("“{}” needs you", step.step.draft.title),
                },
                _ => need_line(branch.need.as_deref()),
            }
        }
        (BranchState::Failed { reason }, _) => format!("Failed: {}", in_one_line(reason)),
        (_, Standing::Failed) => "A step failed".into(),
        (BranchState::Ready { .. }, _) if branch.branch.only_looks() => "Ready to read".into(),
        (BranchState::Ready { .. }, _) => match &branch.branch.place {
            Some(place) => format!("Ready to merge into {}", place.into),
            None => "Ready to merge".into(),
        },
        (BranchState::Merged { .. }, _) => "Merged".into(),
        (BranchState::Finished { .. }, _) => "Done".into(),
        (BranchState::Dropped, _) => "Closed".into(),
        (BranchState::Waiting, _) => {
            waits_for(branch, tree).unwrap_or_else(|| "About to start".into())
        }
        (BranchState::Working, _) if branch.is_to_be_planned() => {
            "Its manager plans the steps".into()
        }
        (BranchState::Working, _) => {
            format!(
                "{} of {}",
                branch.done_steps(),
                steps(branch.planned_steps())
            ) + " done"
        }
    }
}

/// `None` if nothing has to be ready before it.
pub(crate) fn waits_for(branch: &TreeBranch, tree: &Tree) -> Option<String> {
    let before = branch.branch.after.iter().filter_map(|id| tree.branch(id));
    let unfinished = before
        .filter(|before| !before.branch.state.can_be_built_on())
        .filter_map(|before| before.number)
        .collect::<Vec<_>>();
    let names = numbered("branch", "branches", &unfinished);
    match unfinished.len() {
        0 => None,
        1 => Some(format!("Starts when {names} is ready")),
        _ => Some(format!("Starts when {names} are ready")),
    }
}

/// Such as "branches 1, 2 and 4".
fn numbered(one: &str, many: &str, numbers: &[usize]) -> String {
    let words = numbers.iter().map(usize::to_string).collect::<Vec<_>>();
    match words.split_last() {
        None => format!("the {one} before"),
        Some((only, [])) => format!("{one} {only}"),
        Some((last, others)) => format!("{many} {} and {last}", others.join(", ")),
    }
}

/// What to say of running plans instead of that they run, once all that is left of
/// one is for the user to merge or to read.
pub fn left_for_user<'a>(plans: impl IntoIterator<Item = &'a Plan>) -> Option<String> {
    let mut to_read = 0;
    let mut to_merge = 0;
    for plan in plans {
        if plan.branches.iter().any(|branch| {
            !branch.state.is_over() && !matches!(branch.state, BranchState::Ready { .. })
        }) {
            continue;
        }
        for item in plan.waiting() {
            match item.what {
                WaitingItem::Branch(_, _, BranchWait::Read) => to_read += 1,
                WaitingItem::Branch(_, _, BranchWait::Merge) => to_merge += 1,
                _ => {}
            }
        }
    }
    let does = match (to_read, to_merge) {
        (0, 0) => return None,
        (0, _) => "merge",
        (_, 0) => "read",
        _ => "look at",
    };
    Some(match to_read + to_merge {
        1 => format!("1 branch to {does}"),
        count => format!("{count} branches to {does}"),
    })
}

/// Where a branch starts, if that is not simply where the project is.
pub(crate) fn starts_from(base: &Base) -> Option<String> {
    match base {
        Base::Project => None,
        Base::Commit(commit) => Some(format!("From {commit}")),
        Base::PullRequest(number) => Some(format!("Pull request {number}")),
    }
}

pub(crate) fn agents(count: u32) -> String {
    match count {
        1 => "1 agent".into(),
        count => format!("{count} agents"),
    }
}

pub(crate) fn steps(count: usize) -> String {
    match count {
        1 => "1 step".into(),
        count => format!("{count} steps"),
    }
}

pub(crate) fn how_often(times: u32) -> String {
    match times {
        1 => "once".into(),
        2 => "twice".into(),
        times => format!("{times} times"),
    }
}

fn need_line(need: Option<&str>) -> String {
    need.map_or_else(|| "Needs you".into(), |need| format!("It {need}"))
}

/// Of a longer text, enough for a line that is cut off at the end.
pub(crate) fn in_one_line(text: &str) -> String {
    let words = text.split_whitespace().take(40);
    // The marks of code are noise where it is not set as code.
    words.collect::<Vec<_>>().join(" ").replace('`', "")
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{AgentStatus, Merging, Refusal, Step, Verdict};

    use super::*;
    use crate::example::{Example, example_project, step, writes};

    fn tree(example: Example) -> Tree {
        let project = example_project(example);
        Tree::of(&project.plans[0], &project.agents)
    }

    #[test]
    fn a_step_names_the_agent_who_answered() {
        let mut project = example_project(Example::Proposed);
        project.requests.push(
            serde_json::from_value(serde_json::json!({
                "id": 17, "project": project.project, "asked_ms": 1,
                "from": {"name": "manager"}, "to": {"name": "Mira"},
                "task": "Where?", "outcome": {"state": "answered", "text": "In the parser"}
            }))
            .unwrap(),
        );
        let mut tree = Tree::of(&project.plans[0], &project.agents);
        let step = &mut tree.branches[0].steps[0];
        let name = step_name(step, Some(&project));
        step.step.draft.advice = Some(Advice::Answer(project.requests[0].id));
        assert_eq!(
            step_name(step, Some(&project)),
            format!("{name} with advice from Mira")
        );
    }

    #[test]
    fn a_question_names_the_chat_before_approval_and_while_the_step_waits() {
        let mut tree = tree(Example::Proposed);
        let branch = &mut tree.branches[0];
        let step = &mut branch.steps[0];
        step.step.draft.advice = Some(Advice::Ask {
            chat: agent_hub_client::TerminalId {
                address: "t9".into(),
                created_ms: 91,
            },
            name: "Mira".into(),
            question: "Where?".into(),
        });
        assert!(step_name(step, None).ends_with("with advice from Mira"));
        step.step.advice_status = Some(AdviceStatus::Waiting);
        assert_eq!(
            starts_when(&branch.steps[0], branch),
            "Waiting for advice from Mira"
        );
    }

    fn lines(tree: &Tree) -> Vec<String> {
        let mut lines = Vec::new();
        for branch in &tree.branches {
            lines.push(branch_line(branch, tree));
            lines.extend(branch.steps.iter().map(|step| step_line(step, branch)));
        }
        lines
    }

    #[test]
    fn a_plan_that_only_waits_to_be_merged_says_so() {
        let mut plan = example_project(Example::Running).plans.remove(0);
        assert_eq!(left_for_user([&plan]), None);
        for branch in &mut plan.branches {
            branch.state = BranchState::ready("");
            branch.steps = vec![Step::new(writes("only"))];
        }
        assert_eq!(
            left_for_user([&plan]).as_deref(),
            Some("3 branches to merge")
        );
        let mut to_read = plan.clone();
        to_read.branches.truncate(1);
        to_read.branches[0].steps = vec![Step::new(step("only", StepKind::Read))];
        assert_eq!(
            left_for_user([&to_read]).as_deref(),
            Some("1 branch to read")
        );
        assert_eq!(
            left_for_user([&plan, &to_read]).as_deref(),
            Some("4 branches to look at")
        );
        let still_works = example_project(Example::Running).plans.remove(0);
        assert_eq!(
            left_for_user([&plan, &still_works, &plan]).as_deref(),
            Some("6 branches to merge")
        );
        plan.branches[0].state = BranchState::Merged {
            into: None,
            summary: String::new(),
            commit: None,
        };
        plan.branches[1].state = BranchState::Dropped;
        assert_eq!(left_for_user([&plan]).as_deref(), Some("1 branch to merge"));
        plan.branches[2].state = BranchState::Ready {
            summary: String::new(),
            merging: Some(Merging::Refused(Refusal {
                reason: "it fails".into(),
                printed: None,
            })),
        };
        assert_eq!(left_for_user([&plan]), None);
        plan.branches[2].state = BranchState::Merged {
            into: None,
            summary: String::new(),
            commit: None,
        };
        assert_eq!(left_for_user([&plan]), None);
    }

    #[test]
    fn a_proposal_says_what_will_happen() {
        assert_eq!(
            lines(&tree(Example::Proposed)),
            [
                "About to start",
                "Check: cargo test",
                "Reviews step 1",
                "Check: cargo test",
                "Check: cargo test",
                "Starts when branch 1 is ready",
                "Check: cargo test",
                "Check: cargo test",
                "Only reads",
                "About to start",
            ]
        );
    }

    #[test]
    fn a_test_says_what_it_waits_for_and_what_it_found() {
        let mut project = example_project(Example::Running);
        let steps = &mut project.plans[0].branches[0].steps;
        steps.truncate(3);
        steps[2].draft.kind = StepKind::Test;
        steps[2].draft.after = vec![steps[0].draft.id.clone()];
        let line = |project: &ProjectState| {
            let tree = Tree::of(&project.plans[0], &project.agents);
            let branch = &tree.branches[0];
            step_line(&branch.steps[2], branch)
        };
        project.plans[0].branches[0].steps[2].state = StepState::Waiting;
        assert_eq!(line(&project), "Starts when step 1 is done");
        project.plans[0].branches[0].steps[2].state = StepState::Done {
            answer: "Nobody can sign in".into(),
            verdict: Some(Verdict::NeedsChanges),
        };
        assert_eq!(line(&project), "Found a problem: Nobody can sign in");
    }

    #[test]
    fn a_running_plan_says_how_it_goes() {
        assert_eq!(
            lines(&tree(Example::Running)),
            [
                "Step 4 needs you",
                "In review, sent back once",
                "Working",
                "Starts when step 2 is done",
                "It asks: Should old sessions end at once?",
                "1 of 3 steps done",
                "Checking: cargo test",
                "Starts when step 1 is done",
                "Four places need a customer: cart.rs, pay.rs, mail.rs, tax.rs.",
                "Its manager plans the steps",
            ]
        );
    }

    #[test]
    fn a_step_whose_agent_is_at_its_limit_needs_nobody() {
        let mut project = example_project(Example::Running);
        let step = &project.plans[0].branches[0].steps[1];
        assert_eq!(step.state, StepState::Working);
        let address = step.agent.as_ref().and_then(|agent| agent.address.clone());
        let mut agents = project.agents.iter_mut();
        let agent = agents.find(|agent| Some(&agent.address) == address.as_ref());
        agent.expect("whoever does it").status = AgentStatus::AtLimit;
        let tree = Tree::of(&project.plans[0], &project.agents);
        let (branch, step) = (&tree.branches[0], &tree.branches[0].steps[1]);
        assert_eq!(step_line(step, branch), "Goes on when your limit is new");
        assert_eq!(step.standing, Standing::Waiting);
    }
}
