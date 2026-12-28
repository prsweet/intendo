//! Comments of the user on what is in a branch. They go straight to whoever did the work,
//! and the branch is ready again by itself once that is done. No manager has to read or
//! decide anything for it, which would cost more than most corrections do.

use std::collections::BTreeMap;

use agent_hub_client::{
    BranchId, BranchState, ChatChoice, Comment, Correction, Plan, PlanState, SendComments, StepId,
    comments_in_words,
};
use anyhow::{Context as _, Result, bail};

use super::Core;
use super::past::What;
use super::records::{BranchRecord, SavedPlan, is_done};
use super::returns::go_back;

const COMMENT_IDS_KEPT: usize = 512;

impl Core {
    pub fn send_comments(&mut self, sent: SendComments, now_ms: u64) -> Result<Plan> {
        let SendComments {
            plan,
            branch: id,
            mut comments,
            chats,
        } = sent;
        if comments.is_empty() {
            bail!("there are no comments");
        }
        let running = self.plan(plan)?;
        // The reply can be lost even if the work has since finished or been merged.
        let record = self.plans.get(&plan).and_then(|saved| saved.record(&id));
        let mut ids = Vec::new();
        comments.retain(|comment| {
            if comment.id.is_empty() {
                return true;
            }
            if record.is_some_and(|it| it.comment_ids.contains(&comment.id))
                || ids.contains(&comment.id)
            {
                return false;
            }
            ids.push(comment.id.clone());
            true
        });
        if comments.is_empty() {
            return Ok(running.clone());
        }
        if running.state != PlanState::Running {
            bail!("plan {plan} is not running");
        }
        let branch = running.branch(&id);
        let branch = branch.with_context(|| format!("there is no branch {id}"))?;
        if branch.state.is_over() {
            bail!("{id} is closed already");
        }
        if branch.is_merging() {
            bail!("{id} is being merged");
        }
        let mut by_step = BTreeMap::<StepId, Vec<Comment>>::new();
        for comment in comments {
            let step = branch.step(&comment.step);
            let step =
                step.with_context(|| format!("there is no step {} in {id}", comment.step))?;
            if !step.can_be_corrected() {
                bail!("{} has not changed anything in {id} yet", comment.step);
            }
            if comment.text.trim().is_empty() {
                bail!("a comment is empty");
            }
            by_step
                .entry(comment.step.clone())
                .or_default()
                .push(comment);
        }
        let project = running.project.clone();
        let said = by_step.iter().map(|(step, comments)| {
            let texts = comments.iter().map(|it| format!("\"{}\"", it.text.trim()));
            format!("`{step}`: {}", texts.collect::<Vec<_>>().join(", "))
        });
        let said = said.collect::<Vec<_>>().join("; ");
        self.change_plan_of(plan, |core, saved| {
            let from = saved.past.len();
            if let Some((branch, record)) = saved.branch_mut(&id) {
                for step in branch.steps.iter().filter(|step| is_done(step)) {
                    if let Some(record) = record.steps.get_mut(&step.draft.id) {
                        record.comments_from = from;
                    }
                }
            }
            for (step, comments) in &by_step {
                let chosen = chats.get(step).copied();
                take_comments(core, saved, &id, step, comments, chosen, now_ms)?;
            }
            begin_correction(saved, &id, by_step.into_keys(), ids);
            anyhow::Ok(())
        })
        .context("that plan is gone")??;
        self.user_did(
            &project,
            format!(
                "The user commented on `{id}`, which went straight to whoever did it. There is \
                 nothing for you to do about it. {said}."
            ),
        );
        self.advance(now_ms);
        Ok(self.plan(plan)?.clone())
    }

    /// A branch that was ready before the user commented on it is ready again.
    pub(super) fn end_correction(&mut self, saved: &mut SavedPlan, id: &BranchId) {
        let project = saved.plan.project.clone();
        let Some((branch, record)) = saved.branch_mut(id) else {
            return;
        };
        if branch.state != BranchState::Working || !branch.steps.iter().all(is_done) {
            return;
        }
        let Some(corrected) = record.corrected.take() else {
            return;
        };
        let answers = corrected.steps.iter().filter_map(|(step, before)| {
            let answer = branch.step(step)?.state.answer()?;
            let since = answer.strip_prefix(before.as_str());
            let since = since.and_then(|since| since.strip_prefix("\n\n"));
            Some(since.unwrap_or(answer).trim())
        });
        let answers = answers.collect::<Vec<_>>().join("\n\n");
        let summary = corrected.summary;
        branch.state =
            BranchState::ready(format!("{summary}\n\nAfter your comments:\n\n{answers}"));
        // Whoever proposed the plan hears of it with what it hears next, and is not
        // called for this alone.
        record.is_told = true;
        self.user_did(
            &project,
            format!("What the user wanted to be different in `{id}` is done."),
        );
    }
}

impl SavedPlan {
    pub(super) fn show_comments(&self, plan: &mut Plan) {
        for branch in &mut plan.branches {
            if branch.state.is_over() {
                continue;
            }
            for step in &mut branch.steps {
                let Some((_, record)) = self.step(&branch.id, &step.draft.id) else {
                    continue;
                };
                for moment in self.past.iter().skip(record.comments_from) {
                    if moment.branch.as_ref() != Some(&branch.id)
                        || moment.step.as_ref() != Some(&step.draft.id)
                    {
                        continue;
                    }
                    match &moment.what {
                        What::Replaced => step.sent_comments.clear(),
                        What::Said {
                            text,
                            about: Some(_),
                        } => step.sent_comments.push(text.clone()),
                        _ => {}
                    }
                }
            }
        }
    }
}

/// What a branch goes back to after the user's comments.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Corrected {
    /// What was said about it when it was ready.
    pub(super) summary: String,
    /// The steps that had comments, with what they had said until then.
    pub(super) steps: BTreeMap<StepId, String>,
}

fn take_comments(
    core: &Core,
    saved: &mut SavedPlan,
    id: &BranchId,
    step_id: &StepId,
    comments: &[Comment],
    chosen: Option<ChatChoice>,
    now_ms: u64,
) -> Result<()> {
    let letter = format!(
        "The user has read your work and wants this to be different:\n\n{}",
        comments_in_words(comments)
    );
    let known = saved.step(id, step_id);
    let before = known.and_then(|(_, record)| record.correction);
    let chat = chosen.or(before.map(|it| it.chat)).unwrap_or_default();
    // Whoever is at it already does not begin otherwise because of these.
    let has_begun = before.is_some() && known.is_some_and(|(step, _)| step.agent.is_some());
    let expected = known.map(|(step, _)| {
        let plan = core.for_comments(&saved.plan);
        plan.again(id, step).tokens(chat)
    });
    go_back(saved, id, step_id, letter)?;
    for comment in comments {
        saved.keep(now_ms, Some(id), Some(step_id), What::comment(comment));
    }
    if let Some((step, record)) = saved.step_mut(id, step_id) {
        step.returned = 0;
        let correction = record.correction.get_or_insert(Correction {
            sent_ms: now_ms,
            ..Correction::default()
        });
        correction.chat = chat;
        if !has_begun {
            correction.expected = expected.unwrap_or_default();
        }
        correction.comments += comments.len() as u32;
        correction.moved += comments.iter().filter(|it| it.is_moved).count() as u32;
    }
    Ok(())
}

fn begin_correction(
    saved: &mut SavedPlan,
    id: &BranchId,
    steps: impl IntoIterator<Item = StepId>,
    ids: Vec<String>,
) {
    let Some((branch, record)) = saved.branch_mut(id) else {
        return;
    };
    record.comment_ids.extend(ids);
    let excess = record.comment_ids.len().saturating_sub(COMMENT_IDS_KEPT);
    record.comment_ids.drain(..excess);
    if let BranchState::Ready { summary, .. } = &branch.state {
        record.corrected = Some(Corrected {
            summary: summary.clone(),
            steps: BTreeMap::new(),
        });
        branch.state = BranchState::Working;
    }
    if let Some(corrected) = &mut record.corrected {
        for step in steps {
            let said = record.steps.get(&step).map(|it| it.talk.said.join("\n\n"));
            corrected
                .steps
                .entry(step)
                .or_insert(said.unwrap_or_default());
        }
    }
}

impl BranchRecord {
    /// Whether what goes on in the branch needs nobody to lead it.
    pub(super) fn is_corrected(&self) -> bool {
        self.corrected.is_some()
    }
}
