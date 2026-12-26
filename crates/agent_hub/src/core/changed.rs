//! What steps have changed, as whoever leads them is told. It comes with the news that
//! they are done: looking it up would cost an agent a turn, and most of its tokens.

use agent_worktrees::Changed;

use super::records::StepRecord;

/// How long all patches in one message may be. Those of one step are kept up to that.
pub const SHOWN_AT_MOST: usize = 8_000;
/// The same for whoever talks with the user, who would have to scroll past it.
pub(super) const SHOWN_IN_THE_CHAT: usize = 2_000;
const NAMED_AT_MOST: usize = 40;

/// `room`: how long all patches together may be. Files that don't fit are named.
pub(super) fn what_steps_changed<'a>(
    steps: impl Iterator<Item = &'a StepRecord>,
    room: usize,
) -> Option<String> {
    let changed = steps.flat_map(|step| &step.changed);
    what_changed("What was changed:", changed, room)
}

pub(super) fn what_changed<'a>(
    heading: &str,
    changed: impl Iterator<Item = &'a Changed>,
    mut room: usize,
) -> Option<String> {
    let (mut shown, mut named) = (Vec::new(), Vec::new());
    for Changed { file, patch } in changed {
        match patch.as_ref().filter(|patch| patch.len() <= room) {
            Some(patch) => {
                room -= patch.len();
                shown.push(format!("{file}\n{patch}"));
            }
            None => named.push(format!("`{file}`")),
        }
    }
    let shown =
        (!shown.is_empty()).then(|| format!("{heading}\n\n```diff\n{}\n```", shown.join("\n")));
    let more = named.len().saturating_sub(NAMED_AT_MOST);
    named.truncate(NAMED_AT_MOST);
    let named = (!named.is_empty()).then(|| {
        let more = match more {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        format!(
            "Changed too, and too long to show here: {}{more}.",
            named.join(", ")
        )
    });
    let parts = shown.into_iter().chain(named).collect::<Vec<_>>();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(files: &[(&str, Option<usize>)]) -> StepRecord {
        let files = files.iter().map(|(file, length)| Changed {
            file: (*file).to_owned(),
            patch: length.map(|length| "+".repeat(length)),
        });
        StepRecord {
            changed: files.collect(),
            ..Default::default()
        }
    }

    #[test]
    fn what_does_not_fit_is_named() {
        let steps = [
            step(&[("a.rs", Some(SHOWN_AT_MOST - 10)), ("Cargo.lock", None)]),
            step(&[("b.rs", Some(20)), ("c.rs", Some(10))]),
        ];
        let told = what_steps_changed(steps.iter(), SHOWN_AT_MOST).expect("something changed");
        assert!(
            told.contains("a.rs\n+++") && told.contains("c.rs\n+++"),
            "{told}"
        );
        assert!(
            told.ends_with("too long to show here: `Cargo.lock`, `b.rs`."),
            "{told}"
        );
    }

    #[test]
    fn a_few_of_many_files_are_named_and_nothing_is_said_of_none() {
        assert_eq!(what_steps_changed([step(&[])].iter(), SHOWN_AT_MOST), None);
        let many = vec![("x.rs", None); NAMED_AT_MOST + 3];
        let told =
            what_steps_changed([step(&many)].iter(), SHOWN_AT_MOST).expect("something changed");
        assert!(told.ends_with(" and 3 more."), "{told}");
    }
}
