use std::fmt;

use agent_hub_client::{
    Agent, Branch, BranchDraft, BranchId, BranchState, Party, Plan, PlanState, Standing, Step,
    StepId, StepKind, StepState,
};
use agent_hub_store::need_in_words;
use collections::{HashMap, HashSet};

use crate::edits::Edits;

/// Where a branch or a step is in its plan.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Place {
    pub(crate) branch: BranchId,
    /// The branch itself if unset.
    pub(crate) step: Option<StepId>,
}

impl fmt::Display for Place {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.step {
            Some(step) => write!(formatter, "{}/{step}", self.branch),
            None => write!(formatter, "{}", self.branch),
        }
    }
}

/// What a change that waits for the user does to something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    Same,
    New,
    Different,
    Gone,
}

/// A plan as it is drawn: how everything stands, and if a change to it waits, how it
/// would be together with what would go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Tree {
    pub(crate) plan: Plan,
    /// What the user has to decide about: the plan or a change to it.
    pub(crate) proposal: Option<Vec<BranchDraft>>,
    pub(crate) by_needs_you: bool,
    pub(crate) branches: Vec<TreeBranch>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TreeBranch {
    pub(crate) branch: Branch,
    /// Counts from the top of the chart. Without one if a change takes it away.
    pub(crate) number: Option<usize>,
    pub(crate) standing: Standing,
    /// What its manager waits for from the user, in words.
    pub(crate) need: Option<String>,
    pub(crate) mark: Mark,
    pub(crate) steps: Vec<TreeStep>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TreeStep {
    pub(crate) step: Step,
    /// Counts within its branch. Without one if a change takes it away.
    pub(crate) number: Option<usize>,
    pub(crate) standing: Standing,
    /// What whoever does it waits for from the user, in words.
    pub(crate) need: Option<String>,
    pub(crate) mark: Mark,
}

impl Tree {
    /// `agents`: those of the project.
    pub(crate) fn of(plan: &Plan, agents: &[Agent]) -> Self {
        let branches = match &plan.change {
            None => {
                let branches = plan.branches.iter();
                branches
                    .map(|branch| (branch.clone(), Mark::Same))
                    .collect()
            }
            Some(change) => changed_branches(plan, &change.branches),
        };
        let by_needs_you = agents.iter().any(|agent| {
            Some(&agent.address) == plan.by.address.as_ref() && agent.status.needs_user()
        });
        let mut tree = Self {
            plan: plan.clone(),
            proposal: proposal(plan),
            by_needs_you,
            branches: branches
                .into_iter()
                .map(|(branch, mark)| {
                    let before = plan.change.as_ref().and(plan.branch(&branch.id));
                    let is_changing = plan.change.is_some();
                    let need = |party: Option<&Party>| {
                        let address = party?.address.as_ref()?;
                        let agent = agents.iter().find(|agent| agent.address == *address)?;
                        need_in_words(agent)
                    };
                    TreeBranch {
                        standing: branch.standing(plan.id, agents),
                        need: need(
                            branch
                                .manager
                                .as_ref()
                                .and_then(|manager| manager.agent.as_ref()),
                        ),
                        steps: marked_steps(&branch, mark, before, is_changing)
                            .into_iter()
                            .map(|(step, mark)| TreeStep {
                                standing: step.standing(agents),
                                need: need(step.agent.as_ref()),
                                step,
                                number: None,
                                mark,
                            })
                            .collect(),
                        branch,
                        number: None,
                        mark,
                    }
                })
                .collect(),
        };
        tree.count();
        tree
    }

    fn count(&mut self) {
        let ordered = self.in_order().into_iter().map(|(branch, _)| branch);
        let numbers = ordered
            .filter(|branch| branch.mark != Mark::Gone)
            .zip(1..)
            .map(|(branch, number)| (branch.branch.id.clone(), number))
            .collect::<HashMap<_, _>>();
        for branch in &mut self.branches {
            branch.number = numbers.get(&branch.branch.id).copied();
            let steps = branch.steps.iter_mut();
            for (step, number) in steps.filter(|step| step.mark != Mark::Gone).zip(1..) {
                step.number = Some(number);
            }
        }
    }

    /// Every branch as it comes from top to bottom, with how many build on each other
    /// up to it. One that builds on another comes right below it.
    pub(crate) fn in_order(&self) -> Vec<(&TreeBranch, usize)> {
        fn add<'a>(
            branch: &'a TreeBranch,
            tree: &'a Tree,
            found: &mut Vec<(&'a TreeBranch, usize)>,
        ) {
            let depth_of = |found: &[(&TreeBranch, usize)], id: &BranchId| {
                let mut found = found.iter();
                found
                    .find(|(known, _)| known.branch.id == *id)
                    .map(|(_, depth)| *depth)
            };
            if depth_of(found, &branch.branch.id).is_some() {
                return;
            }
            let mut depth = 0;
            for id in &branch.branch.after {
                match depth_of(found, id) {
                    Some(before) => depth = depth.max(before + 1),
                    // It is added after that one.
                    None if tree.branch(id).is_some() => return,
                    None => {}
                }
            }
            found.push((branch, depth));
            for later in &tree.branches {
                if later.branch.after.contains(&branch.branch.id) {
                    add(later, tree, found);
                }
            }
        }

        let mut found = Vec::with_capacity(self.branches.len());
        for branch in &self.branches {
            add(branch, self, &mut found);
        }
        found
    }

    pub(crate) fn branch(&self, id: &BranchId) -> Option<&TreeBranch> {
        self.branches.iter().find(|branch| branch.branch.id == *id)
    }

    pub(crate) fn step(&self, branch: &BranchId, step: &StepId) -> Option<&TreeStep> {
        self.branch(branch)?.step(step)
    }

    pub(crate) fn has(&self, place: &Place) -> bool {
        match &place.step {
            Some(step) => self.step(&place.branch, step).is_some(),
            None => self.branch(&place.branch).is_some(),
        }
    }

    /// How many agents can be at work at the same time, at most.
    pub(crate) fn most_at_once(&self, edits: &Edits) -> u32 {
        let branches = self
            .branches
            .iter()
            .filter(|branch| branch.mark != Mark::Gone && !branch.branch.state.is_over())
            .collect::<Vec<_>>();
        self.heaviest(&branches, edits)
    }

    /// The most agents of branches that can all run together.
    fn heaviest(&self, branches: &[&TreeBranch], edits: &Edits) -> u32 {
        let Some((first, others)) = branches.split_first() else {
            return 0;
        };
        let beside = others
            .iter()
            .copied()
            .filter(|other| !self.comes_before(first, other) && !self.comes_before(other, first))
            .collect::<Vec<_>>();
        let with_it = first.most_at_once(edits) + self.heaviest(&beside, edits);
        if beside.len() == others.len() {
            with_it
        } else {
            with_it.max(self.heaviest(others, edits))
        }
    }

    fn comes_before(&self, earlier: &TreeBranch, later: &TreeBranch) -> bool {
        let mut seen = HashSet::default();
        let mut open = later.branch.after.iter().collect::<Vec<_>>();
        while let Some(id) = open.pop() {
            if *id == earlier.branch.id {
                return true;
            }
            if seen.insert(id)
                && let Some(branch) = self.branch(id)
            {
                open.extend(&branch.branch.after);
            }
        }
        false
    }
}

impl TreeBranch {
    pub(crate) fn step(&self, id: &StepId) -> Option<&TreeStep> {
        self.steps.iter().find(|step| step.step.draft.id == *id)
    }

    pub(crate) fn place(&self) -> Place {
        Place {
            branch: self.branch.id.clone(),
            step: None,
        }
    }

    pub(crate) fn place_of(&self, step: &TreeStep) -> Place {
        Place {
            branch: self.branch.id.clone(),
            step: Some(step.step.draft.id.clone()),
        }
    }

    pub(crate) fn done_steps(&self) -> usize {
        let steps = self.steps.iter();
        steps
            .filter(|step| step.standing == Standing::Done && step.mark != Mark::Gone)
            .count()
    }

    pub(crate) fn planned_steps(&self) -> usize {
        let steps = self.steps.iter();
        steps.filter(|step| step.mark != Mark::Gone).count()
    }

    /// Whether its manager still has to say what is done in it.
    pub(crate) fn is_to_be_planned(&self) -> bool {
        self.steps.is_empty() && self.branch.manager.is_some() && !self.branch.state.is_over()
    }

    /// Whether it has begun and there is something left to do in it.
    pub(crate) fn is_at_work(&self) -> bool {
        self.branch.state == BranchState::Working
    }

    fn most_at_once(&self, edits: &Edits) -> u32 {
        let limit = edits.limit(&self.branch.id, self.branch.limit);
        match &self.branch.manager {
            // It may plan more steps than there are now.
            Some(_) => 1 + limit,
            None => limit.min(self.planned_steps() as u32),
        }
    }

    /// Whether its manager can still be given to somebody else.
    pub(crate) fn can_choose_manager(&self) -> bool {
        let manager = self.branch.manager.as_ref();
        self.can_choose_limit() && manager.is_some_and(|manager| manager.agent.is_none())
    }

    pub(crate) fn can_choose_limit(&self) -> bool {
        self.mark != Mark::Gone && !self.branch.state.is_over()
    }
}

impl TreeStep {
    /// Whether it can still be given to somebody else.
    pub(crate) fn can_choose(&self) -> bool {
        self.mark != Mark::Gone && self.step.state == StepState::Waiting
    }

    /// The steps of its branch that come before it.
    pub(crate) fn comes_after(&self) -> impl Iterator<Item = &StepId> {
        let draft = &self.step.draft;
        let reviewed = match &draft.kind {
            StepKind::Review { reviews } => Some(reviews),
            StepKind::Write { .. } | StepKind::Read => None,
        };
        let reviewed = reviewed.filter(|id| !draft.after.contains(id));
        reviewed.into_iter().chain(&draft.after)
    }
}

fn proposal(plan: &Plan) -> Option<Vec<BranchDraft>> {
    match &plan.change {
        Some(change) => Some(change.branches.clone()),
        None if plan.state == PlanState::Proposed => {
            Some(plan.branches.iter().map(Branch::draft).collect())
        }
        None => None,
    }
}

fn changed_branches(plan: &Plan, drafts: &[BranchDraft]) -> Vec<(Branch, Mark)> {
    let mut branches = plan
        .follow(drafts.to_vec())
        .into_iter()
        .map(|branch| {
            let mark = match plan.branch(&branch.id) {
                None => Mark::New,
                Some(before)
                    if branch.state == BranchState::Dropped && before.state != branch.state =>
                {
                    Mark::Gone
                }
                Some(before) if is_same(before, &branch) => Mark::Same,
                Some(_) => Mark::Different,
            };
            (branch, mark)
        })
        .collect::<Vec<_>>();
    // What has not begun is simply forgotten. The user should see that it goes.
    for (index, branch) in plan.branches.iter().enumerate() {
        if !branches.iter().any(|(kept, _)| kept.id == branch.id) {
            let index = index.min(branches.len());
            branches.insert(index, (branch.clone(), Mark::Gone));
        }
    }
    branches
}

/// Apart from their steps, which are marked one by one.
fn is_same(before: &Branch, after: &Branch) -> bool {
    let without_steps = |branch: &Branch| BranchDraft {
        steps: Vec::new(),
        ..branch.draft()
    };
    without_steps(before) == without_steps(after)
}

fn marked_steps(
    branch: &Branch,
    mark: Mark,
    before: Option<&Branch>,
    is_changing: bool,
) -> Vec<(Step, Mark)> {
    let mut steps = branch
        .steps
        .iter()
        .map(|step| {
            let known = before.and_then(|before| before.step(&step.draft.id));
            let mark = match known {
                _ if mark == Mark::Gone => Mark::Gone,
                _ if !is_changing => Mark::Same,
                None => Mark::New,
                Some(known) if known.draft == step.draft => Mark::Same,
                Some(_) => Mark::Different,
            };
            (step.clone(), mark)
        })
        .collect::<Vec<_>>();
    for (index, step) in before.iter().flat_map(|before| &before.steps).enumerate() {
        if !steps.iter().any(|(kept, _)| kept.draft.id == step.draft.id) {
            steps.insert(index.min(steps.len()), (step.clone(), Mark::Gone));
        }
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::{branch, change, plan, step, writes};

    fn marks(tree: &Tree) -> Vec<(String, Mark)> {
        let mut marks = Vec::new();
        for branch in &tree.branches {
            marks.push((branch.branch.id.to_string(), branch.mark));
            for step in &branch.steps {
                let name = format!("{}/{}", branch.branch.id, step.step.draft.id);
                marks.push((name, step.mark));
            }
        }
        marks
    }

    #[test]
    fn a_change_shows_what_is_new_different_and_gone() {
        let mut running = plan(vec![
            branch("api", vec![writes("add"), writes("test"), writes("tidy")]),
            branch("later", vec![writes("add")]),
            branch("begun", vec![writes("add")]),
        ]);
        running.state = PlanState::Running;
        running.branches[0].state = BranchState::Working;
        running.branches[2].state = BranchState::Working;
        let mut other_test = writes("test");
        other_test.task = "Something else".into();
        running.change = Some(change(vec![
            branch("api", vec![writes("add"), other_test, writes("docs")]),
            branch("web", vec![writes("page")]),
        ]));

        let tree = Tree::of(&running, &[]);
        let marks = marks(&tree);
        let marks = marks.iter().map(|(name, mark)| (name.as_str(), *mark));
        assert_eq!(
            marks.collect::<Vec<_>>(),
            [
                ("api", Mark::Same),
                ("api/add", Mark::Same),
                ("api/test", Mark::Different),
                ("api/tidy", Mark::Gone),
                ("api/docs", Mark::New),
                ("later", Mark::Gone),
                ("later/add", Mark::Gone),
                ("web", Mark::New),
                ("web/page", Mark::New),
                ("begun", Mark::Gone),
                ("begun/add", Mark::Gone),
            ]
        );
    }

    #[test]
    fn what_a_change_takes_away_is_not_counted() {
        let mut first = branch("first", vec![writes("a"), writes("b"), writes("c")]);
        first.after = vec![BranchId("second".into())];
        let second = branch("second", vec![]);
        let numbers = |tree: &Tree| {
            let branches = tree.branches.iter().map(|branch| branch.number);
            let steps = tree.branches[0].steps.iter().map(|step| step.number);
            (branches.collect::<Vec<_>>(), steps.collect::<Vec<_>>())
        };
        let mut running = plan(vec![first.clone(), second]);
        assert_eq!(
            numbers(&Tree::of(&running, &[])),
            // As they are from top to bottom, not as they were written down.
            (vec![Some(2), Some(1)], vec![Some(1), Some(2), Some(3)])
        );
        running.state = PlanState::Running;
        first.steps.remove(1);
        first.after.clear();
        running.change = Some(change(vec![first]));
        assert_eq!(
            numbers(&Tree::of(&running, &[])),
            (vec![Some(1), None], vec![Some(1), None, Some(2)])
        );
    }

    #[test]
    fn branches_that_wait_for_each_other_do_not_add_up() {
        let mut first = branch("first", vec![]);
        first.limit = 2;
        let mut second = branch("second", vec![]);
        second.limit = 5;
        second.after = vec![first.id.clone()];
        let mut third = branch("third", vec![]);
        third.limit = 1;
        third.after = vec![second.id.clone()];
        let mut beside = branch("beside", vec![writes("one"), writes("two")]);
        beside.manager = None;
        let tree = Tree::of(&plan(vec![first, second, third, beside]), &[]);
        // The second with its manager, and both steps beside it.
        assert_eq!(tree.most_at_once(&Edits::default()), 6 + 2);
    }

    #[test]
    fn a_review_comes_after_what_it_reviews() {
        let review = step(
            "look",
            StepKind::Review {
                reviews: StepId("add".into()),
            },
        );
        let tree = Tree::of(&plan(vec![branch("api", vec![writes("add"), review])]), &[]);
        let steps = &tree.branches[0].steps;
        assert_eq!(steps[1].comes_after().count(), 1);
        assert_eq!(steps[0].comes_after().count(), 0);
    }
}
