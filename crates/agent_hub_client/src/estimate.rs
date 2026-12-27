//! What a plan will use, from what agents used before.

use serde::{Deserialize, Serialize};

use crate::{
    AgentChoice, BranchDraft, BranchId, ChatChoice, Plan, Role, Rules, SavedAgent, Seat, Step,
    StepKind, Used,
};

/// What agents of one kind used, each for one seat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Typical {
    pub role: Role,
    pub cli: String,
    pub model: Option<String>,
    /// Half of them used less than this.
    pub tokens: u64,
    pub seats: u32,
}

impl Typical {
    /// `used`: of all plans.
    pub fn of<'a>(used: impl Iterator<Item = &'a Used>) -> Vec<Self> {
        let mut kinds: Vec<(&Used, Vec<(&Used, u64)>)> = Vec::new();
        for one in used {
            let is_same = |other: &Used| {
                (other.role, &other.cli, &other.model) == (one.role, &one.cli, &one.model)
            };
            let kind = match kinds.iter().position(|(kind, _)| is_same(kind)) {
                Some(index) => index,
                None => {
                    kinds.push((one, Vec::new()));
                    kinds.len() - 1
                }
            };
            let Some((_, seats)) = kinds.get_mut(kind) else {
                continue;
            };
            let tokens = one.spent.tokens();
            // Whoever began anew did the same work.
            match seats.iter_mut().find(|(other, _)| other.seat == one.seat) {
                Some((_, all)) => *all += tokens,
                None => seats.push((one, tokens)),
            }
        }
        kinds
            .into_iter()
            .map(|(kind, seats)| {
                let mut tokens = seats.iter().map(|(_, tokens)| *tokens).collect::<Vec<_>>();
                tokens.sort_unstable();
                Self {
                    role: kind.role,
                    cli: kind.cli.clone(),
                    model: kind.model.clone(),
                    tokens: tokens.get(tokens.len() / 2).copied().unwrap_or_default(),
                    seats: tokens.len() as u32,
                }
            })
            .collect()
    }
}

/// What somebody will probably use, and how that is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Estimate {
    pub tokens: u64,
    pub basis: Basis,
}

/// The surest last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Basis {
    /// Nobody did this before, so it is what a first test of Intendo used.
    Guess,
    /// Others did the same on another model.
    OtherModels,
    SameModel,
}

/// How the parts of a plan add up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Share {
    pub writing: u64,
    /// With reading.
    pub reviewing: u64,
    pub testing: u64,
    pub managing: u64,
}

impl Share {
    pub fn all(&self) -> u64 {
        self.writing + self.reviewing + self.testing + self.managing
    }

    pub fn add(&mut self, role: Role, tokens: u64) {
        match role {
            Role::Writer | Role::Solo => self.writing += tokens,
            Role::Reviewer | Role::Reader => self.reviewing += tokens,
            Role::Tester | Role::Runner => self.testing += tokens,
            Role::ProjectManager | Role::BranchManager => self.managing += tokens,
        }
    }
}

/// All that an estimate goes by.
#[derive(Clone, Copy)]
pub struct Known<'a> {
    pub typical: &'a [Typical],
    pub saved: &'a [SavedAgent],
    pub rules: Option<&'a Rules>,
}

impl Known<'_> {
    /// The CLI and the model that `choice` runs on.
    fn runs_on<'a>(&'a self, choice: &'a AgentChoice) -> (Option<&'a str>, Option<&'a str>) {
        match choice {
            AgentChoice::New(agent) => (Some(&agent.cli), agent.model.as_deref()),
            AgentChoice::Saved { name, model, .. } => {
                let saved = self.saved.iter().find(|saved| saved.name == *name);
                let own_model = saved.and_then(|saved| saved.model.as_deref());
                (
                    saved.and_then(|saved| saved.cli.as_deref()),
                    model.as_deref().or(own_model),
                )
            }
        }
    }

    pub fn estimate(&self, role: Role, choice: Option<&AgentChoice>) -> Estimate {
        let (cli, model) = choice.map_or((None, None), |choice| self.runs_on(choice));
        let of_role = || {
            self.typical
                .iter()
                .filter(move |typical| typical.role == role)
        };
        let same = of_role()
            .find(|typical| Some(typical.cli.as_str()) == cli && typical.model.as_deref() == model);
        if let Some(same) = same {
            return Estimate {
                tokens: same.tokens,
                basis: Basis::SameModel,
            };
        }
        let seats = of_role()
            .map(|typical| u64::from(typical.seats))
            .sum::<u64>();
        let tokens = of_role()
            .map(|typical| typical.tokens * u64::from(typical.seats))
            .sum::<u64>();
        match tokens.checked_div(seats) {
            Some(tokens) => Estimate {
                tokens,
                basis: Basis::OtherModels,
            },
            None => Estimate {
                tokens: first_guess(role) + self.rules.map_or(0, Rules::used_by_an_agent),
                basis: Basis::Guess,
            },
        }
    }

    /// Of a branch with what is planned in it so far. If its manager still has to plan
    /// it, somebody who writes and somebody who reviews are taken into account.
    pub fn of_branch(&self, branch: &BranchDraft) -> Share {
        let mut share = Share::default();
        if let Some(manager) = &branch.manager {
            let role = Role::BranchManager;
            share.add(role, self.estimate(role, Some(manager)).tokens);
            if branch.steps.is_empty() {
                for role in [Role::Writer, Role::Reviewer] {
                    share.add(role, self.estimate(role, None).tokens);
                }
            }
        }
        for step in &branch.steps {
            let role = step.kind.role();
            share.add(role, self.estimate(role, Some(&step.who)).tokens);
        }
        share
    }

    /// Of a whole plan, with whoever proposes and follows it.
    pub fn of_plan<'a>(&self, branches: impl Iterator<Item = &'a BranchDraft>) -> Share {
        let mut share = Share::default();
        let manager = self.estimate(Role::ProjectManager, None);
        share.add(Role::ProjectManager, manager.tokens);
        for branch in branches {
            let branch = self.of_branch(branch);
            share.writing += branch.writing;
            share.reviewing += branch.reviewing;
            share.testing += branch.testing;
            share.managing += branch.managing;
        }
        share
    }
}

/// From two plans of small branches on 26 December 2026, in a project without rules.
fn first_guess(role: Role) -> u64 {
    match role {
        Role::Writer | Role::Solo => 70_000,
        Role::Reviewer | Role::Reader => 25_000,
        Role::Tester => 65_000,
        Role::Runner => 15_000,
        Role::ProjectManager | Role::BranchManager => 45_000,
    }
}

/// How many things somebody does for a few comments: look, change, test, hand in.
const REQUESTS: u64 = 8;
/// What the work itself takes at least, beside what was there before.
const CORRECTION: u64 = 20_000;
/// In a large project more is read, changed and tested for each comment as well. Six
/// corrections of a step that had taken 1.4M took between 113k and 566k.
const PART_OF_THE_STEP: u64 = 6;
/// What somebody new takes until they know what they have to.
const GETTING_IN: u64 = 60_000;
/// From here on a conversation may be shortened by its CLI in the middle of a correction,
/// which loses what it is gone on with for. Of 105 that were, none had less than 206k.
const NEARLY_FULL: u64 = 150_000;

/// Where that is for a model of which it is known how much it takes. CLIs shorten a
/// conversation at 85 to 90% of it, and a correction needs room as well.
fn nearly_full(window: Option<u64>) -> u64 {
    window.map_or(NEARLY_FULL, |window| window / 4 * 3)
}

/// How a step can be done again, and about what each way takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Again<'a> {
    pub same_chat: Result<SameChat<'a>, NoChat>,
    /// What somebody new takes, who gets the task, the last answer and the changes.
    pub new_chat: u64,
}

/// The conversation of whoever did the step the last time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SameChat<'a> {
    pub conversation: &'a str,
    pub tokens: u64,
}

/// Why nobody can go on with the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoChat {
    /// None is known that this agent could open.
    Gone,
    NearlyFull,
}

impl Again<'_> {
    pub fn tokens(&self, chat: ChatChoice) -> u64 {
        match (self.same_chat, chat) {
            (Ok(same_chat), ChatChoice::Same) => same_chat.tokens,
            (Err(_), _) | (_, ChatChoice::New) => self.new_chat,
        }
    }
}

impl Plan {
    /// Whoever did the step goes on with it, also where somebody new would take less: they
    /// know what they read and why they did it that way, and nobody else can be told all of it.
    pub fn again(&self, branch: &BranchId, step: &Step) -> Again<'_> {
        let work = self.work_of_correction(branch, step);
        let before = step
            .attempts
            .last()
            .and_then(|attempt| attempt.start)
            .and_then(|start| self.used_in_attempt(branch, step, start));
        let known = before.and_then(|before| {
            let conversation = before.conversation.as_deref()?;
            Some((conversation, before.context?, nearly_full(before.window)))
        });
        let same_chat = match known.filter(|(conversation, ..)| !conversation.is_empty()) {
            None => Err(NoChat::Gone),
            Some((_, context, nearly_full)) if context >= nearly_full => Err(NoChat::NearlyFull),
            // Assume the first request fills the cache and later ones read from it.
            Some((conversation, context, _)) => Ok(SameChat {
                conversation,
                tokens: context * 5 / 4 + context * REQUESTS / 10 + work,
            }),
        };
        Again {
            same_chat,
            new_chat: self.getting_in().saturating_add(work),
        }
    }

    fn used_in_attempt(&self, branch: &BranchId, step: &Step, start: u64) -> Option<&Used> {
        self.used.iter().find(|used| {
            used.start == start
                && matches!(&used.seat, Seat::Employee { branch: its, step: its_step, .. }
                if its == branch && *its_step == step.draft.id)
        })
    }

    /// What a correction takes, no matter who does it.
    fn work_of_correction(&self, branch: &BranchId, step: &Step) -> u64 {
        let first = step.attempts.first().and_then(|attempt| attempt.start);
        let first = first.and_then(|start| self.used_in_attempt(branch, step, start));
        let first = first.map_or(0, |used| used.spent.tokens());
        CORRECTION.max(first / PART_OF_THE_STEP)
    }

    /// What those who began anew took beside the work, as steps differ in size. The guess
    /// counts like one of them: a single one says little about the next.
    fn getting_in(&self) -> u64 {
        let mut total = GETTING_IN;
        let mut count = 1;
        for branch in &self.branches {
            for step in &branch.steps {
                for attempt in &step.attempts {
                    if attempt.correction.is_some_and(|it| it.began_anew)
                        && let Some(start) = attempt.start
                        && let Some(used) = self.used_in_attempt(&branch.id, step, start)
                    {
                        let work = self.work_of_correction(&branch.id, step);
                        total = total.saturating_add(used.spent.tokens().saturating_sub(work));
                        count += 1;
                    }
                }
            }
        }
        total / count
    }
}

impl StepKind {
    pub fn role(&self) -> Role {
        match self {
            Self::Write { .. } => Role::Writer,
            Self::Review { .. } => Role::Reviewer,
            Self::Test => Role::Tester,
            Self::Read => Role::Reader,
        }
    }

    /// See [`Role::judges`].
    pub fn judges(&self) -> bool {
        self.role().judges()
    }
}

/// Such as `64k`. More would look more exact than it is.
pub fn tokens_in_words(tokens: u64) -> String {
    match tokens {
        0..1_000 => tokens.to_string(),
        1_000..1_000_000 => format!("{}k", (tokens + 500) / 1_000),
        _ => format!("{:.1}M", tokens as f64 / 1_000_000.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PlanId, Spent, StepId};

    fn used(step: &str, start: u64, model: Option<&str>, tokens: u64) -> Used {
        Used {
            seat: Seat::Employee {
                plan: PlanId(1),
                branch: BranchId("api".into()),
                step: StepId(step.into()),
            },
            start,
            role: Role::Writer,
            cli: "claude".into(),
            who: None,
            model: model.map(str::to_owned),
            spent: Spent {
                input: tokens,
                ..Spent::default()
            },
            conversation: None,
            context: None,
            window: None,
        }
    }

    fn choice(model: Option<&str>) -> AgentChoice {
        AgentChoice::Saved {
            name: "writer".into(),
            model: model.map(str::to_owned),
            effort: None,
            why: None,
        }
    }

    #[test]
    fn an_estimate_is_what_the_same_kind_of_agent_used_before() {
        let before = [
            used("a", 1, Some("sonnet"), 10_000),
            // It began anew, for the same work.
            used("a", 2, Some("sonnet"), 5_000),
            used("b", 3, Some("sonnet"), 40_000),
            used("c", 4, Some("sonnet"), 20_000),
            used("d", 5, Some("opus"), 100_000),
        ];
        let typical = Typical::of(before.iter());
        assert_eq!(typical.len(), 2);
        assert_eq!((typical[0].tokens, typical[0].seats), (20_000, 3));
        let saved = [SavedAgent {
            name: "writer".into(),
            cli: Some("claude".into()),
            model: Some("opus".into()),
            ..SavedAgent::default()
        }];
        let known = Known {
            typical: &typical,
            saved: &saved,
            rules: Some(&Rules {
                file: "CLAUDE.md".into(),
                tokens: 20_000,
            }),
        };
        let estimate = |role, model| known.estimate(role, Some(&choice(model)));
        let same = |tokens| Estimate {
            tokens,
            basis: Basis::SameModel,
        };
        assert_eq!(estimate(Role::Writer, None), same(100_000));
        assert_eq!(estimate(Role::Writer, Some("sonnet")), same(20_000));
        let other = estimate(Role::Writer, Some("haiku"));
        assert_eq!((other.tokens, other.basis), (40_000, Basis::OtherModels));
        let guess = estimate(Role::Reviewer, None);
        assert_eq!((guess.tokens, guess.basis), (65_000, Basis::Guess));
    }

    #[test]
    fn numbers_are_short() {
        let words = [999, 1_000, 63_600, 641_000, 1_250_000].map(tokens_in_words);
        assert_eq!(words, ["999", "1k", "64k", "641k", "1.2M"]);
    }
}
