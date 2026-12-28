//! Who sits where in the tree, and what they may do because of it.

use std::collections::BTreeMap;

use agent_hub_client::{Audience, Callers, Party, PlanId, Role, Seat, Tool};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use super::records::{SavedPlan, plan_of};
use super::terminals::{End, Terminal};
use super::{Caller, Core, Effect, Ticket, directory};

/// The seat of an agent, as JSON.
pub(super) const SEAT_LABEL: &str = "intendo.seat";
/// Which hub gave it that seat. Another one can run on the same Herdr.
pub(super) const HUB_LABEL: &str = "intendo.hub";
/// The model that was chosen for it, as its seat can be given to somebody else.
pub(super) const MODEL_LABEL: &str = "intendo.model";
/// Which folder holds the files that it was started with.
pub(super) const SESSION_LABEL: &str = "intendo.session";

/// What a hub remembers besides plans and requests.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(Default))]
pub struct SavedHub {
    /// No other hub has the same one.
    pub id: String,
    /// The address of the project manager of each project.
    pub managers: BTreeMap<String, String>,
    /// The chats of the user's own that lead a project or have led one, with when their terminal
    /// was made, as an address can be used again.
    #[serde(default)]
    pub(super) adopted: BTreeMap<String, u64>,
    #[serde(default)]
    pub(super) chats: BTreeMap<String, super::chats::Link>,
    /// What the user did in each project that its manager has not heard of.
    #[serde(default)]
    pub unheard: BTreeMap<String, Vec<String>>,
}

impl SavedHub {
    pub fn new(id: String) -> Self {
        Self {
            id,
            managers: BTreeMap::new(),
            adopted: BTreeMap::new(),
            chats: BTreeMap::new(),
            unheard: BTreeMap::new(),
        }
    }

    /// Earlier versions linked only chats that lead, and kept the time with those.
    pub(super) fn date_links(&mut self) {
        for (address, link) in &mut self.chats {
            if link.created_ms == 0
                && let Some(created_ms) = self.adopted.get(address)
            {
                link.created_ms = *created_ms;
            }
        }
    }
}

impl Core {
    pub(super) fn seat_labels(&self, seat: &Seat) -> BTreeMap<String, String> {
        match serde_json::to_string(seat) {
            Ok(seat) => BTreeMap::from([
                (SEAT_LABEL.into(), seat),
                (HUB_LABEL.into(), self.hub.id.clone()),
            ]),
            Err(error) => {
                log::error!("writing down a seat: {error}");
                BTreeMap::new()
            }
        }
    }

    /// Where an agent sits. What its labels say is not enough, as anybody can write
    /// those: what is saved has to say so too.
    pub(super) fn seat_of(&self, address: &str) -> Option<Seat> {
        let terminal = self.terminals.get(address)?;
        if self.was_adopted(address) {
            let manager = self.hub.managers.get(terminal.project.as_ref()?)?;
            return (manager == address).then_some(Seat::ProjectManager);
        }
        let seat = self.labelled_seat(terminal)?;
        let sits_there = match plan_of(&seat) {
            Some(plan) => self.plans.get(&plan)?.address_in(&seat) == Some(address),
            None => self.hub.managers.values().any(|manager| manager == address),
        };
        sits_there.then_some(seat)
    }

    /// The seat that this hub started it for.
    pub(super) fn labelled_seat(&self, terminal: &Terminal) -> Option<Seat> {
        let labels = &terminal.record.labels;
        if labels.get(HUB_LABEL) != Some(&self.hub.id) {
            return None;
        }
        serde_json::from_str(labels.get(SEAT_LABEL)?).ok()
    }

    /// What it was started for. `None` for an agent of the user's own that is not a
    /// saved one.
    pub(super) fn role_of(&self, address: &str) -> Option<Role> {
        match self.seat_of(address) {
            Some(seat) => match &seat {
                Seat::ProjectManager => Some(Role::ProjectManager),
                Seat::BranchManager { .. } => Some(Role::BranchManager),
                Seat::Employee { plan, branch, step } => {
                    let saved = self.plans.get(plan)?;
                    let (step, _) = saved.step(branch, step)?;
                    Some(saved.role_of(step))
                }
            },
            None => {
                let labels = &self.terminals.get(address)?.record.labels;
                labels
                    .contains_key(directory::SAVED_AS_LABEL)
                    .then_some(Role::Solo)
            }
        }
    }

    /// Whether it is the caller's place to make such a call at all. What it may be about is
    /// for the call itself.
    pub(crate) fn may_call(&self, caller: &Caller, callers: Callers) -> Result<()> {
        match callers {
            Callers::Anybody => Ok(()),
            Callers::User if *caller == Caller::Editor => Ok(()),
            Callers::User => bail!("only the user can do that"),
            Callers::Has(tool) => self.allow(caller, tool),
        }
    }

    /// The user may do everything that is not an agent's own.
    fn allow(&self, caller: &Caller, tool: Tool) -> Result<()> {
        let role = match caller {
            Caller::Editor => return Ok(()),
            Caller::Agent(address) => self.role_of(address),
            Caller::Assistant { .. } => None,
        };
        let audience = match self.adopted_manager(caller) {
            true => Audience::Leading,
            false => role.into(),
        };
        if tool.is_taken_from(audience) {
            return Ok(());
        }
        let who = match role {
            Some(Role::ProjectManager) => "a project manager",
            Some(Role::BranchManager) => "a branch manager",
            Some(Role::Writer | Role::Reviewer | Role::Tester | Role::Reader) => "an employee",
            Some(Role::Runner) => "a runner",
            Some(Role::Solo) | None => "an agent outside of a plan",
        };
        let allowed = audience.tools().map(|tool| format!("`{}`", tool.name()));
        bail!(
            "`{}` is not for {who}, which is what you are. You can use {}",
            tool.name(),
            allowed.collect::<Vec<_>>().join(", ")
        )
    }

    /// Whether somebody is on the way to this seat.
    pub(super) fn is_starting(&self, seat: &Seat) -> bool {
        self.starting
            .values()
            .any(|starting| starting.is_wanted && starting.seat.as_ref() == Some(seat))
    }

    /// Whoever is on the way to this seat is not wanted there any more.
    pub(super) fn call_off(&mut self, seat: &Seat) {
        for starting in self.starting.values_mut() {
            if starting.seat.as_ref() == Some(seat) {
                starting.is_wanted = false;
            }
        }
    }

    /// Puts an agent that has just been started where it belongs.
    pub(super) fn take_seat(&mut self, project: &str, seat: Seat, party: Party, resumed: bool) {
        let Some(plan) = plan_of(&seat) else {
            return self.become_project_manager(project, party);
        };
        self.change_plan_of(plan, |_, saved| {
            if let Seat::Employee { branch, step, .. } = &seat
                && let Some((_, record)) = saved.step_mut(branch, step)
                && let Some(correction) = &mut record.correction
            {
                correction.began_anew = !resumed;
            }
            saved.seat(&seat, Some(party));
        });
    }

    fn become_project_manager(&mut self, project: &str, party: Party) {
        let Some(address) = party.address.clone() else {
            return;
        };
        if self.hub.managers.get(project) == Some(&address) {
            // A service reconnected to the same chat. No plan changed hands.
            self.effects.push(Effect::SaveHub(self.hub.clone()));
            return;
        }
        let former = self.hub.managers.insert(project.to_owned(), address);
        self.effects.push(Effect::SaveHub(self.hub.clone()));
        let plans = self
            .plans
            .iter()
            .filter(|(_, saved)| {
                saved.plan.project == project && former.is_some() && saved.plan.by.address == former
            })
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for plan in plans {
            self.change_plan_of(plan, |_, saved| {
                let former = std::mem::replace(&mut saved.plan.by, party.clone());
                saved.first_by.get_or_insert(former);
                saved.ask_again_above();
            });
        }
    }

    /// Whoever sat in the seats of this agent is gone.
    pub(super) fn leave_seat(&mut self, address: &str, end: End) {
        let seats = self
            .plans
            .iter()
            .flat_map(|(id, saved)| {
                let branches = saved.plan.branches.iter();
                branches
                    .flat_map(|branch| saved.taken_seats(&branch.id))
                    .filter(|seat| saved.address_in(seat) == Some(address))
                    .map(|seat| (*id, seat))
            })
            .collect::<Vec<_>>();
        for (plan, seat) in seats {
            self.change_plan_of(plan, |_, saved| saved.has_left(&seat, end));
        }
    }

    /// Empties the seats of those who ended while this hub did not look. `ends`: how,
    /// as far as Herdr remembers.
    pub(super) fn empty_seats(&mut self, ends: &BTreeMap<&str, End>) {
        let seated = self.plans.values().flat_map(|saved| {
            let branches = saved.plan.branches.iter();
            let seats = branches.flat_map(|branch| saved.taken_seats(&branch.id));
            seats.filter_map(|seat| Some(saved.address_in(&seat)?.to_owned()))
        });
        let gone = seated
            .filter(|address| self.seat_of(address).is_none())
            .collect::<Vec<_>>();
        for address in gone {
            let end = ends.get(address.as_str()).copied();
            self.leave_seat(&address, end.unwrap_or(End::Finished));
        }
        let count = |hub: &SavedHub| hub.managers.len() + hub.adopted.len() + hub.chats.len();
        let before = count(&self.hub);
        let terminals = &self.terminals;
        let is_there = |address: &String, created_ms: u64| {
            let terminal = terminals.get(address);
            terminal.is_some_and(|terminal| terminal.record.created_ms == created_ms)
        };
        self.hub
            .adopted
            .retain(|address, created_ms| is_there(address, *created_ms));
        self.hub
            .chats
            .retain(|address, link| is_there(address, link.created_ms));
        self.hub
            .managers
            .retain(|_, address| terminals.contains_key(address));
        if count(&self.hub) != before {
            self.effects.push(Effect::SaveHub(self.hub.clone()));
        }
    }

    /// Ends the agents of this hub that have lost their seats, however that came.
    pub(super) fn end_the_unseated(&mut self) {
        let unseated = self
            .terminals
            .iter()
            .filter(|(address, terminal)| {
                !terminal.is_ending
                    && self.labelled_seat(terminal).is_some()
                    && self.seat_of(address).is_none()
                    && !self.is_on_its_way(terminal)
            })
            .map(|(address, _)| address.clone())
            .collect::<Vec<_>>();
        for address in unseated {
            if self.end_terminal(&address)
                && let Some(terminal) = self.terminals.get_mut(&address)
            {
                terminal.is_ending = true;
            }
        }
    }

    pub(super) fn was_adopted(&self, address: &str) -> bool {
        self.terminals.get(address).is_some_and(|terminal| {
            self.hub.adopted.get(address) == Some(&terminal.record.created_ms)
        })
    }

    pub(crate) fn adopted_manager(&self, caller: &Caller) -> bool {
        matches!(caller, Caller::Agent(address) if self.was_adopted(address) && self.seat_of(address) == Some(Seat::ProjectManager))
    }

    /// Whatever Intendo ends by itself or for an agent goes through here. A chat that the user
    /// brought along is theirs, whoever leads now. Says whether it is ended.
    pub(super) fn end_terminal(&mut self, address: &str) -> bool {
        if self.was_adopted(address) {
            return false;
        }
        self.effects.push(Effect::End(address.to_owned()));
        true
    }

    /// Whether Herdr shows it already, but has not said yet that it is started.
    fn is_on_its_way(&self, terminal: &Terminal) -> bool {
        session_of(terminal).is_some_and(|ticket| {
            let starting = self.starting.get(&ticket);
            starting.is_some_and(|starting| starting.is_wanted)
        })
    }

    /// Whether somebody is still there who had a seat in this branch.
    pub(super) fn is_somebody_leaving(
        &self,
        saved: &SavedPlan,
        branch: &agent_hub_client::BranchId,
    ) -> bool {
        let plan = saved.plan.id;
        self.is_anybody_leaving(saved, |seat| seat.is_in(plan, branch))
    }

    /// Whether somebody is still there who had such a seat.
    pub(super) fn is_anybody_leaving(
        &self,
        saved: &SavedPlan,
        is_such: impl Fn(&Seat) -> bool,
    ) -> bool {
        let is_unwanted = self
            .starting
            .values()
            .any(|starting| !starting.is_wanted && starting.seat.as_ref().is_some_and(&is_such));
        is_unwanted
            || self.terminals.iter().any(|(address, terminal)| {
                self.labelled_seat(terminal)
                    .is_some_and(|seat| is_such(&seat) && saved.address_in(&seat) != Some(address))
            })
    }

    /// Has the folders removed that no agent needs any more.
    pub(super) fn clear_sessions(&mut self) {
        let running = self.terminals.values().filter_map(session_of);
        let in_use = running.chain(self.starting.keys().copied()).collect();
        self.effects.push(Effect::ClearSessions { in_use });
    }

    /// Whether the one who has to answer this seat runs. If not, the user answers.
    pub(super) fn manager_of(&self, saved: &SavedPlan, seat: &Seat) -> Option<Party> {
        let address = match seat {
            Seat::ProjectManager => return None,
            Seat::BranchManager { .. } => saved.plan.by.address.as_deref()?,
            Seat::Employee { branch, .. } => saved.address_in(&saved.manager_seat(branch))?,
        };
        let terminal = self.terminals.get(address)?;
        terminal.is_agent().then(|| terminal.party())
    }

    pub(super) fn plan_of_seat(&self, address: &str) -> Option<(PlanId, Seat)> {
        let seat = self.seat_of(address)?;
        Some((plan_of(&seat)?, seat))
    }
}

/// The folder with the files of its start. A label is no path: only a number can name
/// one.
pub(super) fn session_of(terminal: &Terminal) -> Option<Ticket> {
    let label = terminal.record.labels.get(SESSION_LABEL)?;
    label.parse().ok().map(Ticket)
}
