//! A fact was true on the day it was written down, and the code has gone on since. Git can
//! say, without an AI, that something a fact quotes is not in the code any more. Whoever is
//! told the fact is told that with it, and can take it back.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};
use std::path::Path;
use std::time::{Duration, Instant};

use agent_files::{Fact, Memory};
use anyhow::{Context as _, Result};

use crate::{files, git};

/// What is found until then is told. Going through ten thousand commits takes seconds, and
/// that for each quote.
const LIMIT: Duration = Duration::from_secs(30);
const HOW_FAR_BACK: &str = "--since=1 year ago";
const QUOTES_TOLD: usize = 3;

/// Facts as they are told, one on a line.
#[derive(Clone, Copy)]
pub(crate) struct Facts<'a> {
    text: &'a str,
    taken_out: &'a TakenOut,
}

/// What facts quote and the code had once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TakenOut {
    /// The commit and the facts that it was found out with.
    seen: Option<(String, BTreeSet<String>)>,
    /// What to say about a fact, by its text.
    notes: BTreeMap<String, String>,
}

impl TakenOut {
    pub(crate) const fn none() -> Self {
        Self {
            seen: None,
            notes: BTreeMap::new(),
        }
    }
}

impl<'a> Facts<'a> {
    pub(crate) fn new(text: &'a str, taken_out: &'a TakenOut) -> Self {
        Self { text, taken_out }
    }

    pub(crate) fn lines(self) -> impl Iterator<Item = (&'a str, Option<&'a str>)> {
        self.text.lines().map(move |line| {
            let note = self.taken_out.notes.get(&Fact::on(line).text);
            (line, note.map(String::as_str))
        })
    }
}

/// On a line of its own, so that quoting the fact is still enough to take it back.
impl Display for Facts<'_> {
    fn fmt(&self, formatter: &mut Formatter) -> fmt::Result {
        for (index, (line, note)) in self.lines().enumerate() {
            let end = if index == 0 { "" } else { "\n" };
            write!(formatter, "{end}{line}")?;
            if let Some(note) = note {
                write!(formatter, "\n  {note}")?;
            }
        }
        Ok(())
    }
}

/// `before` is what was found the last time. None if nothing has changed since.
pub(crate) async fn look_over(root: &Path, before: &TakenOut) -> Result<Option<TakenOut>> {
    let folder = root.to_owned();
    let facts = smol::unblock(move || all_facts(&folder)).await?;
    look(root, &facts, before).await
}

/// Of the project, and what each agent keeps in mind about it.
fn all_facts(root: &Path) -> Result<BTreeSet<String>> {
    let files = files::project(root)?;
    let mut memories = files.memory(Memory::Project)?;
    for agent in files.agents()?.items {
        memories.push('\n');
        memories.push_str(&files.memory(Memory::Agent(&agent.name))?);
    }
    let facts = memories.lines().map(|line| Fact::on(line).text);
    Ok(facts.filter(|fact| !fact.is_empty()).collect())
}

async fn look(
    root: &Path,
    facts: &BTreeSet<String>,
    before: &TakenOut,
) -> Result<Option<TakenOut>> {
    let head = git::head(root).await?;
    let seen = Some((head.clone(), facts.clone()));
    if before.seen == seen {
        return Ok(None);
    }
    let began = Instant::now();
    let mut found = BTreeMap::<&str, Vec<String>>::new();
    let quotes = facts.iter().flat_map(|fact| {
        let quotes = quotes(fact).into_iter();
        quotes.map(move |quote| (fact.as_str(), quote))
    });
    for (fact, quote) in quotes.collect::<Vec<_>>() {
        if began.elapsed() > LIMIT {
            log::info!(
                "not everything that the facts of {} quote was looked up",
                root.display()
            );
            break;
        }
        if let Some(when) = taken_out(root, &head, quote).await? {
            let gone = found.entry(fact).or_default();
            gone.push(format!("`{quote}` {when}"));
        }
    }
    let notes = found.into_iter().map(|(fact, mut gone)| {
        gone.truncate(QUOTES_TOLD);
        let note = format!("Not in the code any more: {}.", gone.join(", "));
        (fact.to_owned(), note)
    });
    let notes = notes.collect();
    Ok(Some(TakenOut { seen, notes }))
}

/// Since when the code does not have it, if it ever had it.
async fn taken_out(root: &Path, head: &str, quote: &str) -> Result<Option<String>> {
    if git::contains(root, head, quote).await? {
        return Ok(None);
    }
    let is_file = async |quote: &str| {
        let file = format!("{head}:{quote}");
        git::run(root, &["rev-parse", "--verify", "--quiet", &file])
            .await
            .is_ok()
    };
    if is_file(quote).await {
        return Ok(None);
    }
    let log = [
        "log",
        "-1",
        "--no-merges",
        HOW_FAR_BACK,
        "--format=since %cs (%h)",
    ];
    let by_text = ["-S", quote, head, "--"];
    let by_name = ["--diff-filter=D", head, "--", quote];
    for of in [&by_text[..], &by_name[..]] {
        let arguments = [&log[..], of].concat();
        let last = git::run(root, &arguments).await;
        let last = last.with_context(|| format!("looking for {quote}"))?;
        if !last.trim().is_empty() {
            return Ok(Some(last.trim().to_owned()));
        }
    }
    Ok(None)
}

/// What a fact says word for word: in backticks, in quotation marks, and what is no word of
/// a language, such as `src/cart.rs`.
fn quotes(fact: &str) -> Vec<&str> {
    let mut quotes = Vec::new();
    let mut plain = Vec::new();
    let pieces = fact.split('`').collect::<Vec<_>>();
    for (index, piece) in pieces.iter().enumerate() {
        let is_closed = index + 1 < pieces.len();
        match index % 2 == 1 && is_closed {
            true => quotes.push(piece.trim()),
            false => plain.push(*piece),
        }
    }
    for text in plain {
        let pieces = text.split('"').collect::<Vec<_>>();
        for (index, piece) in pieces.iter().enumerate() {
            if index % 2 == 1 && index + 1 < pieces.len() {
                quotes.push(piece.trim());
                continue;
            }
            let words = piece.split_whitespace();
            let words =
                words.map(|word| word.trim_matches(['.', ',', ';', ':', '!', '?', '(', ')']));
            quotes.extend(words.filter(|word| !word.chars().all(is_of_a_word)));
        }
    }
    let mut known = BTreeSet::new();
    quotes.retain(|quote| quote.chars().count() > 1 && known.insert(*quote));
    quotes
}

fn is_of_a_word(letter: char) -> bool {
    letter.is_alphanumeric() || matches!(letter, '-' | '\'' | '’' | '–' | '—' | '…')
}

#[cfg(test)]
mod tests {
    use smol::block_on;

    use super::*;

    #[test]
    fn a_quote_is_what_is_in_the_code_word_for_word() {
        let of = |fact| quotes(fact).join(" | ");
        assert_eq!(of("Use `just test`, not `cargo`."), "just test | cargo");
        assert_eq!(
            of("The icons are [►] and [×] (see src/icons.rs)."),
            "[►] | [×] | src/icons.rs"
        );
        assert_eq!(of("The button says \"Merge anyway\"."), "Merge anyway");
        assert_eq!(of("Don't touch it – it's the user's, e-mail too"), "");
        assert_eq!(of("A stray ` mark, and a_name a_name"), "a_name");
    }

    #[test]
    fn a_fact_is_told_with_what_the_code_has_lost() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let git = |arguments: &[&str]| {
            let printed = block_on(git::run(root, arguments)).unwrap();
            printed.trim().to_owned()
        };
        let commit = |file: &str, text: &str| {
            std::fs::write(root.join(file), text).unwrap();
            git(&["add", "-A"]);
            git(&[
                "-c",
                "user.name=x",
                "-c",
                "user.email=x@example.com",
                "commit",
                "-q",
                "-m",
                "x",
            ]);
            git(&["log", "-1", "--format=since %cs (%h)"])
        };
        git(&["init", "-q"]);
        commit("old.rs", "let icon = 1;");
        commit("icons.rs", "[►] [×] keep_this");
        let facts =
            "- The icons are [►] and `keep_this`\n- Look at old.rs, run `just x`\n- It is so";
        let lines = facts.lines().map(|line| Fact::on(line).text);
        let lines = lines.collect::<BTreeSet<_>>();
        let look = |before: &TakenOut| block_on(look(root, &lines, before)).unwrap();
        let told = |taken_out: &TakenOut| Facts::new(facts, taken_out).to_string();

        let nothing = look(&TakenOut::none()).unwrap();
        assert_eq!(told(&nothing), facts);
        assert_eq!(look(&nothing), None);

        let changed = commit("icons.rs", "[>] [×] keep_this");
        std::fs::remove_file(root.join("old.rs")).unwrap();
        let removed = commit("new.rs", "let icon = 2;");
        let lost = look(&nothing).unwrap();
        assert_eq!(
            told(&lost),
            format!(
                "- The icons are [►] and `keep_this`\n  Not in the code any more: `[►]` {changed}.\n\
                 - Look at old.rs, run `just x`\n  Not in the code any more: `old.rs` {removed}.\n\
                 - It is so"
            )
        );
        // Somebody changed it back.
        commit("icons.rs", "[►] [×] keep_this");
        assert!(!told(&look(&lost).unwrap()).contains("[►]` since"));
    }
}
