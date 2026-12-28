//! A plan is one source of evidence and Git is another. Even a dropped step can
//! be in HEAD, and the answer to an earlier attempt may describe different code.

use agent_hub_client::{
    Branch, FoundBy, History, HistoryAnswer, HistoryEntry, LiteralHistory, Step, StepKind,
};
use anyhow::{Result, bail};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use super::past::{Moment, What};
use super::{Caller, Core, SavedPlan};
use crate::facts::{Facts, TakenOut};

mod answers;
mod commands;
mod recap;
mod words;

pub(crate) use answers::{answer_files, append_answers, matches_answer};
pub(super) use words::day;

pub(crate) enum Evidence {
    None,
    Line {
        commit: String,
        subject: String,
        text: String,
    },
    Literal(LiteralHistory),
    Missing(String),
}

struct Job<'a> {
    saved: &'a SavedPlan,
    branch: &'a Branch,
    step: &'a Step,
}

impl Core {
    /// The project, the folder of the caller, and where the project is.
    pub(crate) fn history_place(&mut self, caller: &Caller) -> Result<(String, PathBuf, PathBuf)> {
        let (directory, project) = self.place_of(caller, None)?;
        if let Caller::Agent(address) = caller
            && let Some((plan, _)) = self.plan_of_seat(address)
            && let Some(saved) = self.plans.get(&plan)
        {
            // A reviewer can be working in a plain copy, without a repository of its own.
            let folder = if saved.plan.project == project.id() {
                directory
            } else {
                saved.root.clone()
            };
            return Ok((saved.plan.project.clone(), folder, saved.root.clone()));
        }
        Ok((
            project.id().to_owned(),
            directory,
            project.root().to_owned(),
        ))
    }

    pub(crate) fn check_history(&self, request: &History) -> Result<()> {
        match request {
            History::Line { file, .. } | History::File { file } => {
                if matches!(request, History::Line { line: 0, .. })
                    || file.is_empty()
                    || file.contains('\0')
                    || Path::new(file)
                        .components()
                        .any(|part| !matches!(part, Component::Normal(_)))
                {
                    bail!("Give a project-relative file. Lines in HEAD start at 1.");
                }
            }
            History::Search { query }
                if query.trim().is_empty() || query.len() > 512 || query.contains(['\0', '\n']) =>
            {
                bail!("Give a word or a single line of text up to 512 bytes.");
            }
            _ => {}
        }
        Ok(())
    }

    /// `facts`: what is known about the project, one on a line.
    pub(crate) fn history(
        &self,
        project: &str,
        request: &History,
        evidence: Evidence,
        facts: Facts,
    ) -> HistoryAnswer {
        answer(self.plans_in(project), request, evidence, facts)
    }

    /// None if there never was a plan.
    pub(crate) fn recent_work(&self, project: &str) -> Option<String> {
        self.plans_in(project).next()?;
        let request = History::Recent {};
        Some(
            answer(
                self.plans_in(project),
                &request,
                Evidence::None,
                Facts::new("", &TakenOut::none()),
            )
            .text,
        )
    }

    /// The newest first.
    fn plans_in(&self, project: &str) -> impl Iterator<Item = &SavedPlan> {
        self.plans
            .values()
            .rev()
            .filter(move |p| p.plan.project == project && !p.is_try_out)
    }
}

fn answer<'a>(
    plans: impl Iterator<Item = &'a SavedPlan>,
    request: &History,
    evidence: Evidence,
    facts: Facts,
) -> HistoryAnswer {
    let plans = plans.collect::<Vec<_>>();
    let jobs = plans.iter().flat_map(|saved| {
        saved.plan.branches.iter().flat_map(move |branch| {
            branch.steps.iter().map(move |step| Job {
                saved,
                branch,
                step,
            })
        })
    });
    let mut lines = Vec::new();
    let mut entries = Vec::new();
    let mut origin = None;
    let mut matches = Vec::new();
    let mut hint = "";
    let full = matches!(request, History::Detail { .. });
    match request {
        History::File { .. } => {}
        History::Detail { id } if id.starts_with("answer-") => {}
        History::Recent {} => {
            words::recent(&plans, &mut lines);
            let mut recent = jobs
                .filter(|job| job.report().is_some())
                .collect::<Vec<_>>();
            if !recent.is_empty() {
                lines.push("Recent jobs:".into());
            }
            recent.sort_by_key(|job| std::cmp::Reverse(job.when_ms()));
            matches.extend(recent.into_iter().take(5).map(|job| (job, FoundBy::Recent)));
        }
        History::Detail { id } => {
            if let Some(job) = jobs.into_iter().find(|job| job.id() == *id) {
                matches.push((job, FoundBy::Id));
            } else {
                lines.push(
                    "Unknown job. Search this project by query and use a returned id.".into(),
                );
            }
        }
        History::Line { file, line } => {
            if let Evidence::Line {
                commit,
                subject,
                text,
            } = &evidence
            {
                lines.push(format!("HEAD {file}:{line} ← {}", words::short(commit)));
                hint = text;
                origin = Some(commit.clone());
                let mut candidates = Vec::new();
                for job in jobs {
                    if job
                        .step
                        .attempts
                        .iter()
                        .any(|a| a.commit.as_ref() == Some(commit))
                    {
                        matches.push((job, FoundBy::Commit));
                    } else if !subject.is_empty()
                        && job.step.draft.title == *subject
                        && matches!(job.step.draft.kind, StepKind::Write { .. })
                        && (job.report().is_some() || job.step.commit().is_some())
                    {
                        candidates.push((job, FoundBy::Subject));
                    }
                }
                if matches.is_empty() && !candidates.is_empty() {
                    lines.push(
                        "Possible job, by its title only. No step records this commit.".into(),
                    );
                    matches = candidates;
                }
                if !subject.is_empty()
                    && !matches
                        .iter()
                        .any(|(job, _)| job.step.draft.title == *subject)
                {
                    lines.push(format!("Git subject: {}", words::clip(subject, 90)));
                }
                if matches.is_empty() {
                    lines.push("Unknown job. No step records this commit.".into());
                } else if matches.len() > 1 {
                    lines.push("Several jobs match. Which one is responsible is unknown.".into());
                }
            } else if !matches!(evidence, Evidence::Missing(_)) {
                lines.push("Unknown. No Git blame for this line.".into());
            }
        }
        History::Search { query } => {
            hint = query.trim();
            let query = hint.to_lowercase();
            let terms = words::tokens(&query);
            let mut ranked = jobs
                .filter_map(|job| Some((job.score(&query, &terms)?, job)))
                .collect::<Vec<_>>();
            ranked.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
            matches.extend(
                ranked
                    .into_iter()
                    .take(5)
                    .map(|(_, job)| (job, FoundBy::Words)),
            );
            if let Evidence::Literal(result) = &evidence {
                let status = if result.present { "present" } else { "absent" };
                lines.push(format!(
                    "Exact text {status} in HEAD {}.",
                    words::short(&result.head)
                ));
                if result.changes.is_empty() {
                    lines.push("Unknown when it appeared. No non-merge change found.".into());
                }
                for change in &result.changes {
                    let what = match (change.before, change.after) {
                        (false, true) => "appeared",
                        (true, false) => "disappeared",
                        _ => "changed",
                    };
                    lines.push(format!("{} · {what}", words::short(&change.commit)));
                }
            }
            if matches.is_empty() && lines.is_empty() && matches!(evidence, Evidence::None) {
                lines.push("Unknown. No matching job or recorded change to that text.".into());
            }
        }
    }
    if let Evidence::Missing(reason) = &evidence {
        lines.push(format!("Unknown from Git. {reason}"));
    }
    if !matches!(request, History::Recent {} | History::File { .. })
        && !matches!(request, History::Detail { id } if id.starts_with("answer-"))
    {
        let query = matches!(request, History::Search { .. }).then_some(hint);
        let job = matches.first().map(|(job, _)| job.words());
        let about = format!("{hint} {}", job.unwrap_or_default());
        lines.extend(words::known(facts, query, &about));
    }
    for (index, (job, found_by)) in matches.into_iter().take(5).enumerate() {
        let title = job.step.draft.title.clone();
        lines.push(job.heading());
        if index == 0 && !matches!(request, History::Recent {}) {
            job.describe(&mut lines, hint, full, origin.as_deref());
        }
        entries.push(HistoryEntry {
            plan: job.saved.plan.id,
            branch: job.branch.id.clone(),
            step: job.step.draft.id.clone(),
            title,
            found_by,
        });
    }
    let text = lines.join("\n");
    let text = if full { text } else { words::brief(&text) };
    HistoryAnswer {
        text,
        entries,
        origin,
        literal: match evidence {
            Evidence::Literal(result) => Some(result),
            _ => None,
        },
    }
}

impl Job<'_> {
    fn id(&self) -> String {
        format!(
            "{}/{}/{}",
            self.saved.plan.id, self.branch.id, self.step.draft.id
        )
    }

    fn report(&self) -> Option<&str> {
        self.step.state.answer().filter(|s| !s.is_empty())
    }

    /// When it was handed in. Plans from before there were attempts do not say that.
    fn when_ms(&self) -> u64 {
        let last = self.step.attempts.last().map(|attempt| attempt.done_ms);
        last.filter(|at_ms| *at_ms > 0)
            .unwrap_or(self.saved.plan.proposed_ms)
    }

    fn words(&self) -> String {
        let draft = &self.step.draft;
        let report = self.report().unwrap_or_default();
        [&draft.title, &draft.task, &self.branch.goal, report].join(" ")
    }

    fn moments(&self) -> impl DoubleEndedIterator<Item = &Moment> {
        self.saved.past.iter().filter(|m| {
            m.branch.as_ref().is_none_or(|b| *b == self.branch.id)
                && m.step.as_ref().is_none_or(|s| *s == self.step.draft.id)
        })
    }

    /// Without what was said about a different task that the step had before.
    fn moments_of_now(&self) -> Vec<&Moment> {
        let all = self.moments().collect::<Vec<_>>();
        let replaced = all.iter().rposition(|m| matches!(m.what, What::Replaced));
        let is_of_now = |index: usize, moment: &Moment| {
            moment.step.is_none() || replaced.is_none_or(|replaced| index > replaced)
        };
        let all = all.into_iter().enumerate();
        all.filter(|(index, moment)| is_of_now(*index, moment))
            .map(|(_, moment)| moment)
            .collect()
    }

    fn score(&self, query: &str, terms: &BTreeSet<String>) -> Option<usize> {
        let score = |s: &str, weight| {
            if s.to_lowercase().contains(query) {
                Some(100 + weight)
            } else if terms.len() >= 2 && terms.is_subset(&words::tokens(s)) {
                Some(weight)
            } else {
                None
            }
        };
        let draft = &self.step.draft;
        let user = self
            .moments_of_now()
            .into_iter()
            .filter_map(|m| match &m.what {
                What::Said { text, .. } => score(text, 100),
                What::Quoted { text } => score(text, 97),
                _ => None,
            })
            .max();
        let best = [
            user,
            score(&draft.title, 95),
            score(&self.branch.title, 90),
            self.report().and_then(|s| score(s, 80)),
            score(&draft.task, 60),
            score(&self.branch.goal, 50),
            score(&self.saved.plan.title, 40),
        ]
        .into_iter()
        .flatten()
        .max()?;
        Some(best + usize::from(self.report().is_some()))
    }
}
