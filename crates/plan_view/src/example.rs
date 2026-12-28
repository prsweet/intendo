//! Made-up projects, for tests and pictures.

use std::path::PathBuf;

use agent_hub_client::{
    Account, Agent, AgentChoice, AgentStatus, Attempt, Base, Branch, BranchDraft, BranchId,
    BranchPlace, BranchState, InstalledCli, Limit, Merging, Model, Need, NewAgent, Party, Plan,
    PlanChange, PlanId, PlanState, ProjectState, Refusal, Role, Rules, RunCommand, SavedAgent,
    Seat, Spent, Step, StepDraft, StepId, StepKind, StepState, Typical, Used,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Example {
    Proposed,
    Running,
    /// A running plan with a change that waits for the user.
    Changing,
    Ready,
    /// Nothing was changed, so there is nothing to merge.
    ToRead,
    /// A check did not pass on what the merge would have resulted in.
    NotMerged,
    Merged,
    Failed,
    Empty,
    LongNames,
    /// As many branches and steps as a plan can have.
    Biggest,
}

impl Example {
    pub const ALL: [Self; 11] = [
        Self::Proposed,
        Self::Running,
        Self::Changing,
        Self::Ready,
        Self::ToRead,
        Self::NotMerged,
        Self::Merged,
        Self::Failed,
        Self::Empty,
        Self::LongNames,
        Self::Biggest,
    ];
}

pub fn example_project(example: Example) -> ProjectState {
    let mut agents = vec![Agent {
        address: "t1".into(),
        name: "manager".into(),
        seat: Some(Seat::ProjectManager),
        status: AgentStatus::Idle,
        ..Agent::default()
    }];
    let plans = match example {
        Example::Empty => vec![],
        Example::Proposed => {
            let mut plan = plan(shop());
            plan.why_team = "Opus reviews, as a mistake in the sign-in is expensive. Codex \
                             writes, because 84% of your week with Claude is used."
                .into();
            vec![plan]
        }
        Example::Running => vec![running(&mut agents)],
        Example::Changing => {
            let mut plan = running(&mut agents);
            let mut branches = shop();
            branches[0].steps[2].task = "Test it on a slow line as well".into();
            branches[1].steps.pop();
            branches[1].steps.push(StepDraft {
                title: "Offer Apple Pay".into(),
                ..writes("apple-pay")
            });
            branches[2] = BranchDraft {
                title: "Remember the address".into(),
                ..branch(
                    "address",
                    vec![StepDraft {
                        title: "Keep it in the cart".into(),
                        ..writes("form")
                    }],
                )
            };
            plan.change = Some(change(branches));
            vec![plan]
        }
        Example::Ready => vec![ready(&mut agents)],
        Example::ToRead => vec![to_read(&mut agents)],
        Example::NotMerged => {
            let mut plan = ready(&mut agents);
            if let BranchState::Ready { merging, .. } = &mut plan.branches[0].state {
                *merging = Some(Merging::Refused(Refusal {
                    reason: "the check of `form` does not pass on the branch together with what \
                             is in the project now"
                        .into(),
                    printed: Some(
                        "cargo test failed (exit status: 101)\n\
                         error[E0061]: this function takes 2 arguments but 1 was supplied\n  \
                         --> src/session.rs:41:17\n   |\n41 |     let visit = Visit::new(now);\n\
                        \u{20}  |                 ^^^^^^^^^^ argument #2 is missing"
                            .into(),
                    ),
                }));
            }
            vec![plan]
        }
        Example::Merged => {
            let mut plan = ready(&mut agents);
            if let BranchState::Ready { summary, .. } = &plan.branches[0].state {
                plan.branches[0].state = BranchState::Merged {
                    into: None,
                    summary: summary.clone(),
                    commit: Some("9c1b7e2".into()),
                };
            }
            vec![plan]
        }
        Example::Failed => {
            let mut plan = running(&mut agents);
            plan.branches[1].steps[0].state = StepState::Failed {
                reason: "The check failed four times: `cargo test -p cart` ends with \
                         \"assertion failed: total == 42\" in `cart::tests::sums_up`."
                    .into(),
            };
            plan.branches[1].steps[0].returned = 3;
            vec![plan]
        }
        Example::LongNames => {
            let long = "Move the settings of every signed-in customer to the new table without \
                        losing any of them on the way";
            let mut branches = shop();
            for branch in &mut branches {
                branch.title = long.into();
                branch.manager = Some(saved("the-one-who-knows-everything-about-databases"));
                for step in &mut branch.steps {
                    step.title = long.into();
                    if let StepKind::Write { check } = &mut step.kind {
                        *check = Some(
                            "cargo test --workspace --all-features && ./script/clippy && \
                             ./script/check-everything --slow"
                                .into(),
                        );
                    }
                }
            }
            let mut plan = plan(branches);
            plan.title = long.into();
            vec![plan]
        }
        Example::Biggest => {
            let branches = (0..12).map(|number| {
                let steps = (0..20).map(|step| StepDraft {
                    title: format!("Step {step} of branch {number}"),
                    after: match step {
                        0..4 => vec![],
                        _ => vec![StepId(format!("s{}", step - 4))],
                    },
                    ..writes(&format!("s{step}"))
                });
                branch(&format!("branch-{number}"), steps.collect())
            });
            vec![plan(branches.collect())]
        }
    };
    ProjectState {
        project: "shop".into(),
        root: "/shop".into(),
        connected: true,
        clis: clis(),
        agents,
        saved: saved_agents(),
        plans,
        typical: typical(),
        rules: Some(Rules {
            file: "CLAUDE.md".into(),
            tokens: 19_500,
        }),
        run: RunCommand {
            saved: None,
            guess: Some("npm run dev".into()),
        },
        ..ProjectState::default()
    }
}

/// Three branches, one of which builds on another.
fn shop() -> Vec<BranchDraft> {
    let titled = |title: &str, step: StepDraft| StepDraft {
        title: title.into(),
        ..step
    };
    let after = |before: &[&str], step: StepDraft| StepDraft {
        after: before.iter().map(|id| StepId((*id).into())).collect(),
        ..step
    };
    let review = |of: &str| {
        let reviews = StepId(of.into());
        StepDraft {
            who: saved("reviewer"),
            ..step(&format!("review-{of}"), StepKind::Review { reviews })
        }
    };
    let sessions = BranchDraft {
        title: "Sessions last 30 days".into(),
        goal: "Nobody has to sign in again within 30 days of the last visit.".into(),
        steps: vec![
            titled("Keep the last visit", writes("visit")),
            titled("Look at the last visit", review("visit")),
            after(
                &["review-visit"],
                titled("Test expired sessions", writes("tests")),
            ),
            after(&["visit"], {
                let mut step = titled("Describe it", writes("docs"));
                step.who = AgentChoice::Saved {
                    name: step.who.name().into(),
                    model: None,
                    effort: Some("low".into()),
                    why: Some("Describing what is there needs little thought.".into()),
                };
                step
            }),
        ],
        ..branch("sessions", vec![])
    };
    let cart = BranchDraft {
        title: "Pay without an account".into(),
        manager: None,
        after: vec![BranchId("sessions".into())],
        limit: 2,
        steps: vec![
            titled("Allow a cart without a customer", writes("cart")),
            after(&["cart"], {
                let mut step = titled("Ask for the address", writes("address"));
                step.who = AgentChoice::New(new_agent("form-expert"));
                step
            }),
            titled(
                "Find every place that needs a customer",
                step("find", StepKind::Read),
            ),
        ],
        ..branch("cart", vec![])
    };
    let search = BranchDraft {
        title: "Search as you type".into(),
        goal: "Results show up while typing, in less than a tenth of a second.".into(),
        staffing: Some("Codex writes, Claude reviews.".into()),
        from: Base::PullRequest(12),
        ..branch("search", vec![])
    };
    vec![sessions, cart, search]
}

fn running(agents: &mut Vec<Agent>) -> Plan {
    let mut plan = plan(shop());
    plan.state = PlanState::Running;
    let party = |address: &str, name: &str| Party {
        address: Some(address.into()),
        name: name.into(),
    };
    let mut seated = |address: &str, name: &str, branch: &Branch, step: Option<&str>, status| {
        let seat = match step {
            None => Seat::BranchManager {
                plan: plan.id,
                branch: branch.id.clone(),
            },
            Some(step) => Seat::Employee {
                plan: plan.id,
                branch: branch.id.clone(),
                step: StepId(step.into()),
            },
        };
        agents.push(Agent {
            address: address.into(),
            name: name.into(),
            status,
            seat: Some(seat),
            ..Agent::default()
        });
        party(address, name)
    };
    let working = AgentStatus::Working;
    let asks = AgentStatus::NeedsUser(Need::Answer {
        question: "Should old sessions end at once?".into(),
    });

    let sessions = &plan.branches[0];
    let lead = seated("t2", "sessions", sessions, None, AgentStatus::Idle);
    let reviewer = seated(
        "t3",
        "sessions-review",
        sessions,
        Some("review-visit"),
        working.clone(),
    );
    let writer = seated("t4", "sessions-docs", sessions, Some("docs"), asks);
    let cart = &plan.branches[1];
    let cart_writer = seated("t5", "cart-cart", cart, Some("cart"), working.clone());
    let search = &plan.branches[2];
    let planner = seated("t6", "search", search, None, working);

    for (branch, manager) in [(0, Some(lead)), (1, None), (2, Some(planner))] {
        let branch = &mut plan.branches[branch];
        branch.state = BranchState::Working;
        branch.place = Some(BranchPlace {
            folder: PathBuf::from(format!("/intendo/{}", branch.id)),
            git_branch: format!("intendo/{}", branch.id),
            started_from: "3f2a91c".into(),
            into: "main".into(),
            pushed: None,
        });
        if let Some(lead) = &mut branch.manager {
            lead.agent = manager;
        }
    }
    let steps = &mut plan.branches[0].steps;
    steps[0].state = StepState::InReview {
        answer: "`Session` keeps `last_visit` now.".into(),
    };
    steps[0].returned = 1;
    steps[1].state = StepState::Working;
    steps[1].agent = Some(reviewer);
    steps[3].state = StepState::Working;
    steps[3].agent = Some(writer);
    steps[3].why_later = Some("The review found that nobody wrote down how long one lasts.".into());
    let steps = &mut plan.branches[1].steps;
    steps[0].state = StepState::Checking;
    steps[0].agent = Some(cart_writer);
    steps[2].state = done("Four places need a customer: `cart.rs`, `pay.rs`, `mail.rs`, `tax.rs`.");

    let used = |seat: Seat, role: Role, cli: &str, model: Option<&str>, input: u64| Used {
        seat,
        start: 0,
        role,
        cli: cli.into(),
        who: None,
        model: model.map(Into::into),
        spent: Spent {
            input,
            ..Spent::default()
        },
        conversation: None,
        context: None,
        window: None,
    };
    let sessions = || BranchId("sessions".into());
    let employee = |step: &str| Seat::Employee {
        plan: PlanId(4),
        branch: sessions(),
        step: StepId(step.into()),
    };
    let leads = Seat::BranchManager {
        plan: PlanId(4),
        branch: sessions(),
    };
    plan.used = vec![
        used(leads, Role::BranchManager, "claude", Some("opus"), 41_000),
        used(employee("visit"), Role::Writer, "codex", None, 58_000),
        used(
            employee("review-visit"),
            Role::Reviewer,
            "claude",
            Some("opus"),
            22_000,
        ),
    ];
    plan
}

fn typical() -> Vec<Typical> {
    let typical = |role, cli: &str, model: Option<&str>, tokens| Typical {
        role,
        cli: cli.into(),
        model: model.map(Into::into),
        tokens,
        seats: 4,
    };
    vec![
        typical(Role::Writer, "codex", None, 52_000),
        typical(Role::Reviewer, "claude", Some("opus"), 31_000),
        typical(Role::BranchManager, "claude", Some("opus"), 64_000),
    ]
}

/// The first branch of the running plan is done.
fn ready(agents: &mut Vec<Agent>) -> Plan {
    let mut plan = running(agents);
    for (number, step) in plan.branches[0].steps.iter_mut().enumerate() {
        step.state = done(match step.draft.id.0.as_str() {
            "visit" => {
                "Stored the last visit in `Session`. Each visit renews the session for **30 days**. Older sessions still use the original start date until the next visit."
            }
            "review-visit" => {
                "Checked the expiry boundary and the fallback for existing sessions. Both match the requested behavior."
            }
            "tests" => {
                "All 12 session tests passed, including the exact 30-day boundary and a visit just before expiry."
            }
            _ => "Documented the renewal rule in `docs/sessions.md`.",
        });
        step.agent = None;
        if matches!(step.draft.kind, StepKind::Write { .. }) {
            step.attempts = vec![Attempt {
                commit: Some(format!("a1b2c3{number}")),
                start: Some(number as u64 + 10),
                ..Attempt::default()
            }];
        }
    }
    agents.retain(|agent| !matches!(agent.seat, Some(Seat::Employee { .. })));
    plan.branches[0].state = BranchState::ready(
        "Sessions last **30 days** now and are renewed on every visit. \
                  Nobody is signed out by the change: old sessions are read as before.\n\n\
                  - `src/session.rs` keeps the date of the last visit\n\
                  - 12 new tests",
    );
    plan
}

fn to_read(agents: &mut Vec<Agent>) -> Plan {
    let mut plan = ready(agents);
    plan.title = "Review pull request 12".into();
    plan.branches.truncate(1);
    let branch = &mut plan.branches[0];
    branch.title = "Search as you type".into();
    branch.goal = "Say whether pull request 12 can be merged, and what has to change first.".into();
    branch.from = Base::PullRequest(12);
    let read = StepDraft {
        title: "Read what it changes".into(),
        ..step("read", StepKind::Read)
    };
    let tried = StepDraft {
        title: "Search as a user would".into(),
        after: vec![read.id.clone()],
        ..step("try", StepKind::Test)
    };
    branch.steps = [read, tried]
        .map(|draft| Step {
            state: done("One thing has to change, the rest is good."),
            ..Step::new(draft)
        })
        .into();
    branch.state = BranchState::ready(
        "It can be merged after one change.\n\n\
         - `src/search.rs:88` asks the server on every key, also if nothing was typed for 10 ms\n\
         - Typing, deleting and an empty search work as they should",
    );
    plan
}

fn done(answer: &str) -> StepState {
    StepState::done(answer)
}

pub(crate) fn plan(branches: Vec<BranchDraft>) -> Plan {
    let mut plan = Plan::new(
        PlanId(4),
        "shop".into(),
        "Stay signed in, and pay without an account".into(),
        Party {
            address: Some("t1".into()),
            name: "manager".into(),
        },
        1,
        branches.into_iter().map(Branch::new).collect(),
    );
    plan.budget.tokens = Some(1_500_000);
    plan
}

pub(crate) fn change(branches: Vec<BranchDraft>) -> PlanChange {
    PlanChange {
        number: 1,
        by: Party {
            address: Some("t1".into()),
            name: "manager".into(),
        },
        why: "Search turned out to be fast enough, and customers ask for Apple Pay.".into(),
        branches,
        proposed_ms: 2,
    }
}

/// With a manager, and work for three employees at once.
pub(crate) fn branch(id: &str, steps: Vec<StepDraft>) -> BranchDraft {
    BranchDraft {
        id: BranchId(id.into()),
        title: id.into(),
        goal: "Customers can pay without an account.".into(),
        staffing: None,
        manager: Some(saved("lead")),
        steps,
        after: vec![],
        from: Base::Project,
        limit: 3,
    }
}

pub(crate) fn step(id: &str, kind: StepKind) -> StepDraft {
    StepDraft {
        id: StepId(id.into()),
        title: id.into(),
        task: "Keep the public functions as they are, and say what you changed.".into(),
        advice: None,
        who: saved("writer"),
        kind,
        after: vec![],
    }
}

pub(crate) fn writes(id: &str) -> StepDraft {
    step(
        id,
        StepKind::Write {
            check: Some("cargo test".into()),
        },
    )
}

pub(crate) fn saved(name: &str) -> AgentChoice {
    AgentChoice::saved(name)
}

pub(crate) fn new_agent(name: &str) -> NewAgent {
    NewAgent {
        name: name.into(),
        cli: "codex".into(),
        model: None,
        effort: Some("medium".into()),
        instructions: "You build forms that everybody can use.".into(),
        why: "Nobody who is saved knows how forms are made accessible.".into(),
    }
}

fn saved_agents() -> Vec<SavedAgent> {
    let agent =
        |name: &str, cli: &str, model: Option<&str>, effort: Option<&str>, purpose: &str| {
            SavedAgent {
                name: name.into(),
                cli: Some(cli.into()),
                model: model.map(Into::into),
                effort: effort.map(Into::into),
                purpose: Some(purpose.into()),
                for_all_projects: true,
            }
        };
    vec![
        agent(
            "lead",
            "claude",
            Some("opus"),
            Some("high"),
            "Plans a branch",
        ),
        agent(
            "reviewer",
            "claude",
            Some("opus"),
            Some("high"),
            "Finds what is wrong with a change",
        ),
        agent("writer", "codex", None, None, "Writes code with tests"),
        agent(
            "the-one-who-knows-everything-about-databases",
            "claude",
            Some("sonnet"),
            Some("medium"),
            "Knows how tables are changed while customers use them, and what goes wrong then",
        ),
    ]
}

fn clis() -> Vec<InstalledCli> {
    let model = |id: &str, name: &str, efforts: &[&str], about: Option<&str>| Model {
        efforts: efforts.iter().map(|effort| (*effort).into()).collect(),
        about: about.map(Into::into),
        ..Model::new(id, name)
    };
    let limit = |name: &str, used_percent| Limit {
        name: name.into(),
        used_percent,
        resets_ms: None,
        only_models: Vec::new(),
    };
    let efforts = ["low", "medium", "high"];
    vec![
        InstalledCli {
            id: "claude".into(),
            name: "Claude Code".into(),
            roles: Role::ALL.to_vec(),
            models: Some(vec![
                model(
                    "opus",
                    "Opus",
                    &["low", "medium", "high", "xhigh", "max"],
                    Some("Most capable for complex work"),
                ),
                model(
                    "sonnet",
                    "Sonnet",
                    &efforts,
                    Some("Best for everyday tasks"),
                ),
                model(
                    "haiku",
                    "Haiku",
                    &efforts,
                    Some("Fastest for quick answers"),
                ),
            ]),
            account: Some(Account {
                plan: Some("Claude Pro".into()),
                limits: vec![limit("5 hours", 23), limit("week", 84)],
            }),
        },
        InstalledCli {
            id: "codex".into(),
            name: "Codex".into(),
            roles: vec![Role::Writer, Role::Reviewer, Role::Reader],
            models: Some(vec![
                model("gpt-5.6-codex", "GPT-5.6 Codex", &efforts, None),
                model("gpt-5.6-mini", "GPT-5.6 mini", &efforts, None),
            ]),
            account: Some(Account {
                plan: Some("ChatGPT Plus".into()),
                limits: vec![limit("week", 12)],
            }),
        },
        InstalledCli {
            id: "grok".into(),
            name: "Grok".into(),
            roles: vec![Role::Writer],
            models: None,
            account: None,
        },
    ]
}
