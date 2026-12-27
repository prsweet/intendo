//! What a client has to be told about a project it watches.

use super::*;

pub(super) fn changes_between(known: &ProjectState, state: &ProjectState) -> Vec<Change> {
    let mut changes = Vec::new();
    if known.connected != state.connected {
        let connected = state.connected;
        changes.push(Change::Connected { connected });
    }
    if known.agents != state.agents {
        let agents = state.agents.clone();
        changes.push(Change::Agents { agents });
    }
    if known.clis != state.clis {
        let clis: Vec<InstalledCli> = state.clis.clone();
        changes.push(Change::Clis { clis });
    }
    if (&known.saved, &known.teams, &known.problems)
        != (&state.saved, &state.teams, &state.problems)
    {
        changes.push(Change::Saved {
            saved: state.saved.clone(),
            teams: state.teams.clone(),
            problems: state.problems.clone(),
        });
    }
    if known.try_outs != state.try_outs {
        let try_outs = state.try_outs.clone();
        changes.push(Change::TryOuts { try_outs });
    }
    if known.overlaps != state.overlaps {
        let overlaps = state.overlaps.clone();
        changes.push(Change::Overlaps { overlaps });
    }
    if known.run != state.run {
        let run = state.run.clone();
        changes.push(Change::Run { run });
    }
    if known.rules != state.rules {
        let rules = state.rules.clone();
        changes.push(Change::Rules { rules });
    }
    if known.typical != state.typical {
        let typical = state.typical.clone();
        changes.push(Change::Typical { typical });
    }
    for plan in &state.plans {
        let before = known
            .plans
            .binary_search_by_key(&plan.id, |known| known.id)
            .ok()
            .and_then(|index| known.plans.get(index));
        if before != Some(plan) {
            changes.push(Change::Plan { plan: plan.clone() });
        }
    }
    for request in &state.requests {
        let before = known
            .requests
            .binary_search_by_key(&request.id, |known| known.id)
            .ok()
            .and_then(|index| known.requests.get(index));
        if before != Some(request) {
            let request = request.clone();
            changes.push(Change::Request { request });
        }
    }
    for message in &state.chat {
        let before = known
            .chat
            .binary_search_by_key(&message.id, |known| known.id)
            .ok()
            .and_then(|index| known.chat.get(index));
        if before != Some(message) {
            let message = message.clone();
            changes.push(Change::Chat { message });
        }
    }
    changes
}
