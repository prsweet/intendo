//! What the hub keeps for an agent, for when it asks for its work. A conversation can be
//! shortened, cleared or exchanged for an older one: the task, what came after it and
//! what the user decided must not depend on it, nor on how a CLI sums it up.

use std::path::PathBuf;

use agent_hub_client::{Branch, BranchState, PlanState, Role, Seat, StepState};
use anyhow::{Context as _, Result};

use super::delivery::Message;
use super::news::{known_in, what_intendo_did};
use super::records::{SavedPlan, plan_of};
use super::seats::session_of;
use super::{Caller, Core, Ticket, directory};

/// Where the memory of a saved agent is, and with which start it was read.
pub struct Memories {
    /// The top folder of the project.
    pub root: PathBuf,
    /// What the agent is saved as.
    pub name: String,
    pub role: Role,
    /// `None` if this hub did not start it.
    pub start: Option<Ticket>,
}

impl Core {
    pub fn recall(&self, caller: &Caller, now_ms: u64) -> Result<Vec<String>> {
        let mut parts = Vec::new();
        let Caller::Agent(address) = caller else {
            return Ok(parts);
        };
        parts.extend(self.standing_in_team(address));
        parts.extend(self.team_of(address));
        parts.extend(self.standing_elsewhere(address));
        if let Some(seat) = self.seat_of(address)
            && let Some(saved) = plan_of(&seat).and_then(|plan| self.plans.get(&plan))
        {
            parts.extend(known_in(self, saved, &seat));
            parts.extend(standing_of(saved, &seat));
        }
        let led = self.plans.values().filter(|saved| {
            saved.plan.by.address.as_ref() == Some(address)
                && !matches!(saved.plan.state, PlanState::Done | PlanState::Cancelled)
        });
        let (tried, led) = led.partition::<Vec<_>, _>(|saved| saved.is_try_out);
        let led = led.iter().map(|saved| &saved.plan);
        let led = led.map(|plan| format!("plan {}, \"{}\"", plan.id, plan.title));
        let led = led.collect::<Vec<_>>();
        if !led.is_empty() {
            let action = if self.adopted_manager(caller) {
                "now lead"
            } else {
                "proposed"
            };
            parts.push(format!(
                "You {action} {}. Call `check_plan` to see how far it is and what is next.",
                led.join(", and ")
            ));
        }
        parts.extend(tried.iter().map(|saved| {
            format!(
                "It is being tried out for you whether this is so:\n{}\nThe answer comes to you \
                 as a message.",
                saved.plan.title
            )
        }));
        parts.extend(self.last_said(address));
        let request = self.terminals.get(address).and_then(|it| it.current);
        match request {
            Some(id) => parts.extend(self.text_of(address, &Message::Task(id))),
            None => parts.extend(self.files_to_leave_alone(address)),
        }
        parts.extend(self.asked_of(address));
        parts.extend(self.asked_by(address, now_ms));
        parts.extend(self.unconfirmed_answers(address));
        if self.seat_of(address) == Some(Seat::ProjectManager)
            && let Some(project) = self
                .terminals
                .get(address)
                .and_then(|it| it.project.as_deref())
        {
            parts.extend(self.points_to_recall(project));
        }
        Ok(parts)
    }

    /// `None` for whoever is not a saved agent: nothing is kept for them.
    pub fn memories(&mut self, caller: &Caller) -> Result<Option<Memories>> {
        let (directory, project) = self.place_of(caller, None)?;
        let Caller::Agent(address) = caller else {
            return Ok(None);
        };
        let terminal = self.terminals.get(address);
        let terminal = terminal.with_context(|| format!("{address} is not there any more"))?;
        let Some(name) = terminal.record.labels.get(directory::SAVED_AS_LABEL) else {
            return Ok(None);
        };
        let (name, start) = (name.clone(), session_of(terminal));
        let root = match self.plan_of_seat(address) {
            Some((plan, _)) => self.plans.get(&plan).map(|saved| saved.root.clone()),
            None => Some(project.root().to_owned()),
        };
        Ok(Some(Memories {
            root: root.unwrap_or(directory),
            name,
            role: self.role_of(address).context("the agent has no role")?,
            start,
        }))
    }
}

/// How far it is, unless that is clear from what it was told.
fn standing_of(saved: &SavedPlan, seat: &Seat) -> Option<String> {
    match seat {
        Seat::ProjectManager => None,
        Seat::BranchManager { branch, .. } => {
            let next = "Call `check_branch` to see how far every step is and what is next. Go by \
                        that where it differs from the above.";
            let is_ready = matches!(saved.plan.branch(branch)?.state, BranchState::Ready { .. });
            let done = saved.record(branch).filter(|_| is_ready);
            let done = done.and_then(|record| what_intendo_did(saved, record));
            Some(done.map_or_else(|| next.to_owned(), |done| format!("{done}\n\n{next}")))
        }
        Seat::Employee { branch, step, .. } => {
            let (step, _) = saved.step(branch, step)?;
            (step.state != StepState::Working).then(|| {
                "You have handed in your work. You get a message if something has to be changed."
                    .to_owned()
            })
        }
    }
}

/// The notes of a branch.
pub(super) fn notes_of(branch: &Branch) -> Option<String> {
    let notes = branch.notes.iter().map(|note| format!("- {note}"));
    let notes = notes.collect::<Vec<_>>();
    (!notes.is_empty()).then(|| {
        format!(
            "What holds on this branch, and is kept there. If two of these differ, the later one \
             counts:\n{}",
            notes.join("\n")
        )
    })
}
