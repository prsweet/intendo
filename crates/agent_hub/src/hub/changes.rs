//! What a client has to be told about a project it watches.

#[cfg(test)]
use agent_hub_client::{OpenPoints, UserPoints, WaitsFor};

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
    if known.writing != state.writing {
        let writing = state.writing.clone();
        changes.push(Change::Writing { writing });
    }
    if known.points != state.points {
        let points = state.points.clone();
        changes.push(Change::Points { points });
    }
    changes
}

#[test]
fn the_window_and_the_next_hub_keep_open_points_and_the_last_fifty_results() {
    let temporary = tempfile::tempdir().unwrap();
    let database = temporary.path().join("hub.db");
    let mut store = Store::open(&database).unwrap();
    let mut core = Core::new(store.load().unwrap());
    let root = temporary.path().join("app");
    let other = temporary.path().join("other");
    let mut window = core.project_state(&root);
    let add = |text: &str| OpenPoints::Add {
        text: text.into(),
        waits_for: WaitsFor::User,
    };
    let close = |id| OpenPoints::Close {
        id,
        result: "Done".into(),
        users_words: None,
    };
    let change = |core: &mut Core, directory: &Path, action, time| {
        let points = core
            .user_points(
                UserPoints {
                    directory: directory.into(),
                    action,
                },
                time,
            )
            .unwrap();
        points[0].id
    };
    let oldest = change(&mut core, &root, add("Oldest question"), 1);
    let open = change(&mut core, &root, add("Keep open"), 2);
    let separate = change(&mut core, &other, add("Separate"), 3);
    change(&mut core, &other, close(separate), 4);
    for time in 5..55 {
        let id = change(&mut core, &root, add("Try again"), time);
        change(&mut core, &root, close(id), time);
    }
    store.persist(&core.take_effects(54)).unwrap();
    let update = |window: &mut ProjectState, state: ProjectState| {
        for change in changes_between(window, &state) {
            window.apply(ProjectChange {
                project: state.project.clone(),
                change,
            });
        }
        assert_eq!(*window, state);
    };
    update(&mut window, core.project_state(&root));
    assert_eq!(window.points.len(), 52);
    let chat = Caller::Assistant {
        name: "June".into(),
        directory: root.clone(),
        chat: None,
    };
    let answered = OpenPoints::Close {
        id: oldest,
        result: "Keep both".into(),
        users_words: Some("I need both.".into()),
    };
    core.open_points(&chat, answered, 55).unwrap();
    store.persist(&core.take_effects(55)).unwrap();
    update(&mut window, core.project_state(&root));
    assert_eq!(window.points.len(), 51);
    assert_eq!(window.points[0].id, oldest);
    assert_eq!(window.points[1].id, open);
    assert_eq!(window.points[2].id.0, 5);
    assert_eq!(window.waiting().len(), 1);
    drop(store);
    let store = Store::open(&database).unwrap();
    let mut core = Core::new(store.load().unwrap());
    assert_eq!(core.project_state(&root).points, window.points);
    assert!(window.points[0].in_words().contains("I need both."));
    assert_eq!(core.project_state(&other).points.len(), 1);
    assert_eq!(change(&mut core, &root, add("New"), 56).0, 54);
}
