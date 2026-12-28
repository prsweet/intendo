//! What needs the user, oldest known wait first.

use std::cmp::Ordering::{self, Greater, Less};

use self::WaitingItem::{Approval, Branch, Change, File, Point};
use crate::{
    Agent, BranchId, FileProblem, OpenPoint, Plan, PlanId, PlanState, PointState, ProjectState,
    Standing, WaitsFor,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waiting<'a> {
    pub since_ms: Option<u64>,
    pub what: WaitingItem<'a>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitingItem<'a> {
    Approval(PlanId),
    Change(PlanId),
    Branch(PlanId, &'a BranchId, BranchWait),
    Agent(&'a Agent),
    Point(&'a OpenPoint),
    File(&'a FileProblem),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchWait {
    Read,
    Merge,
    Refused,
    Failed,
}

impl crate::Branch {
    /// Agents wait in their own right. Without them only a refused merge is NeedsYou.
    pub fn wait_for_user(&self, plan: PlanId) -> Option<BranchWait> {
        match self.standing(plan, &[]) {
            Standing::Ready if self.only_looks() => Some(BranchWait::Read),
            Standing::Ready => Some(BranchWait::Merge),
            Standing::NeedsYou => Some(BranchWait::Refused),
            Standing::Failed => Some(BranchWait::Failed),
            _ => None,
        }
    }
}

impl Plan {
    /// A proposed change leaves the approved branches in force.
    pub fn waiting(&self) -> Vec<Waiting<'_>> {
        let mut waiting = Vec::new();
        self.add_waiting(&mut waiting);
        waiting.sort_by(Waiting::by_age);
        waiting
    }

    fn add_waiting<'a>(&'a self, waiting: &mut Vec<Waiting<'a>>) {
        match self.state {
            PlanState::Proposed => {
                waiting.push(Waiting {
                    since_ms: Some(self.proposed_ms),
                    what: Approval(self.id),
                });
                return;
            }
            PlanState::Running => {}
            PlanState::ChangesWanted { .. } | PlanState::Done | PlanState::Cancelled => return,
        }

        if let Some(change) = &self.change {
            waiting.push(Waiting {
                since_ms: Some(change.proposed_ms),
                what: Change(self.id),
            });
        }
        for branch in &self.branches {
            if let Some(reason) = branch.wait_for_user(self.id) {
                waiting.push(Waiting {
                    since_ms: branch.waiting_since_ms,
                    what: Branch(self.id, &branch.id, reason),
                });
            }
        }
    }
}

impl ProjectState {
    pub fn waiting(&self) -> Vec<Waiting<'_>> {
        let mut waiting = Vec::new();
        for plan in &self.plans {
            plan.add_waiting(&mut waiting);
        }
        let agents = self.agents.iter().filter(|agent| agent.status.needs_user());
        waiting.extend(agents.map(|agent| Waiting {
            since_ms: agent.needs_user_since_ms,
            what: WaitingItem::Agent(agent),
        }));
        waiting.extend(self.problems.iter().map(|problem| Waiting {
            since_ms: None,
            what: File(problem),
        }));
        for point in &self.points {
            if let PointState::Open {
                waits_for: WaitsFor::User,
            } = point.state
            {
                waiting.push(Waiting {
                    since_ms: Some(point.at_ms),
                    what: Point(point),
                });
            }
        }
        waiting.sort_by(Waiting::by_age);
        waiting
    }
}

impl Waiting<'_> {
    /// Undated entries come last. Break ties by the same numbers in every view.
    pub fn by_age(&self, other: &Self) -> Ordering {
        let age = |row: &Self| (row.since_ms.is_none(), row.since_ms);
        age(self)
            .cmp(&age(other))
            .then_with(|| match (self.what, other.what) {
                (Approval(left) | Change(left), Approval(right) | Change(right)) => {
                    left.cmp(&right)
                }
                (Approval(_) | Change(_), _) => Less,
                (_, Approval(_) | Change(_)) => Greater,
                (Branch(left_plan, left, _), Branch(right_plan, right, _)) => left_plan
                    .cmp(&right_plan)
                    .then_with(|| util::paths::natural_sort(&left.0, &right.0)),
                (Branch(..), _) => Less,
                (_, Branch(..)) => Greater,
                (WaitingItem::Agent(left), WaitingItem::Agent(right)) => {
                    (left.address.len(), &left.address).cmp(&(right.address.len(), &right.address))
                }
                (WaitingItem::Agent(_), _) => Less,
                (_, WaitingItem::Agent(_)) => Greater,
                (Point(left), Point(right)) => left.id.cmp(&right.id),
                (Point(_), _) => Less,
                (_, Point(_)) => Greater,
                (File(left), File(right)) => left
                    .path
                    .cmp(&right.path)
                    .then_with(|| left.problem.cmp(&right.problem)),
            })
    }
}
