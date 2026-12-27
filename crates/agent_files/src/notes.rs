//! Files that the user writes freely. Comments in them, from `<!--` to `-->` on lines of
//! their own, are for people: agents would pay for them at every start.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::disk;

/// Agents write to it too, one fact on a line.
pub const ABOUT_MEMORY: &str = "\
<!--
What agents learned about this project, one fact on a line. Every agent in a plan
gets these when it starts, and adds what the next one should know.

Add, edit or delete lines as you like. Short facts that stay true are best:
- The tests need the database: run `make db` first
- Never edit files in `generated/`, run `make generate`

Agents don't get to see this comment.
-->

";

pub const ABOUT_PLANNING: &str = "\
<!--
How you want work to be planned in this project, in your own words. The project
manager gets this when it starts. For example:
- Always add a review by Codex to changes in `billing/`
- Never more than two branches at once

The project manager doesn't get to see this comment.
-->

";

/// What agents are told of it. Empty if there is no such file.
pub fn read(path: &Path) -> Result<String> {
    let text = disk::read_if_there(path)?.unwrap_or_default();
    Ok(without_comments(&text))
}

/// `path`, for the user to edit. If there is nothing in it yet, it says what it is for.
pub fn to_edit(path: PathBuf, about: &str) -> Result<PathBuf> {
    let text = disk::read_if_there(&path)?.unwrap_or_default();
    if text.trim().is_empty() {
        disk::write(&path, about)?;
    }
    Ok(path)
}

/// One line of it, as it is kept.
pub fn one_line(fact: &str) -> String {
    let fact = fact.split_whitespace().collect::<Vec<_>>().join(" ");
    fact_on(&fact).to_owned()
}

pub fn fact_on(line: &str) -> &str {
    let line = line.trim();
    line.strip_prefix("- ").unwrap_or(line).trim()
}

const DECIDED: &str = " (decided by the user, ";
const WORDS_LENGTH: usize = 120;

/// A fact that holds because the user wants it so. Without this nobody could tell it from
/// what an agent found out, and would credit the agent that wrote it down. An agent can
/// take its own conclusion for a decision, so it has to say in which words the user made it.
pub fn decided(fact: &str, day: &str, words: &str) -> String {
    let words = one_line(words).replace('"', "'");
    let words = util::truncate_and_trailoff(&words, WORDS_LENGTH);
    format!("{}{DECIDED}{day}: \"{words}\")", undecided(&one_line(fact)))
}

pub fn is_decided(fact: &str) -> bool {
    fact.contains(DECIDED)
}

/// Without who decided it.
pub fn undecided(fact: &str) -> &str {
    fact.split_once(DECIDED).map_or(fact, |(fact, _)| fact)
}

/// Which of `facts` an agent means by `quoted`, which may be only a part of it.
pub fn meant_by<'a>(quoted: &str, facts: impl Iterator<Item = &'a str>) -> Result<&'a str> {
    let quoted = one_line(quoted);
    if quoted.is_empty() {
        bail!("quote the fact that is not true any more");
    }
    let found = facts.filter(|fact| fact.contains(&quoted));
    let found = found.collect::<Vec<_>>();
    let words = undecided(&quoted);
    let same = found.iter().find(|fact| undecided(fact) == words);
    match (same, found.as_slice()) {
        (Some(fact), _) | (None, [fact]) => Ok(fact),
        (None, []) => bail!("no fact says `{quoted}`. Quote it as you were told it"),
        (None, several) => bail!(
            "{} facts say `{quoted}`. Quote all of the one that you mean",
            several.len()
        ),
    }
}

fn without_comments(text: &str) -> String {
    let lines = text.lines().collect::<Vec<_>>();
    let mut rest = lines.as_slice();
    let mut kept = Vec::new();
    while let [line, following @ ..] = rest {
        // A fact may well be about comments, so only whole lines are one. And one that
        // never ends would hide everything below it.
        let end = line
            .trim_start()
            .starts_with("<!--")
            .then(|| rest.iter().position(|it| it.trim_end().ends_with("-->")))
            .flatten();
        rest = match end {
            Some(end) => rest.get(end + 1..).unwrap_or_default(),
            None => {
                kept.push(*line);
                following
            }
        };
    }
    kept.join("\n").trim_start_matches('\n').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_comments_on_lines_of_their_own_are_left_out() {
        let text = format!("{ABOUT_MEMORY}- Tests are slow\n<!-- mine -->\n- Mail is off\n");
        assert_eq!(without_comments(&text), "- Tests are slow\n- Mail is off");
        assert_eq!(without_comments(ABOUT_PLANNING), "");
        for text in ["- Slots are `<!-- slot -->`", "<!-- never ends\n- A fact"] {
            assert_eq!(without_comments(text), text);
        }
    }

    #[test]
    fn a_decision_says_so_once() {
        let fact = decided(
            "- No  new packages",
            "2026-12-27",
            "please \"no\"\npackages",
        );
        assert_eq!(
            fact,
            "No new packages (decided by the user, 2026-12-27: \"please 'no' packages\")"
        );
        assert_eq!(
            decided(&fact, "2026-12-28", "none"),
            "No new packages (decided by the user, 2026-12-28: \"none\")"
        );
        assert!(is_decided(&fact) && !is_decided("No new packages"));
    }

    #[test]
    fn a_part_is_enough_to_say_which_fact_is_meant() {
        let facts = ["Tests are slow", "Tests are slow on Mondays", "Mail is off"];
        let meant = |quoted| meant_by(quoted, facts.into_iter()).map_err(|it| it.to_string());
        assert_eq!(meant("- Mail  is").as_deref(), Ok("Mail is off"));
        assert_eq!(meant("Tests are slow").as_deref(), Ok("Tests are slow"));
        let facts = [
            &*decided("Tests are slow", "2026-12-27", "They are slow"),
            "Tests are slow on Mondays",
        ];
        assert_eq!(
            meant_by("Tests are slow", facts.into_iter()).unwrap(),
            facts[0]
        );
        assert!(meant("Tests").is_err_and(|it| it.starts_with("2 facts say")));
        assert!(meant("Mail is on").is_err_and(|it| it.starts_with("no fact says")));
        assert!(meant(" ").is_err());
    }
}
