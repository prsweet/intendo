//! What the agents of a plan hand in, ask and tell.

use std::path::Path;

use agent_files::Fact;
use agent_hub_client::{
    About, AskManager, Asked, BranchScreen, BranchState, Finish, Party, PlanId, Remember, Role,
    Seat, StepId, StepKind, StepState, Tell, Tool, Verdict,
};
use anyhow::{Context as _, Result, bail};

use super::records::{Handover, Needs, Question, SAY_WHAT_IS_NEW, SavedPlan, Stage, is_done};
use super::returns::go_back;
use super::terminals::Activity;
use super::{Caller, Core};

/// Whoever is told a fact pays for it each time, so it has to be short.
const FACT_LENGTH: usize = 400;
/// Everybody who begins on a branch is told all of its notes.
const NOTES_KEPT: usize = 30;

pub(super) fn users_words(words: &str) -> Option<&str> {
    let words = words.trim();
    (!words.is_empty() && !words.eq_ignore_ascii_case("none")).then_some(words)
}

impl Core {
    /// The seat of an agent that is part of a plan, and may use this.
    fn seat_for(&self, caller: &Caller, tool: Tool) -> Result<(agent_hub_client::PlanId, Seat)> {
        let Caller::Agent(address) = caller else {
            bail!("`{}` is for the agents of a plan", tool.name());
        };
        self.plan_of_seat(address)
            .with_context(|| format!("`{}` is for the agents of a plan", tool.name()))
    }

    /// A question ends when its asker goes on without being told anything: the user
    /// answered it in the terminal.
    pub(super) fn notice_answer(&mut self, address: &str) {
        let Some((plan, seat)) = self.plan_of_seat(address) else {
            return;
        };
        let Some(terminal) = self.terminals.get(address) else {
            return;
        };
        let turn = terminal.turn();
        let went_on_alone = terminal.activity() == Activity::Working
            && terminal
                .delivered
                .is_none_or(|delivered| delivered.turn < turn);
        if !went_on_alone {
            return;
        }
        self.change_plan_of(plan, |_, saved| {
            if let Some(talk) = saved.talk_mut(&seat)
                && talk.question.as_ref().is_some_and(|it| it.turn < turn)
            {
                talk.question = None;
            }
        });
    }

    pub fn screen_for(&self, caller: &Caller) -> Option<(PlanId, StepId, String)> {
        let Caller::Agent(address) = caller else {
            return None;
        };
        if !matches!(self.role_of(address)?, Role::Writer | Role::Tester) {
            return None;
        }
        let (plan, Seat::Employee { branch, step, .. }) =
            self.seat_for(caller, Tool::Finish).ok()?
        else {
            return None;
        };
        let author = self.plan(plan).ok()?.branch(&branch)?.step(&step)?;
        Some((plan, step, author.draft.who.name().to_owned()))
    }

    pub fn finish(
        &mut self,
        caller: &Caller,
        finish: Finish,
        screen: Option<BranchScreen>,
        now_ms: u64,
    ) -> Result<()> {
        let (plan, seat) = self.seat_for(caller, Tool::Finish)?;
        let answer = finish.answer.trim().to_owned();
        if answer.is_empty() {
            bail!("the answer is empty: say what you did or found");
        }
        if let Some(written) = self.take_written(caller) {
            bail!(
                "This came in while you worked. See to it first, then call `finish` again.\n\n\
                 {written}"
            );
        }
        self.change_plan_of(plan, |core, saved| {
            // A verdict is one answer, and what comes in may turn it around.
            let judges = match &seat {
                Seat::Employee { branch, step, .. } => saved
                    .step(branch, step)
                    .is_some_and(|(step, _)| step.draft.kind.judges()),
                _ => false,
            };
            let talk = saved.talk_mut(&seat);
            if let Some(talk) = talk.filter(|talk| !talk.letters.is_empty()) {
                if let Caller::Agent(address) = caller
                    && let Some(terminal) = core.terminals.get_mut(address)
                {
                    terminal.unconfirmed_letters = false;
                }
                let letters = talk.letters.join("\n\n");
                talk.has_given(talk.letters.len());
                talk.is_reminded = false;
                talk.question = None;
                let how = match judges {
                    true => "Say all of it again, with this in mind.",
                    false => {
                        talk.keep_said(answer);
                        SAY_WHAT_IS_NEW
                    }
                };
                bail!(
                    "This came in while you worked. Do it as well, then call `finish` again. \
                     {how}\n\n{letters}"
                );
            }
            match &seat {
                Seat::Employee { branch, step, .. } => {
                    let start = core.start_of(saved, branch, step).map(|ticket| ticket.0);
                    finish_step(saved, branch, step, answer, finish.verdict, start, screen)
                }
                Seat::BranchManager { branch, .. } => finish_branch(saved, branch, answer),
                Seat::ProjectManager => bail!("a project manager never finishes"),
            }
        })
        .context("that plan is gone")??;
        self.advance(now_ms);
        Ok(())
    }

    pub fn ask_manager(&mut self, caller: &Caller, ask: AskManager, now_ms: u64) -> Result<Asked> {
        let (plan, seat) = self.seat_for(caller, Tool::AskManager)?;
        let question = ask.question.trim().to_owned();
        if question.is_empty() {
            bail!("the question is empty");
        }
        let Caller::Agent(address) = caller else {
            bail!("only an agent asks its manager");
        };
        let turn = self.terminals.get(address).map_or(0, |it| it.turn());
        let manager = self.change_plan_of(plan, |core, saved| {
            if let Some(talk) = saved.talk_mut(&seat) {
                talk.question = Some(Question {
                    text: question,
                    turn,
                    is_told: false,
                });
            }
            core.manager_of(saved, &seat)
        });
        self.advance(now_ms);
        Ok(Asked {
            manager: manager.context("that plan is gone")?,
        })
    }

    /// From a manager to one that works for it.
    pub fn tell(&mut self, caller: &Caller, tell: Tell, now_ms: u64) -> Result<Party> {
        let Caller::Agent(address) = caller else {
            bail!("`tell` is for managers");
        };
        let message = tell.message.trim();
        if message.is_empty() {
            bail!("the message is empty");
        }
        let from = self.party_of(caller)?.name;
        let targets = self.those_below(address);
        let Some((plan, seat, party)) = targets
            .iter()
            .find(|(_, seat, _)| name_of(seat) == Some(tell.to.as_str()))
            .cloned()
        else {
            let names = targets.iter().filter_map(|(_, seat, _)| name_of(seat));
            bail!(
                "nobody called {} works for you. You can tell: {}",
                tell.to,
                names.collect::<Vec<_>>().join(", ")
            );
        };
        let letter = format!("From {from}:\n{message}");
        self.change_plan_of(plan, |_, saved| {
            if let Seat::Employee { branch, step, .. } = &seat
                && let Some((_, record)) = saved.step_mut(branch, step)
            {
                record.heard.push(message.to_owned());
                if record.handover.is_some() {
                    return go_back(saved, branch, step, letter);
                }
            }
            if let Some(talk) = saved.talk_mut(&seat) {
                talk.question = None;
                talk.letters.push(letter);
            }
            Ok(())
        })
        .context("that plan is gone")??;
        self.advance(now_ms);
        Ok(party)
    }

    /// Who the agent at `address` leads, as they can be told something.
    fn those_below(&self, address: &str) -> Vec<(agent_hub_client::PlanId, Seat, Party)> {
        let above = self.seat_of(address);
        let mut below = Vec::new();
        for (id, saved) in &self.plans {
            for branch in &saved.plan.branches {
                let seats = match &above {
                    Some(Seat::ProjectManager)
                        if saved.plan.by.address.as_deref() == Some(address) =>
                    {
                        vec![saved.manager_seat(&branch.id)]
                    }
                    Some(Seat::BranchManager { plan, branch: mine })
                        if plan == id && *mine == branch.id =>
                    {
                        saved.taken_seats(&branch.id)
                    }
                    _ => continue,
                };
                for seat in seats {
                    let Some(other) = saved.address_in(&seat) else {
                        continue;
                    };
                    if other != address
                        && let Some(terminal) = self.terminals.get(other)
                    {
                        below.push((*id, seat, terminal.party()));
                    }
                }
            }
        }
        below
    }

    /// Keeps a fact about a branch, or takes one back. Any other one is only looked at:
    /// the caller keeps what this returns in a file.
    pub fn remember(
        &mut self,
        caller: &Caller,
        remember: &Remember,
        now_ms: u64,
    ) -> Result<Option<Fact>> {
        // Who decided it is for the caller to say, and not a part of the fact.
        let text = Fact::on(&remember.fact).text;
        if text.is_empty() && remember.instead_of.is_none() {
            bail!("there is nothing to remember");
        }
        if text.contains("(decided by the user") {
            bail!("say who decided it with `users_words`, and not in the fact");
        }
        let length = text.chars().count();
        if length > FACT_LENGTH {
            bail!(
                "that is {length} characters long, and a fact has {FACT_LENGTH} at most. Say it in \
                 one sentence, or keep only what others would get wrong without it"
            );
        }
        let fact = (!text.is_empty()).then(|| match users_words(&remember.users_words) {
            None => Fact::found_out(&text),
            Some(words) => Fact::decided(&text, super::history::day(now_ms), words),
        });
        if remember.about != About::Branch {
            return Ok(fact);
        }
        let seat = match caller {
            Caller::Agent(address) => self.plan_of_seat(address),
            Caller::Editor | Caller::Assistant { .. } => None,
        };
        let leads = matches!(seat, Some((_, Seat::BranchManager { .. })));
        let Some((plan, Seat::BranchManager { branch, .. } | Seat::Employee { branch, .. })) = seat
        else {
            bail!(
                "you are not on a branch. Keep it about the `project` if it holds for everybody, \
                 or tell it to whoever leads the branch"
            );
        };
        // What the user decided is among them.
        if remember.instead_of.is_some() && !leads {
            bail!(
                "only whoever leads the branch takes back what holds on it. Say in your answer \
                 what is not true any more"
            );
        }
        self.change_plan_of(plan, |_, saved| {
            let (branch, _) = saved.branch_mut(&branch).context("your branch is gone")?;
            if let Some(quoted) = &remember.instead_of {
                let notes = branch.notes.iter().map(String::as_str);
                let former = agent_files::meant_by(quoted, notes)?.to_owned();
                branch.notes.retain(|note| *note != former);
            }
            let Some(fact) = fact else { return Ok(None) };
            if !fact.is_new_to(branch.notes.iter().map(String::as_str)) {
                return Ok(Some(fact));
            }
            branch.notes.retain(|note| Fact::on(note).text != fact.text);
            if branch.notes.len() >= NOTES_KEPT {
                bail!(
                    "this branch has {NOTES_KEPT} notes already, which is all that everybody on it \
                     can be told. Say it in your answer instead"
                );
            }
            branch.notes.push(fact.to_string());
            Ok(Some(fact))
        })
        .context("that plan is gone")?
    }
}

/// What a manager calls one that works for it: the branch, or the step.
fn name_of(seat: &Seat) -> Option<&str> {
    match seat {
        Seat::ProjectManager => None,
        Seat::BranchManager { branch, .. } => Some(&branch.0),
        Seat::Employee { step, .. } => Some(&step.0),
    }
}

fn finish_step(
    saved: &mut SavedPlan,
    branch: &agent_hub_client::BranchId,
    id: &agent_hub_client::StepId,
    answer: String,
    verdict: Option<Verdict>,
    start: Option<u64>,
    screen: Option<BranchScreen>,
) -> Result<()> {
    let is_try_out = saved.is_try_out;
    let (step, record) = saved.step_mut(branch, id).context("your step is gone")?;
    match (step.draft.kind.judges(), verdict) {
        (true, None) if !is_try_out => {
            bail!("your step needs a verdict: `good` or `needs_changes`")
        }
        (false, Some(_)) => {
            bail!("only a review or a test has a verdict. Call `finish` without one")
        }
        _ => {}
    }
    match &step.state {
        StepState::Working => {}
        StepState::Checking | StepState::InReview { .. } => {
            bail!(
                "your work is being checked already, so it can't be handed in again. You are \
                 told if it comes back"
            )
        }
        StepState::Failed { reason } => bail!("your step has failed: {reason}"),
        StepState::Waiting | StepState::Done { .. } => bail!("your step is not yours to do now"),
    }
    record.talk.question = None;
    record.talk.is_reminded = false;
    let answer = record.talk.said_in_all(answer);
    if matches!(step.draft.kind, StepKind::Write { .. }) {
        step.state = StepState::Checking;
        record.handover = Some(Handover {
            start,
            screen,
            answer,
            stage: Stage::Commit,
            needs: Needs::CheckAndReviews,
        });
    } else {
        step.state = StepState::Done { answer, verdict };
        if !is_try_out
            && matches!(step.draft.kind, StepKind::Test)
            && let Some(mut screen) = screen
        {
            screen.commit = record.copy.as_ref().map(|copy| copy.commit.clone());
            let (branch, _) = saved.branch_mut(branch).context("your branch is gone")?;
            branch.screens.push(screen);
        }
    }
    Ok(())
}

impl SavedPlan {
    pub fn screens(&self) -> impl Iterator<Item = &Path> {
        let accepted = self.plan.branches.iter().flat_map(|branch| &branch.screens);
        let checking = self
            .branches
            .values()
            .flat_map(|branch| branch.steps.values())
            .filter_map(|record| record.handover.as_ref()?.screen.as_ref());
        accepted.chain(checking).map(|screen| screen.file.as_path())
    }
}

fn finish_branch(
    saved: &mut SavedPlan,
    id: &agent_hub_client::BranchId,
    summary: String,
) -> Result<()> {
    let (branch, record) = saved.branch_mut(id).context("your branch is gone")?;
    let open = branch.steps.iter().filter(|step| !is_done(step));
    let open = open
        .map(|step| step.draft.id.0.as_str())
        .collect::<Vec<_>>();
    if !open.is_empty() {
        bail!("not all steps are done yet: {}", open.join(", "));
    }
    if branch.is_merging() {
        bail!("your branch is being merged, so there is nothing left to hand in");
    }
    match branch.state {
        BranchState::Working | BranchState::Ready { .. } | BranchState::Failed { .. } => {}
        _ => bail!("your branch is closed"),
    }
    branch.state = BranchState::ready(record.talk.said_in_all(summary));
    record.talk.question = None;
    record.talk.is_reminded = false;
    record.is_told = false;
    Ok(())
}
