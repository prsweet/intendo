//! What goes on in a plan right now, in words for somebody who does not know the chart.

use agent_hub_client::{BranchState, Merging, PlanState, Standing, StepKind, StepState};

use crate::tree::{Tree, TreeBranch, TreeStep};

/// The sentence above the chart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Now {
    pub(crate) text: String,
    pub(crate) standing: Option<Standing>,
}

const NOTHING_TO_DO: &str = "Nothing for you to do yet.";
const SEE_WHY: &str = "Click it to see why, and to say how it goes on.";

impl Now {
    pub(crate) fn of(tree: &Tree) -> Self {
        let plain = |text: &str| Self {
            text: text.into(),
            standing: None,
        };
        match &tree.plan.state {
            PlanState::Proposed => {
                plain("The project manager proposes this. Nothing starts before you approve it.")
            }
            PlanState::ChangesWanted { .. } => {
                plain("The project manager is changing the plan as you asked.")
            }
            PlanState::Running if tree.plan.change.is_some() => plain(
                "The project manager wants to change the plan. Until you decide, everything goes \
                 on as before.",
            ),
            PlanState::Running => running(tree),
            PlanState::Done => Self {
                text: how_it_ended(tree),
                standing: Some(Standing::Done),
            },
            PlanState::Cancelled => plain("You stopped this plan."),
        }
    }
}

/// The most urgent first, and of the rest only what it is about.
fn running(tree: &Tree) -> Now {
    let branches = tree.in_order().into_iter().map(|(branch, _)| branch);
    let branches = branches.collect::<Vec<_>>();
    let say = |standing, sentences: &[&str]| {
        let sentences = sentences.iter().copied().filter(|it| !it.is_empty());
        Now {
            text: sentences.collect::<Vec<_>>().join(" "),
            standing: Some(standing),
        }
    };

    if tree.by_needs_you {
        return say(Standing::NeedsYou, &["The project manager needs you."]);
    }
    let needs = branches.iter().flat_map(|branch| needs(branch));
    let needs = needs.collect::<Vec<_>>();
    if let Some((first, others)) = needs.split_first() {
        let others = match others.len() {
            0 => String::new(),
            1 => "1 more needs you as well.".into(),
            count => format!("{count} more need you as well."),
        };
        return say(Standing::NeedsYou, &[first, others.as_str()]);
    }
    if let Some(failed) = branches.iter().find_map(|branch| failed(branch)) {
        let failed = format!("{failed} failed.");
        return say(Standing::Failed, &[&failed, SEE_WHY]);
    }
    let is_refused =
        |branch: &&&TreeBranch| matches!(branch.branch.merging(), Some(Merging::Refused(_)));
    if let Some(number) = branches.iter().find(is_refused).and_then(|it| it.number) {
        let refused = format!("Branch {number} was not merged.");
        return say(Standing::NeedsYou, &[&refused, SEE_WHY]);
    }

    let at_work = branches.iter().flat_map(|branch| at_work(branch));
    let at_work = at_work.collect::<Vec<_>>();
    let ready = branches
        .iter()
        .filter(|branch| branch.standing == Standing::Ready)
        .filter_map(|branch| Some((branch.number?, branch.branch.only_looks())))
        .collect::<Vec<_>>();
    if let Some((first, _)) = ready.first() {
        let to_read = ready.iter().filter(|(_, only_looks)| *only_looks).count();
        let ready = match (ready.len() - to_read, to_read) {
            (0, 1) => format!("Branch {first} is ready. Read what it found."),
            (0, count) => format!("{count} branches are ready. Read what they found."),
            (1, 0) => format!("Branch {first} is ready. Look at its changes and merge it."),
            (count, 0) => {
                format!("{count} branches are ready. Look at their changes and merge them.")
            }
            (to_merge, _) => {
                let count = to_merge + to_read;
                format!("{count} branches are ready: {to_read} to read, {to_merge} to merge.")
            }
        };
        let others = match at_work.is_empty() {
            true => "",
            false => "The others go on meanwhile.",
        };
        return say(Standing::Ready, &[&ready, others]);
    }
    let said = match at_work.as_slice() {
        [] => "The next step is about to start.".into(),
        [only] => format!("{only}."),
        [first, second] => format!("{first}, and {second}."),
        [first, second, others @ ..] => match others.len() {
            1 => format!("{first}, {second}, and 1 more is at work."),
            count => format!("{first}, {second}, and {count} more are at work."),
        },
    };
    let is_at_limit =
        |branch: &&TreeBranch| branch.is_at_work() && branch.standing == Standing::Waiting;
    let goes_on =
        |branch: &&TreeBranch| matches!(branch.standing, Standing::Working | Standing::Checking);
    let standing = match branches.iter().any(is_at_limit) && !branches.iter().any(goes_on) {
        true => Standing::Waiting,
        false => Standing::Working,
    };
    say(standing, &[&said, NOTHING_TO_DO])
}

fn needs(branch: &TreeBranch) -> impl Iterator<Item = String> {
    let sentence = |who: &str, need: Option<&str>| {
        let mut sentence = format!("{who} {}", need.unwrap_or("needs you"));
        if !sentence.ends_with(['.', '?', '!']) {
            sentence.push('.');
        }
        sentence
    };
    let manager = branch.branch.manager.as_ref().zip(branch.need.as_deref());
    let manager = manager.map(|(manager, need)| sentence(manager.choice.name(), Some(need)));
    let steps = branch
        .steps
        .iter()
        .filter(|step| step.standing == Standing::NeedsYou)
        .map(move |step| sentence(step.step.draft.who.name(), step.need.as_deref()));
    manager.into_iter().chain(steps)
}

/// What nobody but the user can get going again. A branch manager sees to its steps.
fn failed(branch: &TreeBranch) -> Option<String> {
    if branch.standing != Standing::Failed {
        return None;
    }
    let mut steps = branch.steps.iter();
    let step = steps
        .find(|step| step.standing == Standing::Failed)
        .filter(|_| !matches!(branch.branch.state, BranchState::Failed { .. }))
        .and_then(|step| step.number);
    let number = branch.number?;
    Some(match step {
        Some(step) => format!("Step {step} of branch {number}"),
        None => format!("Branch {number}"),
    })
}

fn at_work(branch: &TreeBranch) -> Vec<String> {
    if let Some(number) = branch.number.filter(|_| branch.branch.is_merging()) {
        return vec![format!("Branch {number} is being checked and merged")];
    }
    if !branch.is_at_work() {
        return Vec::new();
    }
    let steps = branch.steps.iter();
    let steps = steps.filter_map(|step| does_now(step, branch));
    let steps = steps.collect::<Vec<_>>();
    match (&branch.branch.manager, branch.number) {
        (Some(manager), Some(number)) if steps.is_empty() => {
            let manager = manager.choice.name();
            vec![match branch.steps.is_empty() {
                true => format!("{manager} is planning branch {number}"),
                false => format!("{manager} is seeing to branch {number}"),
            }]
        }
        _ => steps,
    }
}

fn does_now(step: &TreeStep, branch: &TreeBranch) -> Option<String> {
    let draft = &step.step.draft;
    let who = draft.who.name();
    match (&step.step.state, &draft.kind) {
        _ if step.is_at_limit() => Some(format!("{who} goes on when your limit is new")),
        (StepState::Working, StepKind::Review { reviews }) => Some(match branch.step(reviews) {
            Some(reviewed) => {
                let writer = whose(reviewed.step.draft.who.name());
                format!("{who} is reviewing {writer} changes")
            }
            None => format!("{who} is reviewing"),
        }),
        (StepState::Working, StepKind::Test) => Some(match branch.number {
            Some(number) => format!("{who} is trying out branch {number}"),
            None => format!("{who} is trying it out"),
        }),
        (StepState::Working, _) => Some(format!("{who} is working on “{}”", draft.title)),
        (StepState::Checking, _) => Some(format!("{} changes are being checked", whose(who))),
        // Whoever reviews it says so.
        _ => None,
    }
}

fn whose(name: &str) -> String {
    match name.ends_with('s') {
        true => format!("{name}'"),
        false => format!("{name}'s"),
    }
}

fn how_it_ended(tree: &Tree) -> String {
    let count = |is_so: fn(&BranchState) -> bool| {
        let branches = tree.branches.iter();
        branches.filter(|it| is_so(&it.branch.state)).count()
    };
    let merged = count(|state| matches!(state, BranchState::Merged { .. }));
    let read = count(|state| matches!(state, BranchState::Finished { .. }));
    let closed = tree.branches.len() - merged - read;
    let merged = match merged {
        0 if read > 0 && closed == 0 => None,
        0 => Some("nothing was merged".into()),
        1 => Some("1 branch is merged".into()),
        count => Some(format!("{count} branches are merged")),
    };
    let read = match read {
        0 => None,
        1 => Some("1 branch was read".into()),
        count => Some(format!("{count} branches were read")),
    };
    let closed = match closed {
        0 => None,
        1 => Some("1 was closed".into()),
        count => Some(format!("{count} were closed")),
    };
    let ended = [merged, read, closed].into_iter().flatten();
    format!("Done: {}.", ended.collect::<Vec<_>>().join(", "))
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{AgentStatus, BranchId, ProjectState, StepKind};

    use super::*;
    use crate::example::{Example, example_project};

    fn now(project: &ProjectState) -> String {
        Now::of(&Tree::of(&project.plans[0], &project.agents)).text
    }

    #[test]
    fn whatever_needs_the_user_comes_first() {
        let mut project = example_project(Example::Running);
        assert_eq!(
            now(&project),
            "writer asks: Should old sessions end at once?"
        );

        for agent in &mut project.agents {
            if agent.status.needs_user() {
                agent.status = AgentStatus::Working;
            }
        }
        assert_eq!(
            now(&project),
            "reviewer is reviewing writer's changes, writer is working on “Describe it”, and \
             2 more are at work. Nothing for you to do yet."
        );

        // Branch 2 has nobody who leads it.
        project.plans[0].branches[1].steps[0].state = StepState::Failed {
            reason: "No idea".into(),
        };
        assert_eq!(
            now(&project),
            "Step 1 of branch 2 failed. Click it to see why, and to say how it goes on."
        );
    }

    #[test]
    fn whoever_is_at_their_limit_does_not_work() {
        let mut project = example_project(Example::Running);
        project.plans[0].branches.truncate(1);
        for agent in &mut project.agents {
            agent.status = AgentStatus::AtLimit;
        }
        let now = Now::of(&Tree::of(&project.plans[0], &project.agents));
        assert_eq!(
            now.text,
            "reviewer goes on when your limit is new, and writer goes on when your limit is new. \
             Nothing for you to do yet."
        );
        assert_eq!(now.standing, Some(Standing::Waiting));

        project.plans[0].branches[0].state = BranchState::Ready {
            summary: String::new(),
            merging: Some(Merging::Checking),
        };
        let now = Now::of(&Tree::of(&project.plans[0], &project.agents));
        assert_eq!(now.standing, Some(Standing::Working));
    }

    #[test]
    fn it_says_what_the_user_can_do_next() {
        assert_eq!(
            now(&example_project(Example::Proposed)),
            "The project manager proposes this. Nothing starts before you approve it."
        );
        assert_eq!(
            now(&example_project(Example::Ready)),
            "Branch 1 is ready. Look at its changes and merge it. The others go on meanwhile."
        );
        assert_eq!(
            now(&example_project(Example::ToRead)),
            "Branch 1 is ready. Read what it found."
        );
        let mut both = example_project(Example::ToRead);
        let mut other = both.plans[0].branches[0].clone();
        other.id = BranchId("other".into());
        other.steps[0].draft.kind = StepKind::Write { check: None };
        both.plans[0].branches.push(other);
        assert_eq!(now(&both), "2 branches are ready: 1 to read, 1 to merge.");
        assert_eq!(
            now(&example_project(Example::NotMerged)),
            "Branch 1 was not merged. Click it to see why, and to say how it goes on."
        );

        let mut project = example_project(Example::Running);
        project.agents.clear();
        let plan = &mut project.plans[0];
        plan.branches.truncate(1);
        plan.branches[0].steps.clear();
        assert_eq!(
            now(&project),
            "lead is planning branch 1. Nothing for you to do yet."
        );

        let plan = &mut project.plans[0];
        plan.state = PlanState::Done;
        plan.branches[0].state = BranchState::Merged {
            into: None,
            summary: String::new(),
            commit: None,
        };
        assert_eq!(now(&project), "Done: 1 branch is merged.");
        let read = BranchState::Finished {
            summary: String::new(),
        };
        let mut other = project.plans[0].branches[0].clone();
        other.state = read.clone();
        project.plans[0].branches.push(other);
        assert_eq!(
            now(&project),
            "Done: 1 branch is merged, 1 branch was read."
        );
        project.plans[0].branches[0].state = read;
        assert_eq!(now(&project), "Done: 2 branches were read.");
    }
}
