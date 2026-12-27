//! Every time that a step was done. Git knows which commit wrote a line, and this knows
//! whose commit that was, also when the agent and its folder are long gone.

use std::cmp::Reverse;
use std::ops::Range;

use serde::{Deserialize, Deserializer, Serialize};

use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    /// Everything that it changed in the branch. None if that was nothing.
    #[serde(default)]
    pub commit: Option<String>,
    /// Of the agent that did it: see [`Used::start`].
    #[serde(default)]
    pub start: Option<u64>,
    #[serde(default)]
    pub done_ms: u64,
    /// What it was for, if the user had something to say about the attempts before it.
    #[serde(default)]
    pub correction: Option<Correction>,
}

/// Comments of the user that a step was done again for, and what was expected of that.
/// Nobody goes by it. It is there to see later how well the user is understood.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Correction {
    /// Only a confirmed fresh start predicts the cost of another one.
    #[serde(default)]
    pub began_anew: bool,
    /// See [`SendComments::in_new_chats`].
    #[serde(default)]
    pub wants_new_chat: bool,
    pub comments: u32,
    /// How many of them the user gave to somebody else than Intendo would have.
    pub moved: u32,
    pub sent_ms: u64,
    /// The tokens that it was expected to take.
    #[serde(default)]
    pub expected: u64,
}

/// Lines of a file, counted from 0, and the commit that git says they are from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blamed {
    pub lines: Range<u32>,
    pub commit: String,
}

/// Who is asked about something in a branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Author {
    pub step: StepId,
    pub reason: AuthorReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorReason {
    WroteTheLines,
    HandedInScreen,
    /// Nobody in the branch wrote these lines, but it wrote others in the file.
    ChangedTheFile,
    /// Nobody in the branch changed the file.
    WorkedLast,
}

impl Step {
    /// The last commit of it that is in the branch.
    pub fn commit(&self) -> Option<&str> {
        let mut attempts = self.attempts.iter().rev();
        attempts.find_map(|attempt| attempt.commit.as_deref())
    }

    /// Whether somebody can be told that this has to be different: whoever did it, or is
    /// still at it.
    pub fn can_be_corrected(&self) -> bool {
        let writes = matches!(self.draft.kind, StepKind::Write { .. });
        writes && (!self.attempts.is_empty() || self.agent.is_some())
    }

    fn wrote(&self, commit: &str) -> bool {
        let mut attempts = self.attempts.iter();
        attempts.any(|attempt| attempt.commit.as_deref() == Some(commit))
    }
}

impl Branch {
    /// Who is asked about these lines of a file. `blamed`: all of the file.
    pub fn author_of(&self, lines: &Range<u32>, blamed: &[Blamed]) -> Option<Author> {
        let known = blamed.iter().filter_map(|blamed| {
            let step = self.steps.iter().find(|step| step.wrote(&blamed.commit))?;
            Some((step, &blamed.lines))
        });
        let known = known.collect::<Vec<_>>();
        let wrote = |step: &Step| {
            let its = known.iter().filter(|(it, _)| it.draft.id == step.draft.id);
            its.map(|(_, its)| shared(lines, its)).sum::<u32>()
        };
        let most = known.iter().map(|(step, _)| (wrote(step), *step));
        // The first one of those that wrote as much.
        let most = most.min_by_key(|(count, _)| Reverse(*count));
        let nearest = || known.iter().min_by_key(|(_, its)| between(lines, its));
        let (step, reason) = match most {
            Some((1.., step)) => (step, AuthorReason::WroteTheLines),
            _ => match nearest() {
                Some((step, _)) => (*step, AuthorReason::ChangedTheFile),
                None => (self.last_writer()?, AuthorReason::WorkedLast),
            },
        };
        Some(Author {
            step: step.draft.id.clone(),
            reason,
        })
    }

    /// Whoever was the last to change something in the branch.
    pub fn last_writer(&self) -> Option<&Step> {
        let done = self.steps.iter().filter_map(|step| {
            let last = step.attempts.last()?;
            Some((last.done_ms, step))
        });
        done.max_by_key(|(done_ms, _)| *done_ms)
            .map(|(_, step)| step)
    }
}

/// How many lines are in both.
fn shared(one: &Range<u32>, other: &Range<u32>) -> u32 {
    let end = one.end.min(other.end);
    end.saturating_sub(one.start.max(other.start))
}

/// How many lines are between them.
fn between(one: &Range<u32>, other: &Range<u32>) -> u32 {
    let after = other.start.saturating_sub(one.end);
    after.max(one.start.saturating_sub(other.end))
}

/// A plan from before there were attempts has the last commit of each step instead.
pub(super) fn attempts_or_commit<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Attempt>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Attempts(Vec<Attempt>),
        Commit(Option<String>),
    }
    Ok(match Saved::deserialize(deserializer)? {
        Saved::Attempts(attempts) => attempts,
        Saved::Commit(commit) => {
            let attempt = |commit| Attempt {
                commit: Some(commit),
                ..Attempt::default()
            };
            commit.map(attempt).into_iter().collect()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrote(id: &str, commits: &[&str], done_ms: u64) -> Step {
        let attempt = |commit: &&str| Attempt {
            commit: Some((*commit).to_owned()),
            done_ms,
            ..Attempt::default()
        };
        let draft = StepDraft {
            id: StepId(id.into()),
            title: id.into(),
            task: String::new(),
            who: AgentChoice::saved("writer"),
            kind: StepKind::Write { check: None },
            after: Vec::new(),
        };
        Step {
            attempts: commits.iter().map(attempt).collect(),
            ..Step::new(draft)
        }
    }

    fn branch(steps: Vec<Step>) -> Branch {
        let draft = BranchDraft {
            id: BranchId("a".into()),
            title: String::new(),
            goal: String::new(),
            staffing: None,
            manager: None,
            steps: Vec::new(),
            after: Vec::new(),
            from: Base::Project,
            limit: 1,
        };
        Branch {
            steps,
            ..Branch::new(draft)
        }
    }

    fn blamed(lines: Range<u32>, commit: &str) -> Blamed {
        Blamed {
            lines,
            commit: commit.into(),
        }
    }

    #[test]
    fn a_later_change_without_a_screen_makes_the_last_picture_old() {
        let mut work = branch(vec![wrote("first", &["abc"], 3)]);
        let screen = BranchScreen {
            who: None,
            step: StepId("first".into()),
            commit: Some("abc".into()),
            done_ms: 3,
            file: "first.json".into(),
            changes: Default::default(),
            joined: false,
        };
        work.screens.push(screen.clone());
        assert_eq!(work.current_screen(), Some(&screen));
        work.steps.push(wrote("second", &["def"], 4));
        assert_eq!(work.current_screen(), None);
        work.screens.push(BranchScreen {
            joined: true,
            done_ms: 5,
            ..screen
        });
        assert_eq!(work.current_screen(), None);
    }

    #[test]
    fn a_comment_goes_to_whoever_wrote_the_lines() {
        let branch = branch(vec![
            wrote("icons", &["a1", "a2"], 10),
            wrote("runner", &["b1"], 20),
            wrote("nothing", &[], 30),
        ]);
        let file = [
            blamed(0..10, "a1"),
            blamed(10..12, "b1"),
            blamed(12..30, "before"),
            blamed(30..40, "a2"),
        ];
        let asked = |lines: Range<u32>, file: &[Blamed]| {
            let author = branch.author_of(&lines, file).expect("somebody");
            (author.step.0, author.reason)
        };
        use AuthorReason::*;
        assert_eq!(asked(3..4, &file), ("icons".into(), WroteTheLines));
        assert_eq!(asked(10..11, &file), ("runner".into(), WroteTheLines));
        // Its second attempt is its own as well.
        assert_eq!(asked(35..36, &file), ("icons".into(), WroteTheLines));
        // Whoever wrote most of what was chosen.
        assert_eq!(asked(9..12, &file), ("runner".into(), WroteTheLines));
        // Lines that nobody touched, near to those of the runner.
        assert_eq!(asked(14..15, &file), ("runner".into(), ChangedTheFile));
        assert_eq!(asked(28..29, &file), ("icons".into(), ChangedTheFile));
        // A file that nobody touched.
        let other = [blamed(0..9, "before")];
        assert_eq!(asked(1..2, &other), ("runner".into(), WorkedLast));
    }

    #[test]
    fn a_plan_from_before_still_says_who_wrote_what() {
        let step = wrote("icons", &["a1"], 0);
        let mut saved = serde_json::to_value(&step).expect("json");
        let fields = saved.as_object_mut().expect("an object");
        fields.remove("attempts");
        fields.insert("commit".into(), "a1".into());
        let read: Step = serde_json::from_value(saved.clone()).expect("a step");
        assert_eq!(read, step);

        saved["commit"] = serde_json::Value::Null;
        let read: Step = serde_json::from_value(saved).expect("a step");
        assert_eq!(read.attempts, []);
    }
}
