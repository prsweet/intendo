use std::collections::BTreeMap;

use agent_hub_client::{
    AgentChoice, BranchDraft, BranchId, ChosenAgent, Decision, NewAgent, StepId,
};

use crate::tree::Place;

/// What the user decided differently than it was proposed. A choice holds for as
/// long as the proposal at that place is the same, so it survives updates and also a
/// new version of the plan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Edits {
    agents: BTreeMap<Place, Edit<AgentChoice>>,
    limits: BTreeMap<BranchId, Edit<u32>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Edit<T> {
    proposed: T,
    chosen: T,
}

impl<T: PartialEq> Edit<T> {
    fn if_still<'a>(edit: Option<&'a Self>, proposed: &T) -> Option<&'a T> {
        edit.filter(|edit| edit.proposed == *proposed && edit.chosen != edit.proposed)
            .map(|edit| &edit.chosen)
    }
}

impl Edits {
    pub(crate) fn agent<'a>(&'a self, place: &Place, proposed: &'a AgentChoice) -> &'a AgentChoice {
        Edit::if_still(self.agents.get(place), proposed).unwrap_or(proposed)
    }

    pub(crate) fn limit(&self, branch: &BranchId, proposed: u32) -> u32 {
        *Edit::if_still(self.limits.get(branch), &proposed).unwrap_or(&proposed)
    }

    /// A new agent is the same one wherever it is in the plan, so what it is changes in
    /// all of these places. Its model and effort belong to the place.
    pub(crate) fn choose_agent(
        &mut self,
        place: &Place,
        chosen: AgentChoice,
        branches: &[BranchDraft],
    ) {
        for (other, proposed) in agents(branches) {
            let chosen = match (self.agent(&other, proposed), &chosen) {
                _ if other == *place => chosen.clone(),
                (AgentChoice::New(before), AgentChoice::New(after))
                    if before.name == after.name =>
                {
                    let mut changed = after.clone();
                    // Another program has other models.
                    if before.cli == after.cli {
                        changed.model = before.model.clone();
                        changed.effort = before.effort.clone();
                    }
                    AgentChoice::New(changed)
                }
                _ => continue,
            };
            let proposed = proposed.clone();
            self.agents.insert(other, Edit { proposed, chosen });
        }
    }

    pub(crate) fn choose_limit(&mut self, branch: BranchId, proposed: u32, chosen: u32) {
        self.limits.insert(branch, Edit { proposed, chosen });
    }

    /// The branches with everything that the user chose.
    pub(crate) fn applied(&self, branches: &[BranchDraft]) -> Vec<BranchDraft> {
        let mut branches = branches.to_vec();
        for branch in &mut branches {
            let place = |step: Option<StepId>| Place {
                branch: branch.id.clone(),
                step,
            };
            if let Some(manager) = &mut branch.manager {
                *manager = self.agent(&place(None), manager).clone();
            }
            for step in &mut branch.steps {
                step.who = self.agent(&place(Some(step.id.clone())), &step.who).clone();
            }
            branch.limit = self.limit(&branch.id, branch.limit);
        }
        branches
    }

    /// The new agents of the plan as they are now, each once.
    pub(crate) fn new_agents(&self, branches: &[BranchDraft]) -> Vec<NewAgent> {
        let mut found: Vec<NewAgent> = Vec::new();
        let chosen = agents(branches).map(|(place, proposed)| self.agent(&place, proposed));
        // What was proposed stays, to go back to.
        let proposed = agents(branches).map(|(_, proposed)| proposed);
        for choice in chosen.chain(proposed) {
            if let AgentChoice::New(agent) = choice
                && !found.iter().any(|known| known.name == agent.name)
            {
                found.push(agent.clone());
            }
        }
        found
    }

    pub(crate) fn count(&self, branches: &[BranchDraft]) -> usize {
        let Decision::Approve { choices, limits } = self.approval(branches) else {
            return 0;
        };
        choices.len() + limits.len()
    }

    pub(crate) fn approval(&self, branches: &[BranchDraft]) -> Decision {
        let choices = agents(branches).filter_map(|(place, proposed)| {
            let who = Edit::if_still(self.agents.get(&place), proposed)?.clone();
            Some(ChosenAgent {
                branch: place.branch,
                step: place.step,
                who,
            })
        });
        let limits = branches.iter().filter_map(|branch| {
            let limit = Edit::if_still(self.limits.get(&branch.id), &branch.limit)?;
            Some((branch.id.clone(), *limit))
        });
        Decision::Approve {
            choices: choices.collect(),
            limits: limits.collect(),
        }
    }
}

fn agents(branches: &[BranchDraft]) -> impl Iterator<Item = (Place, &AgentChoice)> {
    branches.iter().flat_map(|branch| {
        let manager = branch.manager.iter().map(|manager| (None, manager));
        let steps = branch
            .steps
            .iter()
            .map(|step| (Some(step.id.clone()), &step.who));
        manager.chain(steps).map(|(step, who)| {
            let place = Place {
                branch: branch.id.clone(),
                step,
            };
            (place, who)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::{branch, new_agent, saved, writes};

    fn place(branch: &str, step: &str) -> Place {
        Place {
            branch: BranchId(branch.into()),
            step: Some(StepId(step.into())),
        }
    }

    fn approved(edits: &Edits, branches: &[BranchDraft]) -> (Vec<(String, AgentChoice)>, usize) {
        let Decision::Approve { choices, limits } = edits.approval(branches) else {
            panic!("an approval");
        };
        let choices = choices.into_iter().map(|choice| {
            let step = choice.step.map_or(String::new(), |step| step.0);
            (format!("{}/{step}", choice.branch), choice.who)
        });
        (choices.collect(), limits.len())
    }

    #[test]
    fn only_what_differs_is_said_when_approving() {
        let branches = [branch("api", vec![writes("add"), writes("test")])];
        let mut edits = Edits::default();
        assert_eq!(approved(&edits, &branches), (vec![], 0));

        edits.choose_agent(&place("api", "add"), saved("expert"), &branches);
        edits.choose_agent(&place("api", "test"), saved("expert"), &branches);
        edits.choose_agent(&place("api", "test"), saved("writer"), &branches);
        edits.choose_limit(branches[0].id.clone(), branches[0].limit, 5);
        let expected = vec![("api/add".to_owned(), saved("expert"))];
        assert_eq!(approved(&edits, &branches), (expected, 1));
        assert_eq!(edits.count(&branches), 2);
        let applied = edits.applied(&branches);
        assert_eq!(applied[0].steps[0].who, saved("expert"));
        assert_eq!(
            (applied[0].limit, &applied[0].steps[1]),
            (5, &branches[0].steps[1])
        );
    }

    #[test]
    fn a_choice_ends_when_something_else_is_proposed_there() {
        let mut branches = [branch("api", vec![writes("add"), writes("test")])];
        let mut edits = Edits::default();
        edits.choose_agent(&place("api", "add"), saved("expert"), &branches);
        edits.choose_agent(&place("api", "test"), saved("expert"), &branches);

        branches[0].steps[0].who = saved("reviewer");
        branches[0].steps[1].task = "Said in other words".into();
        let expected = vec![("api/test".to_owned(), saved("expert"))];
        assert_eq!(approved(&edits, &branches), (expected, 0));
    }

    #[test]
    fn a_new_agent_changes_wherever_it_is_and_its_model_in_one_place() {
        let mut steps = vec![writes("add"), writes("test"), writes("docs")];
        steps[0].who = AgentChoice::New(new_agent("api-expert"));
        steps[1].who = AgentChoice::New(new_agent("api-expert"));
        let branches = [branch("api", steps)];
        let stronger = NewAgent {
            model: Some("opus".into()),
            ..new_agent("api-expert")
        };
        let mut edits = Edits::default();
        let chosen = AgentChoice::New(stronger.clone());
        edits.choose_agent(&place("api", "add"), chosen.clone(), &branches);
        let expected = vec![("api/add".to_owned(), chosen)];
        assert_eq!(approved(&edits, &branches), (expected, 0));
        assert_eq!(edits.new_agents(&branches), std::slice::from_ref(&stronger));

        let careful = |agent: NewAgent| {
            AgentChoice::New(NewAgent {
                instructions: "Be careful".into(),
                ..agent
            })
        };
        edits.choose_agent(&place("api", "add"), careful(stronger.clone()), &branches);
        let expected = vec![
            ("api/add".to_owned(), careful(stronger)),
            ("api/test".to_owned(), careful(new_agent("api-expert"))),
        ];
        assert_eq!(approved(&edits, &branches), (expected, 0));
    }
}
