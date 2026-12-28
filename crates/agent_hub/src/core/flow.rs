//! Whole plans, in a made-up world that does what the core asks at once.

use std::collections::VecDeque;

use agent_hub_client::{
    Account, AgentChoice, Base, BranchDecision, BranchDraft, BranchId, BranchState, ChangeBranch,
    ChooseAgent, ChosenAgent, DecideBranch, DecidePlan, Decision, Finish, InstalledCli, Limit,
    PlanState, ProposePlan, Spent, StepDraft, StepId, StepKind, StepState, Verdict,
};

use agent_hub_client::{BranchPlace, Pushed};
use agent_launch::Usage;
use agent_worktrees::{BroughtIn, Changed, MergeCommit, StepPlace, WorkCopy};
use hc_client::{Foreground, TerminalRecord};

use agent_hub_client::{AgentStatus, ChangePlan, DecideStep, Merging, Need, StepDecision};

use super::*;
use crate::folders::Repositories;

mod advice;
mod budget;
mod changes;
mod choosing;
mod comments;
mod history;
mod judging;
mod leading;
mod merging;
mod open_points;
mod past;
mod races;
mod real;
mod refusals;
mod sentences;
mod straight;
mod trying;
mod turns;
mod user_chat;

const ROOT: &str = "/projects/app";
const USER_AGENT: &str = "t1";

struct World {
    core: Core,
    root: String,
    /// Real git instead of made-up answers.
    repositories: Option<Repositories>,
    now_ms: u64,
    next_terminal: u32,
    jobs: Vec<Job>,
    launches: Vec<(String, Launch)>,
    typed: Vec<(String, String)>,
    answers: Vec<Result<Answer, String>>,
    /// How the next checks go. All pass once these are used up.
    checks: VecDeque<Result<(), String>>,
    /// How the next merges go, and what is tried before them. All work once these are
    /// used up.
    merges: VecDeque<Merge>,
    trials: VecDeque<Trial>,
    /// How often the branch has news when a step is about to go into it.
    moves: u32,
    /// Whether agents begin with a turn of their own and get their message typed.
    warms_up: bool,
    /// The agent whose CLI reports an error at the end of each turn.
    broken: Option<&'static str>,
    /// The jobs that run on instead of answering at once.
    holds: fn(&Job) -> bool,
    held: Vec<Ticket>,
    stopped: Vec<Ticket>,
    /// What every agent has used whenever somebody asks.
    uses: Spent,
    /// How large its conversation is by then.
    context: u64,
    window: Option<u64>,
    /// By which start, and what was used from when on.
    uses_read: Vec<(u64, u64)>,
    /// Until when the subscription turns out to be used up once an agent has stopped.
    limit_found: Option<u64>,
    /// Whether Herdr knows already what an agent is when it stops.
    shows_its_program: bool,
}

const SCREEN: &str = "> do it\n\nThis model is not supported with your account\n";

fn record(root: &str, address: &str, status: &str) -> TerminalRecord {
    TerminalRecord {
        address: address.into(),
        cwd: root.into(),
        state: "live".into(),
        status: Some(status.into()),
        ..TerminalRecord::default()
    }
}

fn saved(name: &str) -> AgentChoice {
    AgentChoice::saved(name)
}

fn step(id: &str, kind: StepKind, after: &[&str]) -> StepDraft {
    StepDraft {
        id: StepId(id.into()),
        title: format!("Do {id}"),
        task: format!("The task of {id}"),
        advice: None,
        who: saved("worker"),
        kind,
        after: after.iter().map(|it| StepId((*it).into())).collect(),
    }
}

fn writes(id: &str, check: Option<&str>) -> StepDraft {
    let check = check.map(str::to_owned);
    step(id, StepKind::Write { check }, &[])
}

fn reviews(id: &str, of: &str) -> StepDraft {
    let reviews = StepId(of.into());
    step(id, StepKind::Review { reviews }, &[])
}

fn tests(id: &str, after: &[&str]) -> StepDraft {
    step(id, StepKind::Test, after)
}

fn changed(name: &str) -> Changed {
    Changed {
        file: format!("{name}.rs"),
        patch: Some(format!("+// {name}")),
    }
}

fn branch(id: &str, manager: bool, steps: Vec<StepDraft>) -> BranchDraft {
    BranchDraft {
        id: BranchId(id.into()),
        title: format!("Branch {id}"),
        goal: "Make it work".into(),
        staffing: None,
        manager: manager.then(|| saved("lead")),
        steps,
        after: vec![],
        from: Base::Project,
        limit: 3,
    }
}

impl World {
    /// What the hub asks before it does anything else with a call.
    fn may<C: agent_hub_client::Call>(&self, caller: &Caller) -> Result<()> {
        self.core.may_call(caller, C::CALLERS)
    }

    fn new() -> Self {
        Self::at(ROOT, None)
    }

    fn with_manager_window() -> Self {
        let mut world = Self::new();
        world.core.managers_answer = ManagersAnswer::InIntendo;
        world
    }

    fn at(root: &str, repositories: Option<Repositories>) -> Self {
        let hub = SavedHub::new("hub".into());
        let mut core = Core::new(Saved {
            hub,
            ..Default::default()
        });
        let agent = |name: &str| AgentFile {
            name: name.into(),
            description: String::new(),
            program: agent_files::Program::Cli {
                id: "claude".into(),
                model: None,
                effort: None,
            },
            instructions: String::new(),
            for_all_projects: true,
        };
        let project = Project::of(Path::new(root)).id().to_owned();
        core.set_files(
            project,
            Files {
                agents: vec![agent("worker"), agent("lead")],
                ..Files::default()
            },
        );
        core.set_clis(vec![InstalledCli {
            id: "claude".into(),
            name: "Claude".into(),
            roles: Role::ALL.to_vec(),
            ..InstalledCli::default()
        }]);
        core.tools_connected(USER_AGENT, 1_000_000);
        core.herdr_connected(vec![record(root, USER_AGENT, "idle")], 1_000_000);
        Self {
            core,
            root: root.to_owned(),
            repositories,
            now_ms: 1_000_000,
            next_terminal: 1,
            jobs: Vec::new(),
            launches: Vec::new(),
            typed: Vec::new(),
            answers: Vec::new(),
            checks: VecDeque::new(),
            merges: VecDeque::new(),
            trials: VecDeque::new(),
            moves: 0,
            warms_up: false,
            broken: None,
            holds: |_| false,
            held: Vec::new(),
            stopped: Vec::new(),
            uses: Spent::default(),
            context: 200_000,
            window: None,
            uses_read: Vec::new(),
            limit_found: None,
            shows_its_program: true,
        }
    }

    /// Lets time pass and does everything that is asked, until nothing is.
    fn settle(&mut self) {
        for _ in 0..200 {
            self.now_ms += 10_000;
            self.core.advance(self.now_ms);
            let effects = self.core.take_effects(self.now_ms);
            let is_quiet = effects.iter().all(|effect| {
                matches!(
                    effect,
                    Effect::SavePlan(_)
                        | Effect::Save(_)
                        | Effect::SaveMessage(_)
                        | Effect::SavePoint(_)
                        | Effect::ForgetPoint(_)
                        | Effect::ClearSessions { .. }
                )
            });
            if is_quiet {
                return;
            }
            for effect in effects {
                self.carry_out(effect);
            }
        }
        panic!("the core never comes to rest");
    }

    fn carry_out(&mut self, effect: Effect) {
        let now_ms = self.now_ms;
        match effect {
            Effect::Launch(ticket, launch) => {
                self.next_terminal += 1;
                let address = format!("t{}", self.next_terminal);
                let mut record = record(&self.root, &address, "working");
                record.name = launch.name.clone();
                record.created_ms = now_ms;
                record.foreground = self.shows_its_program.then(|| Foreground {
                    name: "claude".into(),
                    argv: vec!["claude".into()],
                    ..Foreground::default()
                });
                record.labels = launch.labels.clone().into_iter().collect();
                self.core.tools_connected(&address, now_ms);
                let launched = Launched {
                    record,
                    has_message: launch.message.is_some() && !self.warms_up,
                    resumed: launch.goes_on_with.is_some(),
                };
                self.launches.push((address.clone(), launch));
                self.core.launched(ticket, Ok(launched), now_ms);
                self.ends_its_turn(&address);
            }
            Effect::Do { ticket, job, .. } if (self.holds)(&job) => {
                self.held.push(ticket);
                self.jobs.push(job);
            }
            Effect::Stop(ticket) => self.stopped.push(ticket),
            Effect::Do { ticket, job, .. } => {
                let done = self.do_job(&job);
                self.jobs.push(job);
                self.core.done(ticket, done, now_ms);
            }
            Effect::Send { terminal, text, .. } => {
                self.typed.push((terminal.address.clone(), text));
                let turn = self
                    .core
                    .terminals
                    .get(&terminal.address)
                    .map_or(0, |it| it.turn());
                self.core.sent_to(&terminal, Sent::In { turn }, now_ms);
                self.ends_its_turn(&terminal.address);
            }
            Effect::LookWhyStopped { address, cli } => {
                if let Some(resets_ms) = self.limit_found.filter(|_| cli.is_some()) {
                    self.use_subscription(100, resets_ms);
                }
                self.core.screen_read(&address, SCREEN.into(), now_ms);
            }
            Effect::ReadScreen(address) => self.core.screen_read(&address, SCREEN.into(), now_ms),
            Effect::ReadUse { start, since_ms } => {
                self.uses_read.push((start.start.0, since_ms));
                let usage = Usage {
                    spent: self.uses,
                    conversation: Some(format!("chat {}", start.start.0)),
                    context: Some(self.context),
                    window: self.window,
                };
                self.core.used(start, usage)
            }
            Effect::End(address) => self.core.terminal_ended(&address, End::Finished, now_ms),
            Effect::Answer(_, answer) => self.answers.push(answer),
            _ => {}
        }
    }

    /// How much of the only subscription is used.
    fn use_subscription(&mut self, used_percent: u8, resets_ms: u64) {
        let mut clis = self.core.clis.clone();
        for cli in &mut clis {
            cli.account = Some(Account {
                plan: None,
                limits: vec![Limit {
                    name: "5 hours".into(),
                    used_percent,
                    resets_ms: Some(resets_ms),
                    only_models: Vec::new(),
                }],
            });
        }
        self.core.set_clis(clis);
    }

    /// Another hub goes on with what the last one saved. What ran outside is lost.
    fn replace_hub(&mut self) {
        let plans = self
            .core
            .plans
            .values()
            .map(|plan| {
                let saved = serde_json::to_vec(plan).expect("save plan");
                serde_json::from_slice(&saved).expect("open plan")
            })
            .collect();
        let terminals = self.core.terminals.values();
        let terminals = terminals.map(|it| it.record.clone()).collect::<Vec<_>>();
        let mut next = Self::at(&self.root, None).core;
        let hub = self.core.hub.clone();
        let chat = self.core.chat.values().cloned().collect();
        let mut core = Core::new(Saved {
            plans,
            chat,
            hub,
            requests: self
                .core
                .requests
                .values()
                .map(|request| {
                    let saved = serde_json::to_vec(request).expect("save request");
                    serde_json::from_slice(&saved).expect("open request")
                })
                .collect(),
            last_request: self.core.last_request,
            last_plan: self.core.last_plan,
            last_message: self.core.last_message,
            points: self.core.points.values().cloned().collect(),
            last_point: self.core.last_point,
            ..Default::default()
        });
        core.managers_answer = self.core.managers_answer;
        std::mem::swap(&mut core.files, &mut next.files);
        std::mem::swap(&mut core.clis, &mut next.clis);
        for record in &terminals {
            core.tools_connected(&record.address, self.now_ms);
        }
        core.herdr_connected(terminals, self.now_ms);
        self.core = core;
        self.held.clear();
        self.holds = |_| false;
        self.settle();
    }

    fn ends_its_turn(&mut self, address: &str) {
        let now_ms = self.now_ms;
        let is_broken = self.launches.iter().any(|(it, launch)| {
            it == address && self.broken.is_some() && launch.name.as_deref() == self.broken
        });
        let status = if is_broken { "error" } else { "idle" };
        self.core.terminal_updated(address, now_ms, |record| {
            record.status = Some(status.into());
            record.status_ms = Some(now_ms);
            record.turn = Some(record.turn.unwrap_or(0) + 1);
        });
    }

    fn do_job(&mut self, job: &Job) -> Result<Done, String> {
        if let Some(repositories) = &self.repositories {
            let (_never_stopped, stopped) = smol::channel::bounded(1);
            let done = repositories.run(Path::new(&self.root), job.clone(), stopped);
            return smol::block_on(done).map_err(|error| format!("{error:#}"));
        }
        let place = |name: &str| BranchPlace {
            folder: format!("/worktrees/{name}/branch").into(),
            git_branch: format!("intendo/{name}"),
            started_from: "abc".into(),
            into: "main".into(),
            pushed: None,
        };
        Ok(match job {
            Job::StartBranch { owner, .. } => Done::BranchStarted(place(&owner.branch.0)),
            Job::StartStep { id, .. } => Done::StepStarted {
                place: StepPlace {
                    folder: format!("/worktrees/{id}").into(),
                    git_branch: format!("intendo/{id}"),
                },
                conflicts: vec![],
            },
            Job::Copy {
                id, work, before, ..
            } => Done::Copied {
                copy: WorkCopy {
                    folder: format!("/worktrees/{id}_copy").into(),
                    commit: format!("of {}, {}", work.display(), self.jobs.len()),
                    started_from: "abc".into(),
                },
                changed: vec![changed("all")],
                since: before.iter().map(|_| changed("new")).collect(),
            },
            Job::CopyProject { folder_name, id } => Done::Copied {
                copy: WorkCopy {
                    folder: format!("/worktrees/{folder_name}/{id}_copy").into(),
                    commit: "abc".into(),
                    started_from: "abc".into(),
                },
                changed: vec![],
                since: vec![],
            },
            Job::Commit { .. } => Done::Committed,
            Job::BringIn { .. } => Done::BroughtIn(BroughtIn::NothingNew),
            Job::Check { .. } => {
                self.checks.pop_front().unwrap_or(Ok(()))?;
                Done::Passed {
                    tree: "tree".into(),
                }
            }
            Job::Accept { .. } if self.moves > 0 => {
                self.moves -= 1;
                Done::Moved(BroughtIn::Joined)
            }
            Job::Accept { message, .. } => Done::Accepted {
                commit: Some("cab".into()),
                unchanged: None,
                changed: vec![changed(message)],
                in_branch: vec![changed("whole branch")],
                started_from: "abc".into(),
            },
            Job::TryMerge { .. } => Done::Tried(self.trials.pop_front().unwrap_or(Trial::Passed {
                onto: "abc".into(),
                work: "cab".into(),
                tree: "tree".into(),
            })),
            Job::Merge { .. } => {
                let merge = self.merges.pop_front();
                Done::Merged(merge.unwrap_or(Merge::Done(Some(MergeCommit {
                    commit: "fed".into(),
                    tree: "tree".into(),
                }))))
            }
            Job::Push { .. } => Done::Pushed(Pushed {
                commit: "def".into(),
                link: None,
            }),
            Job::RemoveStep { .. }
            | Job::RemoveCopy { .. }
            | Job::RemoveBranch { .. }
            | Job::RemoveAbandoned(_) => Done::Removed,
        })
    }

    fn propose(&mut self, branches: Vec<BranchDraft>) -> Result<PlanId> {
        self.propose_for("", branches)
    }

    /// `asked`: what the agent says that the user wrote.
    fn propose_for(&mut self, asked: &str, branches: Vec<BranchDraft>) -> Result<PlanId> {
        let proposal = ProposePlan {
            title: "Orders".into(),
            asked: asked.into(),
            why_team: String::new(),
            branches,
        };
        let caller = Caller::Agent(USER_AGENT.into());
        let plan = self.core.propose(&caller, proposal, self.now_ms)?;
        self.settle();
        Ok(plan.id)
    }

    fn approve(&mut self, plan: PlanId) {
        let decide = DecidePlan {
            about: self.core.plan(plan).unwrap().proposed(),
            id: plan,
            decision: Decision::Approve {
                choices: vec![],
                limits: Default::default(),
            },
        };
        self.core.decide_plan(decide, self.now_ms).expect("approve");
        self.settle();
    }

    fn revision(&self, plan: PlanId, branch: &str) -> u64 {
        self.core
            .plan(plan)
            .unwrap()
            .branch(&BranchId(branch.into()))
            .unwrap()
            .revision
    }

    fn decide_branch(
        &mut self,
        plan: PlanId,
        branch: &str,
        decision: BranchDecision,
    ) -> Result<()> {
        let decide = DecideBranch {
            revision: self.revision(plan, branch),
            plan,
            branch: BranchId(branch.into()),
            decision,
        };
        self.core
            .decide_branch(&Caller::Editor, decide, self.now_ms)?;
        self.settle();
        Ok(())
    }

    /// Fails with why nothing was merged.
    fn merge(&mut self, plan: PlanId, branch: &str) -> Result<(), String> {
        self.decide_branch(plan, branch, BranchDecision::Merge)
            .expect("merge");
        match self.state(plan, branch) {
            BranchState::Merged { .. } => Ok(()),
            BranchState::Ready {
                merging: Some(Merging::Refused(refusal)),
                ..
            } => Err(refusal.reason),
            other => panic!("it is neither merged nor refused: {other:?}"),
        }
    }

    /// The agent that runs under this name calls `finish`.
    fn finish(&mut self, name: &str, answer: &str, verdict: Option<Verdict>) -> Result<()> {
        let address = self
            .launches
            .iter()
            .rev()
            .find(|(_, launch)| launch.name.as_deref() == Some(name))
            .map(|(address, _)| address.clone())
            .with_context(|| format!("{name} was not started"))?;
        let finish = Finish {
            screen: None,
            answer: answer.into(),
            verdict,
        };
        self.core
            .finish(&Caller::Agent(address), finish, None, self.now_ms)?;
        self.settle();
        Ok(())
    }

    fn change(&mut self, plan: PlanId, branches: Vec<BranchDraft>) {
        let change = ChangePlan {
            id: plan,
            asked: String::new(),
            why: "Something came up".into(),
            branches,
        };
        let caller = Caller::Agent(USER_AGENT.into());
        self.core
            .change_plan(&caller, change, self.now_ms)
            .expect("change");
        self.settle();
    }

    fn decide_step(&mut self, plan: PlanId, step: &str, decision: StepDecision) -> Result<()> {
        let decide = DecideStep {
            revision: self.revision(plan, "pr-1"),
            plan,
            branch: BranchId("pr-1".into()),
            step: StepId(step.into()),
            decision,
        };
        self.core
            .decide_step(&Caller::Editor, decide, self.now_ms)?;
        self.settle();
        Ok(())
    }

    /// Everything that was typed into this terminal.
    fn typed_to(&self, address: &str) -> String {
        let typed = self.typed.iter().filter(|(to, _)| to == address);
        let typed = typed.map(|(_, text)| text.as_str());
        typed.collect::<Vec<_>>().join("\n---\n")
    }

    fn status_of(&mut self, name: &str) -> AgentStatus {
        let address = self.address_of(name);
        let state = self.core.project_state(Path::new(&self.root));
        let agent = state.agents.iter().find(|agent| agent.address == address);
        agent.expect("the agent").status.clone()
    }

    fn need_of(&mut self, name: &str) -> Option<Need> {
        match self.status_of(name) {
            AgentStatus::NeedsUser(need) => Some(need),
            _ => None,
        }
    }

    fn state(&self, plan: PlanId, branch: &str) -> BranchState {
        let plan = self.core.plan(plan).expect("plan");
        let branch = plan.branch(&BranchId(branch.into()));
        branch.expect("branch").state.clone()
    }

    fn step_state(&self, plan: PlanId, branch: &str, step: &str) -> StepState {
        let plan = self.core.plan(plan).expect("plan");
        let branch = plan.branch(&BranchId(branch.into())).expect("branch");
        let step = branch.step(&StepId(step.into()));
        step.expect("step").state.clone()
    }

    fn started(&self) -> Vec<&str> {
        self.launches
            .iter()
            .filter_map(|(_, launch)| launch.name.as_deref())
            .collect()
    }

    fn address_of(&self, name: &str) -> String {
        let mut launches = self.launches.iter().rev();
        let found = launches.find(|(_, launch)| launch.name.as_deref() == Some(name));
        found.expect("started").0.clone()
    }

    fn message_of(&self, name: &str) -> &str {
        self.launches
            .iter()
            .rev()
            .find(|(_, launch)| launch.name.as_deref() == Some(name))
            .and_then(|(_, launch)| match &launch.goes_on_with {
                Some(continued) => Some(continued.message.as_str()),
                None => launch.message.as_deref(),
            })
            .expect("a first message")
    }
}

fn assert_refused<T>(result: Result<T>, words: &str) {
    let error = match result {
        Ok(_) => panic!("allowed, though it should say: {words}"),
        Err(error) => format!("{error:#}"),
    };
    assert!(error.contains(words), "{error}");
}
