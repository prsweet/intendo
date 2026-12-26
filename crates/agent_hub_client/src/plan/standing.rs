//! How a branch or a step stands, for whoever shows it.

use crate::{Agent, AgentStatus};

use super::*;

/// How a branch or a step stands, the most urgent first. The sidebar, the chart
/// and the board all show this, so that they never disagree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Standing {
    NeedsYou,
    Failed,
    /// Only a branch: done, and not merged.
    Ready,
    InReview,
    Checking,
    Working,
    Waiting,
    /// Only a step: a review or a test that is done and found what has to change.
    Found,
    /// A step that is done, or a branch that is merged.
    Done,
    /// Only a branch.
    Dropped,
}

impl Step {
    pub fn standing(&self, agents: &[Agent]) -> Standing {
        let address = self.agent.as_ref().and_then(|party| party.address.as_ref());
        let agent = agents.iter().find(|agent| Some(&agent.address) == address);
        let status = agent.map(|agent| &agent.status);
        let needs_you = status.is_some_and(AgentStatus::needs_user);
        match &self.state {
            StepState::Done { .. } if self.state.found().is_some() => Standing::Found,
            StepState::Done { .. } => Standing::Done,
            StepState::Failed { .. } => Standing::Failed,
            _ if needs_you => Standing::NeedsYou,
            StepState::InReview { .. } => Standing::InReview,
            StepState::Checking => Standing::Checking,
            StepState::Working if status == Some(&AgentStatus::AtLimit) => Standing::Waiting,
            StepState::Working => Standing::Working,
            StepState::Waiting => Standing::Waiting,
        }
    }
}

impl Branch {
    /// `agents`: those of the project.
    pub fn standing(&self, plan: PlanId, agents: &[Agent]) -> Standing {
        match &self.state {
            BranchState::Merged { .. } | BranchState::Finished { .. } => return Standing::Done,
            BranchState::Dropped => return Standing::Dropped,
            _ => {}
        }
        let here = agents.iter().filter(|agent| {
            let seat = agent.seat.as_ref();
            seat.is_some_and(|seat| seat.is_in(plan, &self.id))
        });
        let here = here.map(|agent| &agent.status).collect::<Vec<_>>();
        let needs_you = here.iter().any(|status| status.needs_user());
        // And nobody else gets on with it meanwhile.
        let is_at_limit = here.contains(&&AgentStatus::AtLimit)
            && !here.contains(&&AgentStatus::Working)
            && !self.steps.iter().any(|it| it.state == StepState::Checking);
        match &self.state {
            _ if needs_you => Standing::NeedsYou,
            BranchState::Failed { .. } => Standing::Failed,
            BranchState::Ready { merging, .. } => match merging {
                Some(Merging::Refused(_)) => Standing::NeedsYou,
                Some(Merging::Checking | Merging::Joining { .. }) => Standing::Checking,
                None => Standing::Ready,
            },
            BranchState::Waiting => Standing::Waiting,
            // If somebody leads the branch, a failed step is theirs to deal with.
            _ if self.manager.is_none()
                && self
                    .steps
                    .iter()
                    .any(|step| matches!(step.state, StepState::Failed { .. })) =>
            {
                Standing::Failed
            }
            _ if is_at_limit => Standing::Waiting,
            _ => Standing::Working,
        }
    }
}
