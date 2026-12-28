use std::collections::BTreeSet;

use agent_files::Fact;
use agent_hub_client::{BranchState, BranchWait, Plan, PlanState, StepKind, Waiting, WaitingItem};

use crate::facts::Facts;

use super::{Job, Moment, SavedPlan, What, commands};

pub(super) fn clip(text: &str, limit: usize) -> String {
    util::truncate_and_trailoff(text, limit)
}

pub(in crate::core) fn day(at_ms: u64) -> String {
    in_words(at_ms, "%Y-%m-%d")
}

fn minute(at_ms: u64) -> String {
    in_words(at_ms, "%Y-%m-%d %H:%M %:z")
}

/// In the time of the user's computer, as what they and Git say about a day is.
fn in_words(at_ms: u64, format: &str) -> String {
    let time = i64::try_from(at_ms).ok();
    let time = time.and_then(chrono::DateTime::from_timestamp_millis);
    time.map_or_else(
        || "unknown time".to_owned(),
        |time| {
            time.with_timezone(&chrono::Local)
                .format(format)
                .to_string()
        },
    )
}

pub(super) fn short(commit: &str) -> &str {
    commit.get(..9).unwrap_or(commit)
}

/// There is no tokenizer shared by the CLIs. Keep room for code, punctuation
/// and languages in which a character can cost several tokens.
pub(super) fn brief(text: &str) -> String {
    let mut budget = 485usize;
    let mut word = 0;
    for (offset, c) in text.char_indices() {
        let cost = if c.is_ascii_lowercase() {
            word += 1;
            usize::from(word > 12 || word % 3 == 1)
        } else {
            word = 0;
            c.len_utf8()
        };
        let Some(left) = budget.checked_sub(cost) else {
            return format!("{}…", text.get(..offset).unwrap_or_default().trim_end());
        };
        budget = left;
    }
    text.to_owned()
}

pub(super) fn tokens(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.len() > 2)
        .map(str::to_lowercase)
        .collect()
}

/// The facts about the project that have to do with the question, what the user decided
/// first. The reason for something is often no part of the job that did it.
pub(super) fn known(facts: Facts, query: Option<&str>, about: &str) -> Vec<String> {
    // Short words are in every text.
    let telling = |text: &str| {
        let words = tokens(text).into_iter();
        words
            .filter(|word| word.chars().count() > 3)
            .collect::<BTreeSet<_>>()
    };
    let about = telling(about);
    let query = query.map(str::to_lowercase);
    let asked = query.as_deref().map(tokens).unwrap_or_default();
    let mut found = facts
        .lines()
        .map(|(line, note)| (line.trim().trim_start_matches("- "), note))
        .filter(|(fact, _)| {
            let words = telling(fact);
            let shared = words.intersection(&about).count();
            let is_asked = query
                .as_ref()
                .is_some_and(|query| fact.to_lowercase().contains(query))
                || (!asked.is_empty() && asked.is_subset(&tokens(fact)));
            is_asked || (shared >= 2 && shared * 3 >= words.len())
        })
        .collect::<Vec<_>>();
    // The later one counts if two of them differ.
    found.reverse();
    found.sort_by_key(|(fact, _)| !Fact::on(fact).is_decided());
    let found = found.into_iter().take(2);
    found
        .map(|(fact, note)| {
            let note = note.map(|note| format!(" ({note})")).unwrap_or_default();
            format!("Known in this project: {}{note}", clip(fact, 220))
        })
        .collect()
}

fn excerpt(text: &str, hint: &str) -> String {
    let lead = clip(text, 420);
    if lead == text || hint.is_empty() {
        return lead;
    }
    let wanted = tokens(hint);
    let passages = text
        .lines()
        .flat_map(|line| line.split_inclusive(". "))
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut best = 0;
    let mut extra = "";
    for passage in passages {
        let score = tokens(passage).intersection(&wanted).count();
        if score > best && !lead.contains(passage) {
            best = score;
            extra = passage;
        }
    }
    if extra.is_empty() {
        return lead;
    }
    // A sentence crossing the cut belongs in the lead once, including its ending.
    if let Some((before, _)) = text.split_once(extra)
        && before.chars().count() < 420
    {
        if let Some((opening, _)) = before.split_once("\n\n")
            && opening.chars().count() >= 160
        {
            return format!("{opening}\n… {}", clip(extra, 380));
        }
        return clip(&format!("{before}{extra}"), 700);
    }
    format!("{lead}\n… {}", clip(extra, 280))
}

fn active_plan(plan: &Plan, waiting: &[Waiting<'_>]) -> String {
    let mut parts = vec![format!("{} {}", plan.id, clip(&plan.title, 36))];
    if waiting.is_empty() {
        parts.push("running".into());
    }
    for item in waiting {
        match item.what {
            WaitingItem::Approval(_) => parts.push("approve plan".into()),
            WaitingItem::Change(_) => parts.push("review change".into()),
            _ => {}
        }
    }
    for (reason, one, many, what) in [
        (BranchWait::Read, "branch", "branches", "to read"),
        (BranchWait::Merge, "branch", "branches", "to merge"),
        (BranchWait::Refused, "merge", "merges", "refused"),
        (BranchWait::Failed, "branch", "branches", "failed"),
    ] {
        let count = waiting
            .iter()
            .filter(|item| matches!(item.what, WaitingItem::Branch(_, _, why) if why == reason))
            .count();
        match count {
            0 => {}
            1 => parts.push(format!("1 {one} {what}")),
            _ => parts.push(format!("{count} {many} {what}")),
        }
    }
    parts.join(" · ")
}

pub(super) fn recent(plans: &[&SavedPlan], lines: &mut Vec<String>) {
    if plans.is_empty() {
        lines.push("No plans recorded in this project.".into());
        return;
    }
    let mut active = plans
        .iter()
        .filter(|s| s.plan.state.is_open())
        .map(|saved| (&saved.plan, saved.plan.waiting()))
        .collect::<Vec<_>>();
    lines.push(if active.is_empty() {
        "No active plans.".to_owned()
    } else {
        // Keep the newest-first order of plans with nothing for the user.
        active.sort_by(
            |(_, left), (_, right)| match (left.first(), right.first()) {
                (Some(left), Some(right)) => left.by_age(right),
                _ => left.is_empty().cmp(&right.is_empty()),
            },
        );
        let shown = active
            .iter()
            .take(3)
            .map(|(plan, waiting)| active_plan(plan, waiting))
            .collect::<Vec<_>>();
        let more = match active.len() - shown.len() {
            0 => String::new(),
            count => format!(" (+{count} more)"),
        };
        format!("Active: {}{more}", shown.join(", "))
    });
    let mut moments = plans
        .iter()
        .flat_map(|s| s.past.iter().map(move |m| (s.plan.id, m)))
        .collect::<Vec<_>>();
    moments.sort_by_key(|(_, m)| std::cmp::Reverse(m.at_ms));
    for (id, m) in moments
        .iter()
        .filter(|(_, m)| !matches!(m.what, What::Passed { .. }))
        .take(3)
    {
        lines.push(format!("Plan {id} · {}", clip(&describe(m), 105)));
    }
    let check = moments
        .iter()
        .find(|(_, m)| matches!(m.what, What::Passed { .. }));
    lines.push(match check {
        Some((id, m)) => format!(
            "Latest recorded check · plan {id} · {}",
            clip(&describe(m), 150)
        ),
        None => "Checks unknown. No result tied to a commit.".into(),
    });
    lines.extend(commands::usual(plans));
}

impl Job<'_> {
    pub(super) fn heading(&self) -> String {
        let state = match self.branch.state {
            BranchState::Waiting => "waiting",
            BranchState::Working => "working",
            BranchState::Ready { .. } => "ready",
            BranchState::Merged { .. } => "merged",
            BranchState::Finished { .. } => "closed",
            BranchState::Dropped => "dropped",
            BranchState::Failed { .. } => "failed",
        };
        let stopped = if self.saved.plan.state == PlanState::Cancelled {
            "cancelled, "
        } else {
            ""
        };
        format!(
            "{} · {} [{stopped}{state}, {}]",
            self.id(),
            clip(&self.step.draft.title, 75),
            day(self.when_ms())
        )
    }

    pub(super) fn describe(
        &self,
        lines: &mut Vec<String>,
        hint: &str,
        full: bool,
        origin: Option<&str>,
    ) {
        let plan = &self.saved.plan;
        let revision = |s: &str| {
            if full {
                s.to_owned()
            } else {
                short(s).to_owned()
            }
        };
        if full {
            let by = self.saved.first_by.as_ref().unwrap_or(&plan.by);
            lines.push(format!(
                "Proposed by {} · {}\nBranch goal: {}\nAssigned task: {}",
                by.name, plan.title, self.branch.goal, self.step.draft.task
            ));
            if let StepKind::Write { check: Some(check) } = &self.step.draft.kind {
                lines.push(format!("Requested check: {check}"));
            }
            for sha in self.step.attempts.iter().filter_map(|a| a.commit.as_ref()) {
                lines.push(format!("Step commit: {sha}"));
            }
        } else if let Some(sha) = self.step.commit()
            && origin != Some(sha)
        {
            lines.push(format!("Latest step commit: {}", revision(sha)));
        }
        if let BranchState::Merged {
            commit: Some(sha),
            into,
            ..
        } = &self.branch.state
        {
            let target = into.as_deref().unwrap_or("unknown target");
            lines.push(format!("Merged into {target} at {}", revision(sha)));
        }
        if self.saved.plan.state == PlanState::Cancelled
            || self.branch.state == BranchState::Dropped
        {
            lines.push("Reason for stopping unknown. None attached to the decision.".into());
        }
        if !full && self.saved.past.is_empty() {
            lines.push("User's words and check results unknown.".into());
        } else {
            self.evidence(lines, hint, full, origin);
        }
        if let Some(report) = self.report() {
            let excerpt = if full {
                report.to_owned()
            } else {
                excerpt(report, hint)
            };
            lines.push(format!("Agent report: {excerpt}"));
        } else {
            lines.push("No saved hand-in for this step.".into());
        }
    }

    fn evidence(&self, lines: &mut Vec<String>, hint: &str, full: bool, origin: Option<&str>) {
        let said = |m: &&Moment| matches!(m.what, What::Said { .. });
        let quoted = |m: &&Moment| matches!(m.what, What::Quoted { .. });
        if full {
            let moments = self.moments();
            lines.extend(moments.map(|m| format!("{} · {}", minute(m.at_ms), describe(m))));
        } else {
            let needle = hint.to_lowercase();
            let of_now = self.moments_of_now();
            let latest = || of_now.iter().rev().copied();
            let matching = latest().find(|m| {
                matches!(&m.what, What::Said { text, .. } if text.to_lowercase().contains(&needle))
            });
            if let Some(m) = matching.or_else(|| latest().find(said)) {
                lines.push(clip(&describe(m), 140));
            } else if let Some(m) = latest().find(quoted) {
                lines.push(clip(&describe(m), 260));
            } else if self.moments().any(|m| said(&m)) {
                lines.push("Earlier notes are about a different task. Use id to see them.".into());
            }
        }
        if !self.moments().any(|m| said(&m) || quoted(&m)) {
            lines.push("User's words unknown.".into());
        }
        let check = self.moments().rev().find_map(|m| match &m.what {
            What::Passed { check, commit }
                if Some(commit.as_str()) == origin.or_else(|| self.step.commit()) =>
            {
                Some((commit, check))
            }
            _ => None,
        });
        if !full {
            if let Some((commit, check)) = check {
                lines.push(format!(
                    "Check passed on {}: {}",
                    short(commit),
                    clip(check, 100)
                ));
            } else {
                lines.push("No check recorded for this revision.".into());
            }
        }
        if let BranchState::Merged { commit, .. } = &self.branch.state {
            let checked = self.moments().rev().find_map(|m| match &m.what {
                What::Merged {
                    commit: saved,
                    is_checked,
                } if saved == commit => Some(*is_checked),
                _ => None,
            });
            match checked {
                None if full => {
                    lines.push("Merge checks unknown. No result tied to the merge.".into())
                }
                None => lines.push("Merge checks unknown.".into()),
                Some(true) if !full => lines.push("Checks passed on the merge.".into()),
                Some(false) if !full && commit.is_some() => {
                    lines.push("Merge without a confirmed check.".into())
                }
                _ => {}
            }
        }
    }
}

fn describe(m: &Moment) -> String {
    match &m.what {
        What::Said { text, about } => {
            let place = about
                .as_ref()
                .map(|s| format!(" about {s}"))
                .unwrap_or_default();
            let scope = match (&m.branch, &m.step) {
                (_, Some(step)) => format!("step {step}"),
                (Some(branch), None) => format!("branch {branch}"),
                (None, None) => "plan".into(),
            };
            format!("{scope} · User said{place}: {text:?}")
        }
        What::Quoted { text } => format!("The user asked, as quoted by the planner: {text:?}"),
        What::Passed { check, commit } => format!("Check passed on {commit}: {check}"),
        What::Merged { commit: None, .. } => "Nothing new to merge.".into(),
        What::Merged {
            commit: Some(commit),
            is_checked,
        } => {
            let result = if *is_checked {
                "checks passed on it"
            } else {
                "without a confirmed check"
            };
            format!("Merged at {commit}, {result}.")
        }
        What::Replaced => "This step got a different task. What is above was about another.".into(),
        What::Approved => "Approved the plan or its change.".into(),
        What::ChangeDiscarded => "Discarded the proposed change.".into(),
        What::Stopped => "Stopped the plan.".into(),
        What::Accepted => "Accepted this step as it was.".into(),
        What::Closed => "Closed the branch.".into(),
        What::Dropped => "Dropped the branch.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_keeps_the_end_of_a_matching_sentence_once() {
        let report = format!(
            "{}\n\n**Cause:** \nIn mail.rs the receiver {} dropped the last letter.",
            "Here is what changed. ".repeat(10),
            "sometimes ".repeat(22),
        );
        let summary = excerpt(&report, "receiver");
        assert!(summary.starts_with("Here is what changed."));
        assert_eq!(summary.matches("receiver").count(), 1);
        assert!(summary.ends_with("last letter."), "{summary}");
    }

    #[test]
    fn history_cuts_long_identifiers_and_multibyte_text_at_a_character_boundary() {
        for text in ["界".repeat(800), "x".repeat(3000), "2A5b".repeat(500)] {
            let result = brief(&text);
            assert!(result.len() < 500);
            assert!(result.ends_with('…'));
        }
    }
}
