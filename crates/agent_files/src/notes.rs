//! Files that the user writes freely. Comments in them, from `<!--` to `-->` on lines of
//! their own, are for people: agents would pay for them at every start.

use std::fmt::{self, Display, Formatter};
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

/// What a memory holds on one line. The user edits that file, so everything is a fact there,
/// and a line that nobody changes stays as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fact {
    pub text: String,
    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// An agent found it out or concluded it.
    FoundOut,
    /// It holds because the user wants it so. An agent can take its own conclusion for a
    /// decision, so it has to say in which words the user made it.
    Decided { day: String, words: String },
}

const DECIDED: &str = " (decided by the user, ";
const WORDS_LENGTH: usize = 120;

impl Fact {
    pub fn found_out(text: &str) -> Self {
        Self {
            text: one_line(text),
            origin: Origin::FoundOut,
        }
    }

    pub fn decided(text: &str, day: String, words: &str) -> Self {
        let words = one_line(words).replace('"', "'");
        Self {
            text: one_line(text),
            origin: Origin::Decided {
                day,
                words: util::truncate_and_trailoff(&words, WORDS_LENGTH),
            },
        }
    }

    /// As it stands on a line.
    pub fn on(line: &str) -> Self {
        // A decision is one however it is spaced, or an agent could write one by itself.
        let line = one_line(line);
        let line = line.strip_prefix("- ").unwrap_or(&line);
        let decision = line.strip_suffix(')').and_then(|it| it.split_once(DECIDED));
        let Some((text, decision)) = decision else {
            return Self::found_out(line);
        };
        let (day, words) = decision.split_once(": ").unwrap_or((decision, ""));
        Self::decided(text, day.to_owned(), words.trim_matches('"'))
    }

    pub fn is_decided(&self) -> bool {
        matches!(self.origin, Origin::Decided { .. })
    }

    /// Whether these lines don't say as much yet: a fact can become a decision.
    pub fn is_new_to<'a>(&self, lines: impl Iterator<Item = &'a str>) -> bool {
        let mut same = lines.map(Self::on).filter(|it| it.text == self.text);
        same.all(|it| self.is_decided() && !it.is_decided())
    }
}

/// As it is kept and told. Without who decided it, everybody would credit the agent that
/// wrote it down.
impl Display for Fact {
    fn fmt(&self, formatter: &mut Formatter) -> fmt::Result {
        let Self { text, origin } = self;
        match origin {
            Origin::FoundOut => write!(formatter, "{text}"),
            Origin::Decided { day, words } => {
                write!(formatter, "{text}{DECIDED}{day}: \"{words}\")")
            }
        }
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Which of `lines` an agent means by `quoted`, which may be only a part of it.
pub fn meant_by<'a>(quoted: &str, lines: impl Iterator<Item = &'a str>) -> Result<&'a str> {
    let wanted = Fact::on(quoted);
    if wanted.text.is_empty() {
        bail!("quote the fact that is not true any more");
    }
    let lines = lines.collect::<Vec<_>>();
    let bare = |line: &'a str| line.trim().trim_start_matches("- ");
    let quoted = quoted.trim().trim_start_matches("- ");
    if let Some(same) = lines.iter().find(|it| bare(it) == quoted) {
        return Ok(same);
    }
    let same = |line: &&&str| Fact::on(line).text == wanted.text;
    let mut found = lines.iter().filter(same).collect::<Vec<_>>();
    if found.is_empty() {
        let has_it = |line: &&&str| one_line(line).contains(&wanted.text);
        found = lines.iter().filter(has_it).collect();
    }
    match found.as_slice() {
        [line] => Ok(line),
        [] => bail!("no fact says `{quoted}`. Quote it as you were told it"),
        several => bail!(
            "{} facts say `{quoted}`. Quote all of the one that you mean",
            several.len()
        ),
    }
}

/// Every line with its end, and whether agents are told of it.
pub fn lines(text: &str) -> Vec<(&str, bool)> {
    let all = text.split_inclusive('\n').collect::<Vec<_>>();
    let mut lines = Vec::new();
    let mut rest = all.as_slice();
    while let [line, ..] = rest {
        // A fact may well be about comments, so only whole lines are one. And one that
        // never ends would hide everything below it.
        let end = line
            .trim_start()
            .starts_with("<!--")
            .then(|| rest.iter().position(|it| it.trim_end().ends_with("-->")))
            .flatten();
        let (these, following) = rest.split_at(end.map_or(1, |end| end + 1));
        lines.extend(these.iter().map(|line| (*line, end.is_none())));
        rest = following;
    }
    lines
}

/// Of [`lines`], those that agents are told of.
pub fn told<'a>(lines: &[(&'a str, bool)]) -> impl Iterator<Item = &'a str> {
    let told = lines.iter().filter(|(_, is_told)| *is_told);
    told.map(|(line, _)| line.trim_end_matches(['\r', '\n']))
}

fn without_comments(text: &str) -> String {
    let told = told(&lines(text)).collect::<Vec<_>>();
    told.join("\n").trim_start_matches('\n').to_owned()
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
    fn a_decision_can_be_read_again() {
        let day = || "2026-12-27".to_owned();
        let fact = Fact::decided("No  new packages", day(), "please \"no\"\npackages");
        let line = "No new packages (decided by the user, 2026-12-27: \"please 'no' packages\")";
        assert_eq!(fact.to_string(), line);
        assert_eq!(Fact::on(&format!(" - {line}\n")), fact);
        // The user wrote these.
        let line = "Ask first (decided by the user, on Monday)";
        assert_eq!(
            Fact::on(line),
            Fact::decided("Ask first", "on Monday".into(), "")
        );
        for line in [
            "Mail is off (since May)",
            "It says (decided by the user, x) there",
        ] {
            assert_eq!(Fact::on(line), Fact::found_out(line));
        }
    }

    #[test]
    fn a_part_is_enough_to_say_which_fact_is_meant() {
        let lines = [
            "- Tests are slow",
            "- Tests are slow on Mondays",
            "-  Mail is off",
        ];
        let meant = |quoted| meant_by(quoted, lines.into_iter()).map_err(|it| it.to_string());
        assert_eq!(meant("- Mail  is").as_deref(), Ok("-  Mail is off"));
        assert_eq!(meant("Tests are slow").as_deref(), Ok("- Tests are slow"));
        let decided = Fact::decided("Tests are slow", "2026-12-27".into(), "They are slow");
        let decided = decided.to_string();
        let lines = [decided.as_str(), "Tests are slow on Mondays"];
        for quoted in ["Tests are slow", &decided] {
            assert_eq!(meant_by(quoted, lines.into_iter()).unwrap(), decided);
        }
        let spaced = ["Name it `a  b`", "Name it `a b`"];
        let meant_exactly = |quoted| meant_by(quoted, spaced.into_iter()).unwrap();
        assert_eq!(spaced.map(meant_exactly), spaced);
        assert!(meant_by("Name  it `a b`", spaced.into_iter()).is_err());
        assert!(meant("Tests").is_err_and(|it| it.starts_with("2 facts say")));
        assert!(meant("Mail is on").is_err_and(|it| it.starts_with("no fact says")));
        assert!(meant(" ").is_err());
    }
}
