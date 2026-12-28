use crate::{
    Agent, AgentStatus, BranchWait, FileProblem, Need, ProjectState, Waiting, WaitingItem,
};

use super::*;

fn saved(name: &str) -> AgentChoice {
    AgentChoice::saved(name)
}

fn step(id: &str, task: &str) -> StepDraft {
    StepDraft {
        id: StepId(id.into()),
        title: id.into(),
        task: task.into(),
        advice: None,
        who: saved("writer"),
        kind: StepKind::Write { check: None },
        after: vec![],
    }
}

fn branch(id: &str, steps: Vec<StepDraft>) -> BranchDraft {
    BranchDraft {
        id: BranchId(id.into()),
        title: id.into(),
        goal: "Make it work".into(),
        staffing: None,
        manager: Some(saved("lead")),
        steps,
        after: vec![],
        from: Base::Project,
        limit: default_limit(),
    }
}

fn plan(branches: Vec<Branch>) -> Plan {
    Plan {
        state: PlanState::Running,
        ..Plan::new(
            PlanId(1),
            "p".into(),
            "Everything".into(),
            Party {
                address: None,
                name: "manager".into(),
            },
            0,
            branches,
        )
    }
}

fn done() -> StepState {
    StepState::done("ok")
}

#[test]
fn a_ready_branch_waits_while_another_runs_only_until_the_plan_ends() {
    let mut ready = Branch::new(branch("api", vec![step("write", "Make it")]));
    ready.state = BranchState::ready("Done");
    let mut running = Branch::new(branch("docs", vec![]));
    running.state = BranchState::Working;
    let mut plan = plan(vec![ready, running]);
    let api = BranchId("api".into());
    let merge = Waiting {
        since_ms: None,
        what: WaitingItem::Branch(plan.id, &api, BranchWait::Merge),
    };
    assert_eq!(plan.waiting(), [merge]);

    for state in [PlanState::Cancelled, PlanState::Done] {
        plan.state = state;
        assert!(plan.waiting().is_empty());
    }
}

#[test]
fn a_failed_branch_and_a_refused_merge_wait_but_a_merge_in_progress_does_not() {
    let merging = |id, phase| Branch {
        state: BranchState::Ready {
            summary: String::new(),
            merging: Some(phase),
        },
        ..Branch::new(branch(id, vec![]))
    };
    let refused = Merging::Refused(Refusal {
        reason: "Conflict".into(),
        printed: None,
    });
    let mut failed = Branch::new(branch("pr-10", vec![]));
    failed.state = BranchState::Failed {
        reason: "No folder".into(),
    };
    let plan = plan(vec![
        failed,
        merging("pr-1", Merging::Checking),
        merging("pr-2", refused),
        merging(
            "pr-3",
            Merging::Joining {
                onto: None,
                work: None,
            },
        ),
    ]);
    let rows = plan.waiting();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0].what,
        WaitingItem::Branch(plan.id, &BranchId("pr-2".into()), BranchWait::Refused)
    );
    assert_eq!(
        rows[1].what,
        WaitingItem::Branch(plan.id, &BranchId("pr-10".into()), BranchWait::Failed)
    );
}

#[test]
fn a_failed_step_only_waits_for_the_user_when_nobody_leads_the_branch() {
    let mut running = Branch::new(branch("api", vec![step("write", "Make it")]));
    running.state = BranchState::Working;
    running.steps[0].state = StepState::Failed {
        reason: "Stopped".into(),
    };
    let mut plan = plan(vec![running]);
    assert!(plan.waiting().is_empty());
    plan.branches[0].manager = None;
    assert_eq!(
        plan.waiting()[0].what,
        WaitingItem::Branch(plan.id, &plan.branches[0].id, BranchWait::Failed)
    );
}

#[test]
fn the_oldest_wait_comes_first_and_undated_items_have_a_fixed_order() {
    assert!(ProjectState::default().waiting().is_empty());
    let mut report = Branch::new(branch("report", vec![]));
    report.state = BranchState::ready("Read this");
    let ready = plan(vec![report]);
    let proposed = |id| Plan {
        id: PlanId(id),
        state: PlanState::Proposed,
        proposed_ms: 20,
        ..plan(vec![])
    };
    let asking = |address: &str, since_ms| Agent {
        address: address.into(),
        status: AgentStatus::NeedsUser(Need::Screen),
        needs_user_since_ms: since_ms,
        ..Agent::default()
    };
    let file = |name: &str| FileProblem {
        path: name.into(),
        problem: "Unreadable".into(),
    };
    let state = ProjectState {
        plans: vec![proposed(10), ready, proposed(2)],
        agents: vec![
            asking("t10", None),
            asking("t1", Some(9)),
            asking("t2", None),
            Agent {
                status: AgentStatus::AtLimit,
                ..Agent::default()
            },
            Agent {
                address: "t3".into(),
                status: AgentStatus::Error,
                needs_user_since_ms: Some(30),
                ..Agent::default()
            },
        ],
        problems: vec![file("b"), file("a")],
        ..ProjectState::default()
    };
    let mut reversed = state.clone();
    reversed.plans.reverse();
    reversed.agents.reverse();
    reversed.problems.reverse();
    let waiting = state.waiting();
    assert_eq!(waiting, reversed.waiting());
    let items = waiting.iter().map(|item| item.what).collect::<Vec<_>>();
    assert_eq!(
        items,
        [
            WaitingItem::Agent(&state.agents[1]),
            WaitingItem::Approval(PlanId(2)),
            WaitingItem::Approval(PlanId(10)),
            WaitingItem::Agent(&state.agents[4]),
            WaitingItem::Branch(PlanId(1), &BranchId("report".into()), BranchWait::Read),
            WaitingItem::Agent(&state.agents[2]),
            WaitingItem::Agent(&state.agents[0]),
            WaitingItem::File(&state.problems[1]),
            WaitingItem::File(&state.problems[0]),
        ]
    );
}

#[test]
fn a_branch_that_only_looks_hands_on_what_is_before_it() {
    let look = |id: &str| StepDraft {
        kind: StepKind::Read,
        ..step(id, "Look")
    };
    let after = |id: &str, steps: Vec<StepDraft>, before: &[&str]| {
        Branch::new(BranchDraft {
            after: before.iter().map(|id| BranchId((*id).into())).collect(),
            ..branch(id, steps)
        })
    };
    let plan = plan(vec![
        after("api", vec![step("code", "Write")], &[]),
        after("docs", vec![step("text", "Write")], &[]),
        after("pull-request", vec![look("read")], &[]),
        after("review", vec![look("read")], &["api", "docs"]),
        after("repair", vec![step("code", "Write")], &["pull-request"]),
        after("rest", vec![step("code", "Write")], &["review", "docs"]),
    ]);
    let builds_on = |id: &str| {
        let branch = plan.branch(&BranchId(id.into())).unwrap();
        let before = plan.builds_on(branch).into_iter();
        before.map(|it| it.id.0.as_str()).collect::<Vec<_>>()
    };
    assert_eq!(builds_on("review"), ["api", "docs"]);
    assert!(builds_on("repair").is_empty());
    assert_eq!(builds_on("rest"), ["api", "docs"], "each of them once");
}

#[test]
fn what_is_said_for_an_agent_does_not_make_it_another_one() {
    let on = |model: &str, why: Option<&str>| AgentChoice::Saved {
        name: "writer".into(),
        model: Some(model.into()),
        effort: None,
        why: why.map(str::to_owned),
    };
    assert!(on("opus", Some("It is hard")).runs_like(&on("opus", None)));
    assert!(!on("opus", None).runs_like(&on("haiku", None)));
    assert!(!on("opus", None).runs_like(&saved("writer")));
}

#[test]
fn a_step_reads_as_one_object() {
    let mut step = Step::new(StepDraft {
        kind: StepKind::Review {
            reviews: StepId("api".into()),
        },
        ..step("look", "Is it right?")
    });
    step.state = StepState::InReview {
        answer: "Added".into(),
    };
    let json = serde_json::to_value(&step).unwrap();
    assert_eq!(json["id"], "look");
    assert_eq!(json["does"], "review");
    assert_eq!(json["reviews"], "api");
    assert_eq!(json["who"]["name"], "writer");
    assert_eq!(json["agent"], serde_json::Value::Null);
    assert_eq!(json["state"]["step"], "in_review");
    assert!(json.get("advice").is_none());
    assert_eq!(serde_json::from_value::<Step>(json).unwrap(), step);
    step.draft.advice = Some(crate::Advice::Answer(crate::RequestId(17)));
    let json = serde_json::to_value(&step).unwrap();
    assert_eq!(json["advice"], 17);
    assert_eq!(serde_json::from_value::<Step>(json).unwrap(), step);
}

#[test]
fn a_change_leaves_the_same_steps_alone_and_starts_different_ones_again() {
    let mut before = Branch::new(branch(
        "pr-1",
        vec![
            step("done", "a"),
            step("same", "b"),
            step("other", "c"),
            step("gone", "d"),
        ],
    ));
    before.state = BranchState::Working;
    before.steps[0].state = done();
    before.steps[1].state = StepState::Working;
    before.steps[2].state = StepState::Working;
    for step in &before.steps {
        before.screens.push(BranchScreen {
            who: None,
            step: step.draft.id.clone(),
            commit: Some("abc".into()),
            done_ms: 42,
            file: "screen.json".into(),
            changes: Default::default(),
            joined: false,
        });
    }
    let plan = plan(vec![before.clone()]);

    let mut draft = before.draft();
    draft.steps = vec![step("same", "b"), step("other", "c2"), step("new", "e")];
    let after = plan.follow(vec![draft]);

    assert_eq!(after[0].screens, before.screens[..2]);
    assert_eq!(
        after[0]
            .steps
            .iter()
            .map(|step| (step.draft.id.0.as_str(), &step.state))
            .collect::<Vec<_>>(),
        [
            ("done", &done()),
            ("same", &StepState::Working),
            ("other", &StepState::Waiting),
            ("new", &StepState::Waiting),
        ]
    );
}

#[test]
fn a_ready_branch_with_a_new_step_works_again() {
    let mut ready = Branch::new(branch("pr-1", vec![step("api", "a")]));
    ready.state = BranchState::ready("All there");
    ready.steps[0].state = done();
    let plan = plan(vec![ready.clone()]);

    assert_eq!(plan.follow(vec![ready.draft()]), [ready.clone()]);

    let mut more = ready.draft();
    more.steps.push(step("docs", "b"));
    assert_eq!(plan.follow(vec![more])[0].state, BranchState::Working);
}

#[test]
fn a_change_from_above_keeps_what_the_manager_planned() {
    let mut led = Branch::new(branch("pr-1", vec![]));
    led.state = BranchState::Working;
    let proposed = led.draft();
    led.steps = vec![Step::new(step("api", "a")), Step::new(step("docs", "b"))];
    led.steps[0].state = StepState::Working;
    let plan = plan(vec![led.clone()]);
    assert_eq!(plan.follow(vec![proposed.clone()]), [led.clone()]);

    led.state = BranchState::ready("All there");
    for step in &mut led.steps {
        step.state = done();
    }
    let plan = self::plan(vec![led.clone()]);
    assert_eq!(plan.follow(vec![proposed.clone()])[0].state, led.state);
    let more = BranchDraft {
        goal: "Make it work on Sundays too".into(),
        ..proposed
    };
    let after = plan.follow(vec![more]);
    assert_eq!(after[0].state, BranchState::Working);
    assert_eq!(after[0].steps, led.steps);
}

#[test]
fn a_branch_that_is_left_out_is_dropped_once_it_has_begun() {
    let mut begun = Branch::new(branch("pr-1", vec![step("api", "a")]));
    begun.state = BranchState::Working;
    let waiting = Branch::new(branch("pr-2", vec![step("api", "a")]));
    let mut merged = Branch::new(branch("pr-3", vec![step("api", "a")]));
    merged.state = BranchState::Merged {
        into: None,
        summary: String::new(),
        commit: None,
    };
    let plan = plan(vec![begun, waiting, merged]);

    let after = plan.follow(vec![branch("pr-4", vec![step("api", "a")])]);
    assert_eq!(
        after
            .iter()
            .map(|branch| (branch.id.0.as_str(), &branch.state))
            .collect::<Vec<_>>(),
        [
            ("pr-1", &BranchState::Dropped),
            ("pr-4", &BranchState::Waiting),
            (
                "pr-3",
                &BranchState::Merged {
                    into: None,
                    summary: String::new(),
                    commit: None,
                }
            ),
        ]
    );
}

#[test]
fn a_branch_shows_what_is_most_urgent_in_it() {
    let mut branch = Branch::new(branch("pr-1", vec![step("api", "a"), step("docs", "b")]));
    branch.manager = None;
    branch.state = BranchState::Working;
    branch.steps[0].state = StepState::Failed {
        reason: "no".into(),
    };
    let seated = |status, branch: &str| Agent {
        address: "t1".into(),
        name: "pr-1-docs".into(),
        status,
        seat: Some(Seat::Employee {
            plan: PlanId(1),
            branch: BranchId(branch.into()),
            step: StepId("docs".into()),
        }),
        ..Agent::default()
    };
    let asks = AgentStatus::NeedsUser(Need::Screen);

    assert_eq!(branch.standing(PlanId(1), &[]), Standing::Failed);
    assert_eq!(
        branch.standing(PlanId(1), &[seated(asks.clone(), "pr-1")]),
        Standing::NeedsYou
    );
    for elsewhere in [
        branch.standing(PlanId(1), &[seated(asks.clone(), "pr-2")]),
        branch.standing(PlanId(2), &[seated(asks, "pr-1")]),
    ] {
        assert_eq!(elsewhere, Standing::Failed);
    }
    branch.manager = Some(BranchManager {
        choice: saved("lead"),
        agent: None,
    });
    assert_eq!(branch.standing(PlanId(1), &[]), Standing::Working);

    let at_limit = seated(AgentStatus::AtLimit, "pr-1");
    let works = seated(AgentStatus::Working, "pr-1");
    let agents = [at_limit, works];
    assert_eq!(branch.standing(PlanId(1), &agents), Standing::Working);
    assert_eq!(branch.standing(PlanId(1), &agents[..1]), Standing::Waiting);
}
