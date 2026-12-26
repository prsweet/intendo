use std::path::{Path, PathBuf};

use agent_hub_client::{
    Agent, Branch, BranchId, BranchState, Merging, Overlap, Plan, PlanId, PlanState, ProjectChange,
    ProjectState, SavedAgent, Standing,
};
use collections::HashSet;
use gpui::{Context, EventEmitter};

/// What the hub knows about one project.
pub struct ProjectAgents {
    directory: PathBuf,
    state: Option<ProjectState>,
    /// Names that somebody saves in the editor, who need not be told of it.
    being_saved: HashSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectAgentsEvent {
    /// Agents were saved for this project by somebody else, such as an agent.
    AgentsAdded(Vec<SavedAgent>),
    /// More agents than before changed these files.
    FilesOverlap(Vec<Overlap>),
    /// A plan, or a change to one, waits for the user.
    PlanProposed(PlanId),
    /// The agent at this address waits for the user. Its status says what for.
    AgentNeedsUser(String),
    /// The user can look at this branch and merge it.
    BranchReady(PlanId, BranchId),
    /// The user wanted to merge this branch, and nothing was merged.
    MergeRefused(PlanId, BranchId),
    /// Nobody but the user can get this branch going again.
    BranchFailed(PlanId, BranchId),
}

impl EventEmitter<ProjectAgentsEvent> for ProjectAgents {}

impl ProjectAgents {
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            state: None,
            being_saved: HashSet::default(),
        }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// `None` until the hub has answered, and while it can't be reached.
    pub fn state(&self) -> Option<&ProjectState> {
        self.state.as_ref()
    }

    pub fn plans(&self) -> &[Plan] {
        self.state().map_or(&[], |state| &state.plans)
    }

    pub fn plan(&self, id: PlanId) -> Option<&Plan> {
        self.plans().iter().find(|plan| plan.id == id)
    }

    pub fn agents(&self) -> &[Agent] {
        self.state().map_or(&[], |state| &state.agents)
    }

    pub fn agent(&self, address: &str) -> Option<&Agent> {
        self.state()?.agent(address)
    }

    /// The files that the agent at `address` and others changed.
    pub fn overlaps_of<'a>(&'a self, address: &'a str) -> impl Iterator<Item = &'a Overlap> {
        self.state
            .iter()
            .flat_map(|state| &state.overlaps)
            .filter(move |overlap| {
                let mut agents = overlap.agents.iter();
                agents.any(|agent| agent.address.as_deref() == Some(address))
            })
    }

    pub fn begin_saving(&mut self, name: &str) {
        self.being_saved.insert(name.to_owned());
    }

    pub fn saving_failed(&mut self, name: &str) {
        self.being_saved.remove(name);
    }

    pub fn set_state(&mut self, state: Option<ProjectState>, cx: &mut Context<Self>) {
        if self.state != state {
            let previous = std::mem::replace(&mut self.state, state);
            self.report_news(previous, cx);
            cx.notify();
        }
    }

    pub(crate) fn apply(&mut self, change: &ProjectChange, cx: &mut Context<Self>) {
        if let Some(state) = &self.state
            && state.project == change.project
        {
            let mut state = state.clone();
            state.apply(change.clone());
            self.set_state(Some(state), cx);
        }
    }

    fn report_news(&mut self, previous: Option<ProjectState>, cx: &mut Context<Self>) {
        // What was there from the start is no news.
        let (Some(previous), Some(current)) = (previous, &self.state) else {
            return;
        };
        for event in news_of_plans(&previous, current) {
            cx.emit(event);
        }
        for agent in &current.agents {
            let before = previous.agent(&agent.address).map(|agent| &agent.status);
            if agent.status.needs_user() && before != Some(&agent.status) {
                cx.emit(ProjectAgentsEvent::AgentNeedsUser(agent.address.clone()));
            }
        }
        let added = current
            .saved
            .iter()
            .filter(|agent| !previous.saved.iter().any(|known| known.name == agent.name))
            .filter(|agent| !self.being_saved.remove(&agent.name))
            .cloned()
            .collect::<Vec<_>>();
        if !added.is_empty() {
            cx.emit(ProjectAgentsEvent::AgentsAdded(added));
        }
        let overlaps = current
            .overlaps
            .iter()
            .filter(|overlap| {
                let mut known = previous.overlaps.iter();
                known
                    .find(|known| known.path == overlap.path)
                    .is_none_or(|known| known.agents.len() < overlap.agents.len())
            })
            .cloned()
            .collect::<Vec<_>>();
        if !overlaps.is_empty() {
            cx.emit(ProjectAgentsEvent::FilesOverlap(overlaps));
        }
    }
}

fn news_of_plans(previous: &ProjectState, current: &ProjectState) -> Vec<ProjectAgentsEvent> {
    let is_ready = |branch: &Branch| matches!(branch.state, BranchState::Ready { .. });
    let is_refused = |branch: &Branch| matches!(branch.merging(), Some(Merging::Refused(_)));
    // Without the agents: one that needs the user is news of its own.
    let has_failed =
        |plan: &Plan, branch: &Branch| branch.standing(plan.id, &[]) == Standing::Failed;
    let mut news = Vec::new();
    for plan in &current.plans {
        let before = previous.plans.iter().find(|before| before.id == plan.id);
        let is_new = before.is_none() && plan.state == PlanState::Proposed;
        let has_new_change =
            plan.change.is_some() && before.is_none_or(|before| before.change != plan.change);
        if is_new || has_new_change {
            news.push(ProjectAgentsEvent::PlanProposed(plan.id));
        }
        for branch in &plan.branches {
            let before = before.and_then(|plan| plan.branch(&branch.id));
            if is_ready(branch) && !before.is_some_and(is_ready) {
                news.push(ProjectAgentsEvent::BranchReady(plan.id, branch.id.clone()));
            }
            if is_refused(branch) && !before.is_some_and(is_refused) {
                news.push(ProjectAgentsEvent::MergeRefused(plan.id, branch.id.clone()));
            }
            if has_failed(plan, branch) && !before.is_some_and(|before| has_failed(plan, before)) {
                news.push(ProjectAgentsEvent::BranchFailed(plan.id, branch.id.clone()));
            }
        }
    }
    news
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use agent_hub_client::{
        AgentChoice, AgentStatus, Base, BranchDraft, Change, Need, Party, PlanChange, Refusal,
        StepDraft, StepId, StepKind, StepState,
    };
    use gpui::{AppContext as _, Entity, TestAppContext};

    use super::*;

    fn saved(name: &str) -> SavedAgent {
        SavedAgent {
            name: name.into(),
            ..SavedAgent::default()
        }
    }

    fn overlap(path: &str, agents: &[&str]) -> Overlap {
        let agents = agents.iter().map(|address| Party {
            address: Some((*address).into()),
            name: (*address).into(),
        });
        Overlap {
            path: path.into(),
            agents: agents.collect(),
        }
    }

    type News = Rc<RefCell<Vec<ProjectAgentsEvent>>>;

    #[gpui::test]
    fn only_news_is_reported(cx: &mut TestAppContext) {
        fn change(
            project: &Entity<ProjectAgents>,
            news: &News,
            project_id: &str,
            change: Change,
            cx: &mut TestAppContext,
        ) -> Vec<ProjectAgentsEvent> {
            let change = ProjectChange {
                project: project_id.to_owned(),
                change,
            };
            project.update(cx, |project, cx| project.apply(&change, cx));
            news.take()
        }

        let project = cx.new(|_| ProjectAgents::new("/app".into()));
        let news = News::default();
        let _subscription = cx.update(|cx| {
            let news = news.clone();
            cx.subscribe(&project, move |_, event: &ProjectAgentsEvent, _| {
                news.borrow_mut().push(event.clone())
            })
        });
        let all_saved = |saved: Vec<SavedAgent>| Change::Saved {
            saved,
            teams: vec![],
            problems: vec![],
        };
        // Nothing is known yet that this could change.
        let early = all_saved(vec![saved("early")]);
        assert_eq!(change(&project, &news, "app", early, cx), []);

        project.update(cx, |project, cx| {
            project.set_state(
                Some(ProjectState {
                    project: "app".into(),
                    saved: vec![saved("reviewer")],
                    overlaps: vec![overlap("a.rs", &["t1", "t2"])],
                    ..ProjectState::default()
                }),
                cx,
            );
            project.begin_saving("mine");
        });
        let all = vec![saved("reviewer"), saved("mine"), saved("worker")];
        assert_eq!(
            change(&project, &news, "other", all_saved(all.clone()), cx),
            [],
            "another project"
        );
        assert_eq!(
            change(&project, &news, "app", all_saved(all), cx),
            [ProjectAgentsEvent::AgentsAdded(vec![saved("worker")])]
        );

        let grown = overlap("a.rs", &["t1", "t2", "t3"]);
        let overlaps = vec![grown.clone(), overlap("b.rs", &["t1", "t3"])];
        assert_eq!(
            change(&project, &news, "app", Change::Overlaps { overlaps }, cx),
            [ProjectAgentsEvent::FilesOverlap(vec![
                grown,
                overlap("b.rs", &["t1", "t3"])
            ])]
        );
        let overlaps = vec![overlap("a.rs", &["t1", "t2"])];
        assert_eq!(
            change(&project, &news, "app", Change::Overlaps { overlaps }, cx),
            []
        );
        project.read_with(cx, |project, _| {
            assert_eq!(project.overlaps_of("t2").count(), 1);
            assert_eq!(project.overlaps_of("t3").count(), 0);
        });
    }

    #[test]
    fn a_plan_makes_news_when_the_user_is_needed() {
        let branch = BranchId("pr-1".into());
        let mut plan = Plan {
            id: PlanId(8),
            project: "app".into(),
            title: "Build".into(),
            by: Party {
                address: None,
                name: "manager".into(),
            },
            proposed_ms: 0,
            state: PlanState::Proposed,
            branches: vec![Branch::new(BranchDraft {
                id: branch.clone(),
                title: "API".into(),
                goal: "An API".into(),
                staffing: None,
                manager: None,
                steps: vec![StepDraft {
                    id: StepId("api".into()),
                    title: "API".into(),
                    task: "Build it".into(),
                    who: AgentChoice::Saved {
                        name: "writer".into(),
                        model: None,
                        effort: None,
                    },
                    kind: StepKind::Read,
                    after: vec![],
                }],
                after: vec![],
                from: Base::Project,
                limit: 3,
            })],
            change: None,
            why_team: String::new(),
            used: Vec::new(),
        };
        let mut known = ProjectState::default();
        let mut news = |plan: &Plan| {
            let current = ProjectState {
                plans: vec![plan.clone()],
                ..ProjectState::default()
            };
            let news = news_of_plans(&known, &current);
            known = current;
            news
        };
        let proposed = [ProjectAgentsEvent::PlanProposed(plan.id)];
        assert_eq!(news(&plan), proposed);
        assert_eq!(news(&plan), []);

        plan.state = PlanState::Running;
        plan.branches[0].state = BranchState::Working;
        assert_eq!(news(&plan), []);
        let failed = StepState::Failed {
            reason: "ended".into(),
        };
        plan.branches[0].steps[0].state = failed;
        let failed = [ProjectAgentsEvent::BranchFailed(plan.id, branch.clone())];
        assert_eq!(news(&plan), failed);
        assert_eq!(news(&plan), []);

        plan.branches[0].steps[0].state = StepState::Done {
            answer: "ok".into(),
        };
        plan.branches[0].state = BranchState::ready("ok");
        let ready = [ProjectAgentsEvent::BranchReady(plan.id, branch.clone())];
        assert_eq!(news(&plan), ready);

        let merging = |merging| BranchState::Ready {
            summary: "ok".into(),
            merging: Some(merging),
        };
        plan.branches[0].state = merging(Merging::Checking);
        assert_eq!(news(&plan), []);
        plan.branches[0].state = merging(Merging::Refused(Refusal {
            reason: "a check failed".into(),
            printed: None,
        }));
        let refused = [ProjectAgentsEvent::MergeRefused(plan.id, branch)];
        assert_eq!(news(&plan), refused);

        plan.change = Some(PlanChange {
            by: plan.by.clone(),
            why: "One more".into(),
            branches: vec![],
            proposed_ms: 1,
        });
        assert_eq!(news(&plan), proposed);
        assert_eq!(news(&plan), []);
    }

    #[gpui::test]
    fn every_new_question_is_news(cx: &mut TestAppContext) {
        let project = cx.new(|_| ProjectAgents::new("/app".into()));
        let news = News::default();
        let _subscription = cx.update(|cx| {
            let news = news.clone();
            cx.subscribe(&project, move |_, event: &ProjectAgentsEvent, _| {
                news.borrow_mut().push(event.clone())
            })
        });
        let mut set = |status| {
            let state = ProjectState {
                agents: vec![Agent {
                    address: "t1".into(),
                    status,
                    ..Agent::default()
                }],
                ..ProjectState::default()
            };
            project.update(cx, |project, cx| project.set_state(Some(state), cx));
            news.take().len()
        };
        let asks = |question: &str| {
            AgentStatus::NeedsUser(Need::Answer {
                question: question.into(),
            })
        };
        assert_eq!(set(AgentStatus::Working), 0);
        assert_eq!(set(asks("Which one?")), 1);
        assert_eq!(set(asks("Which one?")), 0);
        assert_eq!(set(asks("And this?")), 1);
        assert_eq!(set(AgentStatus::Working), 0);
    }
}
