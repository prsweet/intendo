//! What the agents of a plan are told, in words. It is put together when it can be
//! typed, so nobody hears of something that is no longer true.

use agent_hub_client::{
    Branch, BranchId, BranchState, PlanId, Seat, Step, StepId, StepKind, StepState, Tool,
};

use anyhow::Result;

use super::effects::Effect;
use super::records::{SavedPlan, is_done, plan_of, reviewed_by};
use super::{Caller, Core};

const UNHEARD_LIMIT: usize = 20;

#[derive(Debug, Default)]
pub(super) struct News {
    pub(super) parts: Vec<String>,
    pub(super) told: Vec<Told>,
}

/// What somebody knows once a part of the news has reached them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Told {
    First(Seat),
    /// The oldest letters to a seat.
    Letters(Seat, usize),
    /// The oldest letters to whoever proposed a plan.
    ProposerLetters(PlanId, usize),
    Question(Seat),
    StepEnd(PlanId, BranchId, StepId),
    BranchEnd(PlanId, BranchId),
    /// The oldest of what the user did in a project.
    UserDid(String, usize),
}

impl News {
    pub(super) fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    fn add(&mut self, part: String, told: Told) {
        self.parts.push(part);
        self.told.push(told);
    }
}

impl Core {
    pub(super) fn news_for(&self, address: &str) -> News {
        let mut news = News::default();
        let mut is_manager = false;
        if let Some(seat) = self.seat_of(address)
            && let Some(saved) = plan_of(&seat).and_then(|plan| self.plans.get(&plan))
        {
            self.news_of_seat(saved, &seat, &mut news);
        }
        is_manager |= self.seat_of(address) == Some(Seat::ProjectManager);
        for (id, saved) in &self.plans {
            if saved.plan.by.address.as_deref() == Some(address) {
                is_manager = true;
                news_above(*id, saved, &mut news);
            }
        }
        // Not a reason to type anything, but it comes first when something is.
        if is_manager
            && !news.is_empty()
            && let Some(terminal) = self.terminals.get(address)
            && let Some(project) = &terminal.project
            && let Some(done) = self.hub.unheard.get(project)
        {
            let line = format!("Since you last heard: {}", done.join(" "));
            news.parts.insert(0, line);
            news.told.push(Told::UserDid(project.clone(), done.len()));
        }
        news
    }

    pub(super) fn user_did(&mut self, project: &str, sentence: String) {
        let unheard = self.hub.unheard.entry(project.to_owned()).or_default();
        unheard.push(sentence);
        // Nobody may be listening for a long time.
        let excess = unheard.len().saturating_sub(UNHEARD_LIMIT);
        unheard.drain(..excess);
        self.effects.push(Effect::SaveHub(self.hub.clone()));
    }

    fn forget_heard(&mut self, project: &str, count: usize) {
        let Some(unheard) = self.hub.unheard.get_mut(project) else {
            return;
        };
        unheard.drain(..count.min(unheard.len()));
        if unheard.is_empty() {
            self.hub.unheard.remove(project);
        }
        self.effects.push(Effect::SaveHub(self.hub.clone()));
    }

    /// What the user did since the project manager last heard, which it has now.
    pub fn hear_user(&mut self, caller: &Caller) -> Result<Vec<String>> {
        self.allow(caller, Tool::ProposePlan)?;
        let (_, project) = self.place_of(caller, None)?;
        let done = self.hub.unheard.get(project.id()).cloned();
        let done = done.unwrap_or_default();
        if !done.is_empty() {
            self.forget_heard(project.id(), done.len());
        }
        Ok(done)
    }

    /// Everything that somebody in this seat has not heard.
    fn news_of_seat(&self, saved: &SavedPlan, seat: &Seat, news: &mut News) {
        let Some(talk) = saved.talk(seat) else {
            return;
        };
        if !talk.has_begun {
            let first = self.first_news(saved, seat);
            news.parts.extend(first.parts);
            news.told.extend(first.told);
            return;
        }
        add_letters(seat, &talk.letters, news);
        if let Seat::BranchManager { branch, .. } = seat {
            news_of_steps(saved, branch, news);
        }
    }

    /// What a new agent in this seat begins with.
    pub(super) fn first_news(&self, saved: &SavedPlan, seat: &Seat) -> News {
        let mut news = News::default();
        let text = match seat {
            Seat::ProjectManager => None,
            Seat::BranchManager { branch, .. } => saved.plan.branch(branch).map(manager_begins),
            Seat::Employee { branch, step, .. } => employee_begins(saved, branch, step),
        };
        let (Some(text), Some(talk)) = (text, saved.talk(seat)) else {
            return news;
        };
        let text = match talk.takes_over {
            true => {
                format!("{text}\n\nSomebody began this before you. You take over what is there.")
            }
            false => text,
        };
        news.add(text, Told::First(seat.clone()));
        add_letters(seat, &talk.letters, &mut news);
        news
    }

    pub(super) fn mark_told(&mut self, address: &str, told: Vec<Told>, turn: u64) {
        for told in told {
            if let Told::UserDid(project, count) = &told {
                self.forget_heard(project, *count);
                continue;
            }
            let plan = match &told {
                Told::First(seat) | Told::Letters(seat, _) | Told::Question(seat) => plan_of(seat),
                Told::ProposerLetters(plan, _)
                | Told::StepEnd(plan, ..)
                | Told::BranchEnd(plan, _) => Some(*plan),
                Told::UserDid(..) => None,
            };
            let Some(plan) = plan else {
                continue;
            };
            self.change_plan_of(plan, |_, saved| match &told {
                Told::First(seat) => {
                    if saved.address_in(seat) == Some(address)
                        && let Some(talk) = saved.talk_mut(seat)
                    {
                        talk.has_begun = true;
                    }
                }
                Told::Letters(seat, count) => {
                    if let Some(talk) = saved.talk_mut(seat) {
                        talk.letters.drain(..(*count).min(talk.letters.len()));
                    }
                }
                Told::ProposerLetters(_, count) => {
                    saved.letters.drain(..(*count).min(saved.letters.len()));
                }
                Told::Question(seat) => {
                    if let Some(question) = saved.talk_mut(seat).and_then(|it| it.question.as_mut())
                    {
                        question.is_told = true;
                        question.turn = turn;
                    }
                }
                Told::StepEnd(_, branch, step) => {
                    if let Some((_, record)) = saved.step_mut(branch, step) {
                        record.is_told = true;
                    }
                }
                Told::BranchEnd(_, branch) => {
                    if let Some((_, record)) = saved.branch_mut(branch) {
                        record.is_told = true;
                    }
                }
                Told::UserDid(..) => {}
            });
        }
    }

    /// Whether it is the turn of whoever sits there.
    pub(super) fn owes(&self, saved: &SavedPlan, seat: &Seat) -> bool {
        match seat {
            Seat::ProjectManager => false,
            Seat::Employee { branch, step, .. } => {
                saved.step(branch, step).is_some_and(|(step, record)| {
                    step.state == StepState::Working
                        && record.handover.is_none()
                        && record.talk.question.is_none()
                })
            }
            Seat::BranchManager { branch, .. } => {
                let (Some(branch), Some(record)) =
                    (saved.plan.branch(branch), saved.record(branch))
                else {
                    return false;
                };
                let is_asked = record
                    .steps
                    .values()
                    .any(|step| step.talk.question.as_ref().is_some_and(|it| it.is_told));
                let is_moving = branch.steps.iter().any(|step| {
                    matches!(
                        step.state,
                        StepState::Working | StepState::Checking | StepState::InReview { .. }
                    )
                });
                branch.state == BranchState::Working
                    && record.talk.question.is_none()
                    && (is_asked || !is_moving)
            }
        }
    }

    /// Whoever stopped without handing in their work is told once.
    pub(super) fn remind(&mut self, address: &str, now_ms: u64) {
        let Some((plan, seat)) = self.plan_of_seat(address) else {
            return;
        };
        let (Some(saved), Some(terminal)) = (self.plans.get(&plan), self.terminals.get(address))
        else {
            return;
        };
        let is_due = saved
            .talk(&seat)
            .is_some_and(|talk| talk.has_begun && !talk.is_reminded)
            && self.owes(saved, &seat)
            && self.has_tools(address)
            // Whatever stopped it would stop it again.
            && !terminal.has_error();
        if !is_due {
            return;
        }
        let Some(stopped_ms) = self.stopped_ms(terminal, now_ms) else {
            return;
        };
        if now_ms < stopped_ms {
            return self.wake_at(stopped_ms);
        }
        self.change_plan_of(plan, |_, saved| {
            if let Some(talk) = saved.talk_mut(&seat) {
                talk.is_reminded = true;
                talk.letters.push(
                    "You stopped without calling `finish`. Call it with your answer, also if you \
                     could not do all of it, or `ask_manager` if you need something."
                        .into(),
                );
            }
        });
    }
}

fn add_letters(seat: &Seat, letters: &[String], news: &mut News) {
    if !letters.is_empty() {
        news.add(
            letters.join("\n\n"),
            Told::Letters(seat.clone(), letters.len()),
        );
    }
}

/// What a branch manager has not heard about its steps.
fn news_of_steps(saved: &SavedPlan, id: &BranchId, news: &mut News) {
    let (Some(branch), Some(record)) = (saved.plan.branch(id), saved.record(id)) else {
        return;
    };
    for step in &branch.steps {
        let step_id = &step.draft.id;
        let Some(step_record) = record.steps.get(step_id) else {
            continue;
        };
        if let Some(question) = &step_record.talk.question
            && !question.is_told
        {
            news.add(
                format!(
                    "Step `{step_id}` asks:\n{}\n\nAnswer it with `tell`.",
                    question.text
                ),
                Told::Question(saved.employee_seat(id, step_id)),
            );
        }
        if let StepState::Failed { reason } = &step.state
            && !step_record.is_told
        {
            news.add(
                format!("Step `{step_id}` has failed: {reason}"),
                Told::StepEnd(saved.plan.id, id.clone(), step_id.clone()),
            );
        }
    }
    let untold = branch
        .steps
        .iter()
        .filter(|step| {
            record
                .steps
                .get(&step.draft.id)
                .is_some_and(|it| !it.is_told)
        })
        .collect::<Vec<_>>();
    if branch.state == BranchState::Working
        && !untold.is_empty()
        && branch.steps.iter().all(is_done)
    {
        let answers = branch.steps.iter().map(answer_of).collect::<Vec<_>>();
        news.parts.push(format!(
            "All steps are done, and Intendo has committed their work into the branch:\n\n\
             {}\n\nLook at the branch. Then call `finish` with your answer, which the user reads, \
             or plan more steps with `plan_branch`.",
            answers.join("\n\n")
        ));
        news.told.extend(
            untold
                .iter()
                .map(|step| Told::StepEnd(saved.plan.id, id.clone(), step.draft.id.clone())),
        );
    }
}

fn answer_of(step: &Step) -> String {
    format!(
        "`{}`: {}",
        step.draft.id,
        step.state.answer().unwrap_or_default()
    )
}

/// For whoever proposed the plan.
fn news_above(id: PlanId, saved: &SavedPlan, news: &mut News) {
    if !saved.letters.is_empty() {
        news.add(
            saved.letters.join("\n\n"),
            Told::ProposerLetters(id, saved.letters.len()),
        );
    }
    for branch in &saved.plan.branches {
        let Some(record) = saved.record(&branch.id) else {
            continue;
        };
        let name = &branch.id;
        if let Some(question) = &record.talk.question
            && !question.is_told
        {
            news.add(
                format!(
                    "The manager of `{name}` (plan {id}) asks:\n{}\n\nAnswer it with `tell`.",
                    question.text
                ),
                Told::Question(saved.manager_seat(name)),
            );
        }
        match &branch.state {
            BranchState::Ready { summary, .. } if !record.is_told => news.add(
                format!("Branch `{name}` of plan {id} is ready for the user:\n{summary}"),
                Told::BranchEnd(id, name.clone()),
            ),
            BranchState::Failed { reason } if !record.is_told => news.add(
                format!("Branch `{name}` of plan {id} has failed: {reason}"),
                Told::BranchEnd(id, name.clone()),
            ),
            _ => {}
        }
        if branch.manager.is_some() {
            continue;
        }
        for step in &branch.steps {
            let step_id = &step.draft.id;
            let is_untold = record.steps.get(step_id).is_some_and(|it| !it.is_told);
            if let StepState::Failed { reason } = &step.state
                && is_untold
            {
                news.add(
                    format!("Step `{step_id}` of `{name}` in plan {id} has failed: {reason}"),
                    Told::StepEnd(id, name.clone(), step_id.clone()),
                );
            }
        }
    }
}

fn manager_begins(branch: &Branch) -> String {
    let mut text = format!(
        "You manage branch `{}`: {}\n\nGoal: {}\n\nAt most {} of your employees work at once.",
        branch.id, branch.title, branch.goal, branch.limit
    );
    if let Some(staffing) = &branch.staffing {
        text.push_str(&format!("\nWho does the work: {staffing}"));
    }
    if !branch.after.is_empty() {
        let after = branch.after.iter().map(|it| format!("`{it}`"));
        text.push_str(&format!(
            "\nIt builds on {}.",
            after.collect::<Vec<_>>().join(", ")
        ));
    }
    match branch.steps.is_empty() {
        true => text.push_str("\n\nNo steps are planned yet. Plan them with `plan_branch`."),
        false => {
            let steps = branch.steps.iter();
            let steps = steps.map(|step| format!("- `{}`: {}", step.draft.id, step.draft.title));
            text.push_str(&format!(
                "\n\nThese steps are planned and run by themselves:\n{}\n\nYou are told what \
                 happens to them. There is nothing to do until then.",
                steps.collect::<Vec<_>>().join("\n")
            ));
        }
    }
    text
}

fn employee_begins(saved: &SavedPlan, id: &BranchId, step_id: &StepId) -> Option<String> {
    let branch = saved.plan.branch(id)?;
    let step = branch.step(step_id)?;
    let mut text = format!(
        "Your step: {}\n\nThe goal of the branch: {}\n\n{}",
        step.draft.title, branch.goal, step.draft.task
    );
    for before in &step.draft.after {
        if Some(before) != reviewed_by(step)
            && let Some(before) = branch.step(before)
        {
            text.push_str(&format!("\n\nDone before you, {}", answer_of(before)));
        }
    }
    match &step.draft.kind {
        StepKind::Write { check } => {
            if let Some(check) = check {
                text.push_str(&format!(
                    "\n\nThis command has to succeed in your folder. It is run when you \
                     finish, on your work as Intendo committed it: `{check}`"
                ));
            }
            text.push_str(
                "\n\nWhen done, call `finish` with your answer: what you did. Intendo then \
                 commits what is in your folder, so don't commit and don't report it as \
                 uncommitted.",
            );
        }
        StepKind::Review { reviews } => {
            let reviewed = branch.step(reviews)?;
            let base = &branch.place.as_ref()?.git_branch;
            text.push_str(&format!(
                "\n\nYou review step `{reviews}`. Its task was:\n{}\n\nIts answer:\n{}\n\n`git \
                 diff {base}...HEAD` shows what it changed, which Intendo has committed.\n\nCall \
                 `finish` with your answer, which is what you found, and the verdict `good` or \
                 `needs_changes`.",
                reviewed.draft.task,
                reviewed.state.answer().unwrap_or_default()
            ));
            text.push_str(&saved.told_by_manager(id, reviews));
        }
        StepKind::Read => text.push_str("\n\nWhen done, call `finish` with your answer."),
    }
    Some(text)
}
