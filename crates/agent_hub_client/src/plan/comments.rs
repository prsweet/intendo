//! What the user has to say about work that is in a branch, line by line. It goes straight
//! to whoever did it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::*;

/// How many lines of code go along with one comment, at the beginning of them.
const LINES_SHOWN: usize = 40;

/// Only for the editor. Every step that has comments is done again, for all of them at
/// once. Its check runs again, and no reviewer looks at it: that is what the user does.
/// Its managers are told, and have nothing to decide.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendComments {
    pub plan: PlanId,
    pub branch: BranchId,
    pub comments: Vec<Comment>,
    /// What the user chose for steps that nobody is at. What they chose before for a correction
    /// that has not begun holds otherwise.
    #[serde(default)]
    pub chats: BTreeMap<StepId, ChatChoice>,
}

/// Who does a step again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatChoice {
    /// Whoever did it, in the same conversation. Somebody new where that can't be, see
    /// [`Plan::again`].
    #[default]
    Same,
    New,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    /// The same whenever the same words are sent again, because nobody knows whether they
    /// have arrived. Another one once the user has changed them.
    #[serde(default)]
    pub id: String,
    /// Whose work it is about: see [`Branch::author_of`].
    pub step: StepId,
    pub text: String,
    pub about: Subject,
    /// Whether the user chose that step, and Intendo would have taken another one.
    #[serde(default)]
    pub is_moved: bool,
}

/// What a comment is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "subject", rename_all = "snake_case")]
pub enum Subject {
    Lines {
        /// Relative to the folder of the branch.
        file: PathBuf,
        /// Counted from 1.
        first: u32,
        last: u32,
        code: String,
        /// What was there before the branch, if that is different.
        #[serde(default)]
        before: Option<String>,
        /// Whether `code` is not what is there any more.
        #[serde(default)]
        has_changed: bool,
    },
    /// What the user saw when the program ran.
    Screen {
        /// What was run.
        command: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit: Option<String>,
        #[serde(default)]
        when: ScreenTime,
        /// The part of it that the user marked, as text.
        text: String,
        /// The same as a picture.
        #[serde(default)]
        picture: Option<PathBuf>,
        /// The file of the branch that has the words in it, relative to its folder.
        #[serde(default)]
        written_in: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTime {
    #[default]
    Current,
    Earlier,
    /// There were changes between the look and the commit itself.
    BeforeChanges,
}

/// What an agent reads that gets these comments. The user can look at it before.
pub fn comments_in_words<'a>(comments: impl IntoIterator<Item = &'a Comment>) -> String {
    let comments = comments.into_iter().enumerate();
    let comments = comments.map(|(index, comment)| {
        let mut text = format!("{}. {}", index + 1, comment.about.in_words());
        for line in comment.text.trim().lines() {
            text.push_str(&format!("\n   {line}"));
        }
        text
    });
    comments.collect::<Vec<_>>().join("\n\n")
}

impl Subject {
    /// Where to look, in a few words.
    pub fn place(&self) -> String {
        match self {
            Self::Lines {
                file, first, last, ..
            } if first == last => format!("{}:{first}", file.display()),
            Self::Lines {
                file, first, last, ..
            } => format!("{}:{first}-{last}", file.display()),
            Self::Screen { command, .. } => format!("the screen of `{command}`"),
        }
    }

    fn in_words(&self) -> String {
        match self {
            Self::Lines {
                file,
                first,
                last,
                code,
                before,
                has_changed,
            } => {
                let lines = match first == last {
                    true => format!("line {first}"),
                    false => format!("lines {first}-{last}"),
                };
                let mut text = format!("{}, {lines}:{}", file.display(), quoted(code));
                if *has_changed {
                    text.push_str("\n   The code there has changed since the user wrote this.");
                }
                if let Some(before) = before {
                    text.push_str(&format!("\n   Before this branch:{}", quoted(before)));
                }
                text
            }
            Self::Screen {
                command,
                commit,
                when,
                text,
                picture,
                written_in,
            } => {
                let mut words = format!("On the screen of `{command}`:{}", quoted(text));
                if let Some(commit) = commit {
                    let note = match when {
                        ScreenTime::Current => format!("From commit {commit}."),
                        ScreenTime::Earlier => {
                            format!("This is how it looked at commit {commit}, not now.")
                        }
                        ScreenTime::BeforeChanges => format!(
                            "This is how it looked before the last changes in commit {commit}. The commit may look different."
                        ),
                    };
                    words.push_str(&format!("\n   {note}"));
                } else if *when != ScreenTime::Current {
                    words.push_str("\n   This is an earlier screen. The revision is unknown.");
                }
                if let Some(file) = written_in {
                    let file = file.display();
                    words.push_str(&format!("\n   These words are probably from {file}"));
                }
                if let Some(picture) = picture {
                    let picture = picture.display();
                    words.push_str(&format!("\n   How it looked: {picture}"));
                }
                words
            }
        }
    }
}

fn quoted(code: &str) -> String {
    let mut lines = code.lines();
    let shown = lines.by_ref().take(LINES_SHOWN);
    let mut text = shown
        .map(|line| format!("\n   > {line}"))
        .collect::<String>();
    match lines.count() {
        0 => {}
        more => text.push_str(&format!("\n   and {more} more lines")),
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_can_be_from_an_older_version_of_intendo_or_of_the_branch() {
        let old: Subject =
            serde_json::from_str(r#"{"subject":"screen","command":"shop","text":"one"}"#).unwrap();
        assert_eq!(old.in_words(), "On the screen of `shop`:\n   > one");
        let screen = |when| Subject::Screen {
            command: "shop".into(),
            text: "two".into(),
            picture: None,
            written_in: None,
            commit: Some("abc".into()),
            when,
        };
        assert!(
            screen(ScreenTime::Earlier)
                .in_words()
                .contains("This is how it looked at commit abc, not now.")
        );
        assert!(
            screen(ScreenTime::BeforeChanges)
                .in_words()
                .contains("before the last changes in commit abc")
        );
    }

    #[test]
    fn comments_read_like_a_numbered_list() {
        let comment = |text: &str, about| Comment {
            step: StepId("a".into()),
            text: text.into(),
            about,
            is_moved: false,
            id: String::new(),
        };
        let lines = |first, last, code: &str, before: Option<&str>| Subject::Lines {
            file: "src/lib.rs".into(),
            first,
            last,
            code: code.into(),
            before: before.map(str::to_owned),
            has_changed: false,
        };
        let words = comments_in_words(&[
            comment("Name it better\n", lines(4, 4, "    let x = 1;", None)),
            comment("Why both?\nOne is enough.", lines(7, 8, "a\nb", Some("a"))),
            comment(
                "It is cut off",
                Subject::Screen {
                    command: "cargo run".into(),
                    commit: None,
                    when: ScreenTime::Current,
                    text: "Signed i".into(),
                    picture: Some("/tmp/1.png".into()),
                    written_in: Some("src/status.rs".into()),
                },
            ),
        ]);
        assert_eq!(
            words,
            "1. src/lib.rs, line 4:\n   >     let x = 1;\n   Name it better\n\n\
             2. src/lib.rs, lines 7-8:\n   > a\n   > b\n   Before this branch:\n   > a\n   \
             Why both?\n   One is enough.\n\n\
             3. On the screen of `cargo run`:\n   > Signed i\n   \
             These words are probably from src/status.rs\n   How it looked: /tmp/1.png\n   \
             It is cut off"
        );
        let long = comments_in_words(&[comment("Too long", lines(1, 50, &"x\n".repeat(50), None))]);
        assert!(long.contains("and 10 more lines"), "{long}");
    }
}
