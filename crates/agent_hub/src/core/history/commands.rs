//! What finished work was checked with. Hardly any check is ever used twice, but most of
//! them are made of the same few commands, which are how this project is built and tested.

use agent_hub_client::{BranchId, StepId, StepKind, StepState};

use super::words::clip;
use super::{SavedPlan, What};

const SHOWN: usize = 4;
/// What follows these depends on them, so a check with one of them stays in one piece.
const NEVER_ALONE: &[&str] = &[
    "cd", "export", "set", "source", ".", "for", "while", "until", "if", "case", "{", "(",
];

/// `plans` has the newest first.
pub(super) fn usual(plans: &[&SavedPlan]) -> Option<String> {
    let checks = plans.iter().flat_map(|saved| {
        let branches = saved.plan.branches.iter();
        let steps = branches.flat_map(|branch| branch.steps.iter().map(|step| (&branch.id, step)));
        steps.filter_map(|(branch, step)| match &step.draft.kind {
            StepKind::Write { check: Some(check) }
                if matches!(step.state, StepState::Done { .. })
                    && !was_accepted_as_it_was(saved, branch, &step.draft.id) =>
            {
                Some(check)
            }
            _ => None,
        })
    });
    let mut counted = Vec::<(&str, usize)>::new();
    for check in checks {
        let mut commands = commands_in(check);
        commands.sort_unstable();
        commands.dedup();
        for command in commands {
            match counted.iter_mut().find(|(known, _)| *known == command) {
                Some((_, count)) => *count += 1,
                None => counted.push((command, 1)),
            }
        }
    }
    counted.retain(|(_, count)| *count > 1);
    counted.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let shown = counted
        .iter()
        .take(SHOWN)
        .map(|(command, count)| format!("`{}` ({count} jobs)", clip(command, 110)))
        .collect::<Vec<_>>();
    (!shown.is_empty()).then(|| format!("Finished work was checked with: {}", shown.join(", ")))
}

/// Then its check was never run on it.
fn was_accepted_as_it_was(saved: &SavedPlan, branch: &BranchId, step: &StepId) -> bool {
    saved.past.iter().any(|moment| {
        moment.branch.as_ref() == Some(branch)
            && moment.step.as_ref() == Some(step)
            && matches!(moment.what, What::Accepted)
    })
}

fn commands_in(check: &str) -> Vec<&str> {
    let mut commands = Vec::new();
    let mut quote = None;
    let mut is_escaped = false;
    let mut start = 0;
    for (at, letter) in check.char_indices() {
        if std::mem::take(&mut is_escaped) {
            continue;
        }
        match (quote, letter) {
            (Some(open), _) if letter == open => quote = None,
            (Some('\''), _) => {}
            (_, '\\') => is_escaped = true,
            (None, '\'' | '"' | '`') => quote = Some(letter),
            (None, ';' | '\n') => {
                commands.push(&check[start..at]);
                start = at + 1;
            }
            (None, '&') if at >= start && check[at..].starts_with("&&") => {
                commands.push(&check[start..at]);
                start = at + 2;
            }
            _ => {}
        }
    }
    commands.push(check.get(start..).unwrap_or_default());
    let mut commands = commands
        .into_iter()
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .collect::<Vec<_>>();
    let is_one = quote.is_some()
        || check.contains("<<")
        || commands.iter().any(|command| {
            let first = command.split_whitespace().next().unwrap_or_default();
            NEVER_ALONE.contains(&first) || first.contains('=') || first.starts_with('#')
        });
    if is_one {
        commands = vec![check.trim()];
    }
    commands
}

#[test]
fn a_check_is_taken_apart_only_where_its_commands_mean_the_same_alone() {
    for (check, wanted) in [
        (
            "just build && just test; just lint",
            &["just build", "just test", "just lint"][..],
        ),
        (
            "grep 'a && b' x && y \"c;d\"",
            &["grep 'a && b' x", "y \"c;d\""],
        ),
        ("cd web && npm test", &["cd web && npm test"]),
        ("PORT=1 run && b", &["PORT=1 run && b"]),
        (
            "for f in a b; do test -f $f; done",
            &["for f in a b; do test -f $f; done"],
        ),
        ("a \\; b &", &["a \\; b &"]),
        ("python3 <<PY\na\nPY", &["python3 <<PY\na\nPY"]),
        ("# all of it\na", &["# all of it\na"]),
        ("a && 'b", &["a && 'b"]),
        ("&& a &&", &["a"]),
    ] {
        assert_eq!(commands_in(check), wanted);
    }
}
