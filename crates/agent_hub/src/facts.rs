//! A fact was true on the day it was written down, and the code has gone on since. Git can
//! say, without an AI, that something a fact quotes is not in the code any more. Whoever is
//! told the fact is told that with it, and can take it back.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};
use std::path::{Component, Path};
use std::time::{Duration, Instant};

use agent_files::{Fact, Memory};
use anyhow::{Result, bail};

use crate::{files, git};

/// For everything in one go, and for one quote. Going through ten thousand commits takes
/// seconds, and that for each quote. The next time goes on where this one ended.
const LIMIT: Duration = Duration::from_secs(30);
const HOW_FAR_BACK: &str = "--since=1 year ago";
const QUOTES_TOLD: usize = 3;

/// Facts as they are told, one on a line.
#[derive(Clone, Copy)]
pub(crate) struct Facts<'a> {
    text: &'a str,
    taken_out: &'a TakenOut,
}

/// What the newest commit of the project's own folder does not have, of all that the facts
/// quote. Somebody on a branch may still have it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TakenOut {
    head: String,
    /// Every quote that was looked up, and since when it is gone if the code had it once.
    quotes: BTreeMap<String, Option<String>>,
}

impl TakenOut {
    pub(crate) const fn none() -> Self {
        Self {
            head: String::new(),
            quotes: BTreeMap::new(),
        }
    }

    fn note(&self, fact: &str) -> Option<String> {
        let gone = quotes(fact).into_iter().filter_map(|quote| {
            let since = self.quotes.get(quote)?.as_ref()?;
            Some(format!("`{quote}` {since}"))
        });
        let gone = gone.take(QUOTES_TOLD).collect::<Vec<_>>();
        let gone = (!gone.is_empty()).then(|| gone.join(", "))?;
        Some(format!(
            "Not in the code of the project's own folder any more: {gone}."
        ))
    }
}

impl<'a> Facts<'a> {
    pub(crate) fn new(text: &'a str, taken_out: &'a TakenOut) -> Self {
        Self { text, taken_out }
    }

    pub(crate) fn lines(self) -> impl Iterator<Item = (&'a str, Option<String>)> {
        let noted = move |line| (line, self.taken_out.note(&Fact::on(line).text));
        self.text.lines().map(noted)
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

/// `before` is what was found the last time. None if there is nothing new to look up.
pub(crate) async fn look_over(root: &Path, before: &TakenOut) -> Result<Option<TakenOut>> {
    let folder = root.to_owned();
    let facts = smol::unblock(move || all_facts(&folder)).await?;
    look(root, &facts, before).await
}

/// Of the project, and what each agent keeps in mind about it.
fn all_facts(root: &Path) -> Result<String> {
    let files = files::project(root)?;
    let mut facts = files.memory(Memory::Project)?;
    for agent in files.agents()?.items {
        facts.push('\n');
        facts.push_str(&files.memory(Memory::Agent(&agent.name))?);
    }
    Ok(facts)
}

async fn look(root: &Path, facts: &str, before: &TakenOut) -> Result<Option<TakenOut>> {
    let mut found = TakenOut {
        head: git::head(root).await?,
        quotes: BTreeMap::new(),
    };
    if before.head == found.head {
        found.quotes.clone_from(&before.quotes);
    }
    let facts = facts.lines().map(|line| Fact::on(line).text);
    let facts = facts.collect::<Vec<_>>();
    let quoted = facts.iter().flat_map(|fact| quotes(fact));
    let mut quoted = quoted.collect::<BTreeSet<_>>();
    quoted.retain(|quote| !found.quotes.contains_key(*quote));
    if quoted.is_empty() {
        return Ok(None);
    }
    let began = Instant::now();
    for quote in quoted {
        if began.elapsed() > LIMIT {
            break;
        }
        let too_long = async {
            #[expect(
                clippy::disallowed_methods,
                reason = "the standalone hub has no GPUI executor"
            )]
            smol::Timer::after(LIMIT).await;
            bail!("git took too long")
        };
        let since = smol::future::race(gone_since(root, &found.head, quote), too_long).await;
        // One that git can't look up must not keep the others from being told.
        let since = since.unwrap_or_else(|error| {
            log::info!("looking for {quote} in {}: {error:#}", root.display());
            None
        });
        found.quotes.insert(quote.to_owned(), since);
    }
    Ok(Some(found))
}

/// Since when the code does not have it, if it ever had it.
async fn gone_since(root: &Path, head: &str, quote: &str) -> Result<Option<String>> {
    if git::contains(root, head, quote).await? {
        return Ok(None);
    }
    let is_inside = |part| matches!(part, Component::Normal(_) | Component::CurDir);
    let can_be_a_file = Path::new(quote).components().all(is_inside);
    let file = format!("{head}:{quote}");
    let find_it = ["rev-parse", "--verify", "--quiet", &file];
    if can_be_a_file && git::run(root, &find_it).await.is_ok() {
        return Ok(None);
    }
    // What came in with a merge counts from the merge on: before it, the code did not have
    // it, and a merge can also leave out what a branch had brought.
    let log = [
        "log",
        "-1",
        "--first-parent",
        "--diff-merges=first-parent",
        "--no-patch",
        HOW_FAR_BACK,
        "--format=since %cs (%h)",
    ];
    let as_text = ["-S", quote, head, "--"];
    let as_file = ["--diff-filter=D", head, "--", quote];
    let ways = [Some(&as_text[..]), can_be_a_file.then_some(&as_file[..])];
    for way in ways.into_iter().flatten() {
        let since = git::run(root, &[&log[..], way].concat()).await?;
        if !since.trim().is_empty() {
            return Ok(Some(since.trim().to_owned()));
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

    struct Repository(tempfile::TempDir);

    impl Repository {
        fn new() -> Self {
            let repository = Self(tempfile::tempdir().unwrap());
            repository.git(&["init", "-q", "-b", "main"]);
            repository
        }

        fn git(&self, arguments: &[&str]) -> String {
            let who = ["-c", "user.name=x", "-c", "user.email=x@example.com"];
            let printed = block_on(git::run(self.0.path(), &[&who[..], arguments].concat()));
            printed.unwrap().trim().to_owned()
        }

        /// Writes the file, or removes it, and says since when.
        fn commit(&self, file: &str, text: Option<&str>) -> String {
            let path = self.0.path().join(file);
            match text {
                Some(text) => std::fs::write(path, text).unwrap(),
                None => std::fs::remove_file(path).unwrap(),
            }
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", "x"]);
            self.newest()
        }

        fn newest(&self) -> String {
            self.git(&["log", "-1", "--format=since %cs (%h)"])
        }

        fn look(&self, facts: &str, before: &TakenOut) -> Option<TakenOut> {
            block_on(look(self.0.path(), facts, before)).unwrap()
        }
    }

    const GONE: &str = "  Not in the code of the project's own folder any more:";

    #[test]
    fn a_fact_is_told_with_what_the_code_has_lost() {
        let code = Repository::new();
        code.commit("old.rs", Some("let icon = 1;"));
        code.commit("icons.rs", Some("[►] [×] keep_this"));
        let facts =
            "- The icons are [►] and `keep_this`\n- Look at old.rs, run `just x`\n- It is so";
        let told = |taken_out: &TakenOut| Facts::new(facts, taken_out).to_string();

        let nothing = code.look(facts, &TakenOut::none()).unwrap();
        assert_eq!(told(&nothing), facts);
        assert_eq!(code.look(facts, &nothing), None);

        let changed = code.commit("icons.rs", Some("[>] [×] keep_this"));
        let removed = code.commit("old.rs", None);
        let lost = code.look(facts, &nothing).unwrap();
        assert_eq!(
            told(&lost),
            format!(
                "- The icons are [►] and `keep_this`\n{GONE} `[►]` {changed}.\n\
                 - Look at old.rs, run `just x`\n{GONE} `old.rs` {removed}.\n\
                 - It is so"
            )
        );
        // The file is there, even if nothing speaks of it any more.
        code.commit("read.me", Some("see icons.rs"));
        code.commit("read.me", Some("see"));
        let fact = "- Draw in icons.rs";
        let known = code.look(fact, &lost).unwrap();
        assert_eq!(Facts::new(fact, &known).to_string(), fact);
        // Somebody changed it back.
        code.commit("icons.rs", Some("[►] [×] keep_this"));
        assert!(!told(&code.look(facts, &lost).unwrap()).contains("`[►]` since"));
    }

    #[test]
    fn a_quote_that_git_can_not_look_up_leaves_the_others_alone() {
        let code = Repository::new();
        code.commit("icons.rs", Some("[►] here"));
        let removed = code.commit("icons.rs", Some("[>] here"));
        let facts = "- Delete /tmp/checkout.db and ../other/x.db, not -x or [►]";
        let lost = code.look(facts, &TakenOut::none()).unwrap();
        let told = Facts::new(facts, &lost).to_string();
        assert_eq!(told, format!("{facts}\n{GONE} `[►]` {removed}."));
        // A new fact alone is looked up, and the rest is known.
        let more = format!("{facts}\n- It draws [>]");
        let known = code.look(&more, &lost).unwrap();
        assert_eq!(known.quotes.len(), lost.quotes.len() + 1);
    }

    #[test]
    fn what_a_merge_leaves_out_is_gone_since_the_merge() {
        let code = Repository::new();
        code.commit("icons.rs", Some("old_icon"));
        code.git(&["switch", "-q", "-c", "side"]);
        code.commit("side.rs", Some("only_on_the_side"));
        code.git(&["switch", "-q", "main"]);
        code.commit("other.rs", Some("other"));
        code.git(&["merge", "-q", "--no-ff", "--no-commit", "side"]);
        std::fs::write(code.0.path().join("side.rs"), "changed").unwrap();
        std::fs::write(code.0.path().join("icons.rs"), "changed").unwrap();
        code.git(&["commit", "-q", "-a", "-m", "merge"]);
        let merged = code.newest();
        code.commit("other.rs", Some("again"));

        let facts = "- Use old_icon\n- Use only_on_the_side";
        let lost = code.look(facts, &TakenOut::none()).unwrap();
        assert_eq!(
            Facts::new(facts, &lost).to_string(),
            format!("- Use old_icon\n{GONE} `old_icon` {merged}.\n- Use only_on_the_side")
        );
    }
}
