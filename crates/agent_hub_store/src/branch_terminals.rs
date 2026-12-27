//! The terminals that the user opened in the folder of a branch, to try what it does.
//! Herdr keeps them, and their labels say where they belong, so every window knows
//! them, also after it was closed.

use std::collections::BTreeMap;

use agent_hub_client::{BranchId, PlanId};
use anyhow::Result;
use gpui::{App, Task};
use hc_terminal::{HcTerminals, TerminalRecord};

const BRANCH_LABEL: &str = "intendo.branch";
const RUN_LABEL: &str = "intendo.run";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchTerminal {
    pub address: String,
    /// What the editor knows it by: see [`HcTerminals::record`].
    pub key: String,
    /// The command it was opened with. It may have ended, but its shell is there.
    pub runs: Option<String>,
}

impl BranchTerminal {
    fn of(record: &TerminalRecord) -> Option<Self> {
        Some(Self {
            address: record.address.clone(),
            key: HcTerminals::key_of(record)?.to_owned(),
            runs: runs(record),
        })
    }
}

/// The oldest first.
pub fn branch_terminals(plan: PlanId, branch: &BranchId, cx: &App) -> Vec<BranchTerminal> {
    let Some(terminals) = HcTerminals::try_global(cx) else {
        return Vec::new();
    };
    let wanted = place(plan, branch);
    let mut found = terminals
        .read(cx)
        .records()
        .filter(|record| record.labels.get(BRANCH_LABEL) == Some(&wanted))
        .filter_map(|record| Some((record.created_ms, BranchTerminal::of(record)?)))
        .collect::<Vec<_>>();
    found.sort_by(|(one, first), (other, second)| {
        (one, &first.address).cmp(&(other, &second.address))
    });
    found.into_iter().map(|(_, terminal)| terminal).collect()
}

/// In which branch the user opened this terminal, if in any.
pub fn branch_of_terminal(record: &TerminalRecord) -> Option<(PlanId, BranchId)> {
    let (plan, branch) = record.labels.get(BRANCH_LABEL)?.split_once('/')?;
    Some((PlanId(plan.parse().ok()?), BranchId(branch.to_owned())))
}

/// The command that a terminal of a branch was opened with.
pub fn runs(record: &TerminalRecord) -> Option<String> {
    record.labels.get(RUN_LABEL).cloned()
}

/// What a new terminal has to be labelled with to be one of a branch.
pub fn branch_terminal_labels(
    plan: PlanId,
    branch: &BranchId,
    runs: Option<String>,
) -> BTreeMap<String, String> {
    let runs = runs.map(|command| (RUN_LABEL.to_owned(), command));
    [(BRANCH_LABEL.to_owned(), place(plan, branch))]
        .into_iter()
        .chain(runs)
        .collect()
}

/// Ends what runs in them, so that the folder is not in use any more afterwards.
pub fn end_terminals(terminals: Vec<BranchTerminal>, cx: &App) -> Task<Result<()>> {
    let ended = terminals
        .into_iter()
        .map(|terminal| hc_terminal::ended(terminal.key, cx))
        .collect::<Vec<_>>();
    cx.spawn(async move |_| {
        for ended in ended {
            ended.await?;
        }
        Ok(())
    })
}

fn place(plan: PlanId, branch: &BranchId) -> String {
    format!("{plan}/{branch}")
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn a_terminal_is_found_by_its_branch(cx: &mut TestAppContext) {
        cx.update(|cx| {
            hc_terminal::init_with_socket(None, cx);
            let terminals = HcTerminals::try_global(cx).unwrap();
            let api = BranchId("api".into());
            let mut open = |address: &str, created_ms, runs: Option<&str>| {
                let mut labels = branch_terminal_labels(PlanId(3), &api, runs.map(Into::into));
                labels.insert(hc_terminal::KEY_LABEL.into(), format!("key-{address}"));
                let record = TerminalRecord {
                    address: address.into(),
                    state: "live".into(),
                    labels: labels.into_iter().collect(),
                    created_ms,
                    ..TerminalRecord::default()
                };
                assert_eq!(branch_of_terminal(&record), Some((PlanId(3), api.clone())));
                terminals.update(cx, |terminals, cx| terminals.add_test_record(record, cx));
            };
            open("t2", 2, Some("npm run dev"));
            open("t1", 1, None);

            let found = branch_terminals(PlanId(3), &api, cx);
            let found = found
                .iter()
                .map(|it| (it.address.as_str(), it.runs.as_deref()));
            assert_eq!(
                found.collect::<Vec<_>>(),
                [("t1", None), ("t2", Some("npm run dev"))]
            );
            assert_eq!(branch_terminals(PlanId(4), &api, cx), []);
        });
    }
}
