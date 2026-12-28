use agent_hub_client::{
    Account, Agent, AgentChoice, AgentStatus, Attempt, Audience, Base, Branch, BranchDraft,
    BranchId, BranchPlace, BranchState, InstalledCli, Limit, Merging, Model, Need, NewAgent,
    Outcome, Overlap, Party, Plan, PlanId, PlanState, ProjectState, Refusal, Request, RequestId,
    Role, Rules, SavedAgent, SavedTeam, Seat, StepDraft, StepId, StepKind, StepState, Tool,
    Typical, now_ms,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::schema::Problems;
use super::*;

const MANAGER: Audience = Audience::Role(Role::ProjectManager);

fn listed(tool: Tool, audience: Audience, project: &ProjectState) -> Value {
    definitions::listed(tool, audience, project, &Choices::of(project))
}

fn read_partly<T: schemars::JsonSchema + DeserializeOwned>(
    arguments: Map<String, Value>,
    project: &ProjectState,
) -> (T, Problems) {
    let mut problems = Problems::default();
    let input = schema::read(arguments, &Choices::of(project), &mut problems);
    (input.expect("it can be read"), problems)
}

fn model(id: &str, efforts: &[&str]) -> Model {
    Model {
        efforts: efforts.iter().map(|effort| effort.to_string()).collect(),
        ..Model::new(id, format!("{} 5", id.to_uppercase()))
    }
}

fn saved(name: &str, cli: Option<&str>, purpose: Option<&str>) -> SavedAgent {
    SavedAgent {
        name: name.into(),
        cli: cli.map(str::to_owned),
        purpose: purpose.map(str::to_owned),
        ..SavedAgent::default()
    }
}

/// Runs on Claude and has a model and an effort of its own.
fn on_opus(name: &str, purpose: Option<&str>) -> SavedAgent {
    SavedAgent {
        model: Some("opus".into()),
        effort: Some("low".into()),
        ..saved(name, Some("claude"), purpose)
    }
}

fn project() -> ProjectState {
    let plan_roles = vec![
        Role::BranchManager,
        Role::Writer,
        Role::Reviewer,
        Role::Tester,
        Role::Reader,
    ];
    ProjectState {
        project: "shop".into(),
        connected: true,
        clis: vec![
            InstalledCli {
                id: "claude".into(),
                name: "Claude Code".into(),
                roles: plan_roles,
                models: Some(vec![
                    model("opus", &["low", "high"]),
                    model("haiku", &["low"]),
                ]),
                account: None,
            },
            InstalledCli {
                id: "codex".into(),
                name: "Codex".into(),
                roles: vec![Role::Writer],
                ..InstalledCli::default()
            },
            InstalledCli {
                id: "amp".into(),
                name: "Amp".into(),
                roles: vec![],
                ..InstalledCli::default()
            },
        ],
        saved: vec![
            on_opus("lead", None),
            saved("maker", Some("codex"), Some("Writes code")),
            on_opus("checker", Some("Reviews code")),
            saved("script", None, None),
        ],
        teams: vec![SavedTeam {
            name: "careful".into(),
            purpose: "For risky changes".into(),
            manager: Some(choice("lead")),
            steps: vec![],
            limit: 5,
            for_all_projects: true,
        }],
        ..ProjectState::default()
    }
}

fn choice(name: &str) -> AgentChoice {
    AgentChoice::saved(name)
}

fn arguments(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(arguments) => arguments,
        other => panic!("{other} is no object"),
    }
}

#[test]
fn reply_takes_places_and_certainty_only_when_given() {
    use super::definitions::Input;
    let choices = Choices::of(&project());
    let read = |value| {
        let mut problems = Problems::default();
        let input = input::Reply::read(arguments(value), &choices, &mut problems).unwrap();
        (input, problems)
    };
    let (plain, problems) = read(json!({"id":"14-abcd", "text":"Done"}));
    problems.check().unwrap();
    assert_eq!(plain.places, None);
    assert_eq!(plain.sure, None);
    let (reply, problems) = read(json!({
        "id":14, "text":"Done", "places":[{}, "src/main.rs:12"], "sure":"proven"
    }));
    problems.check().unwrap();
    assert_eq!(reply.places, Some(vec!["src/main.rs:12".to_owned()]));
    assert_eq!(reply.sure, Some(agent_hub_client::Sure::Proven));
    let (_, problems) = read(json!({"id":14, "text":"Done", "sure":"maybe"}));
    assert!(problems.check().is_err());
}

#[test]
fn chats_of_different_projects_are_offered_no_team_of_one_of_them() {
    let project = project();
    let offered = |choices: &Choices| {
        let tool = Tool::ProposePlan;
        definitions::listed(tool, Audience::Leading, &project, choices).to_string()
    };
    assert!(offered(&Choices::of(&project)).contains("careful"));
    let everywhere = offered(&Choices::everywhere(&project));
    assert!(!everywhere.contains("careful"));
    assert!(
        everywhere.contains("codex"),
        "what is installed is the same"
    );
}

fn propose(value: Value) -> Result<Vec<BranchDraft>, String> {
    let project = project();
    let (input, mut problems) = read_partly::<input::ProposePlan>(arguments(value), &project);
    let branches = drafts::branches(input.branches, None, &project, &mut problems);
    match problems.check() {
        Ok(()) => Ok(branches),
        Err(error) => Err(error.to_string()),
    }
}

#[test]
fn advice_names_one_running_chat_or_an_existing_answer() {
    let mut project = project();
    let mira = Agent {
        name: "Mira".into(),
        address: "t9".into(),
        created_ms: 91,
        has_tools: true,
        ..Default::default()
    };
    let read = |project: &ProjectState,
                advice: Value|
     -> Result<agent_hub_client::Advice, String> {
        let value = plan_of(json!([branch(
            json!({"steps": [step(json!({"advice": advice}))]})
        )]));
        let (proposal, mut problems) = read_partly::<input::ProposePlan>(arguments(value), project);
        let branches = drafts::branches(proposal.branches, None, project, &mut problems);
        problems.check().map_err(|error| error.to_string())?;
        Ok(branches[0].steps[0].advice.clone().unwrap())
    };
    let ask = |chat: &str| json!({"ask":chat, "question":"Where?"});
    assert_eq!(
        read(&project, json!(17)).unwrap(),
        agent_hub_client::Advice::Answer(RequestId(17))
    );
    assert!(
        read(&project, ask("maker"))
            .unwrap_err()
            .contains("runs in this project")
    );
    project.agents.push(mira.clone());
    assert!(
        words::everybody(&project, None, Some(Role::ProjectManager), 0).contains("can give advice")
    );
    assert!(!words::running(&mira, true).contains("can give advice"));
    let expected = agent_hub_client::Advice::Ask {
        chat: agent_hub_client::TerminalId {
            address: "t9".into(),
            created_ms: 91,
        },
        name: "Mira".into(),
        question: "Where?".into(),
    };
    assert_eq!(read(&project, ask("Mira")).unwrap(), expected);
    for invalid in [
        json!({"ask":"Mira"}),
        json!({"ask":"Mira","question":" "}),
        json!({"question":"Where?"}),
        json!({"ask":"Mira","question":"Where?","extra":1}),
        json!(-1),
    ] {
        assert!(read(&project, invalid).is_err());
    }
    project.agents.push(Agent {
        address: "t10".into(),
        ..mira
    });
    let problem = read(&project, ask("Mira")).unwrap_err();
    assert!(
        problem.contains("t9") && problem.contains("t10"),
        "{problem}"
    );
    assert_eq!(read(&project, ask("t9")).unwrap(), expected);
    project.agents[0].has_tools = false;
    assert!(read(&project, ask("t9")).unwrap_err().contains("tools"));
    project.agents[1].seat = Some(Seat::ProjectManager);
    assert!(read(&project, ask("t10")).unwrap_err().contains("role"));
}

fn step(value: Value) -> Value {
    let mut step = arguments(json!({
        "id": "code", "title": "Code", "task": "Write it", "agent": { "name": "maker" },
        "does": "write",
    }));
    step.extend(arguments(value));
    if step["does"] == "write" && !step.contains_key("check") {
        step.entry("no_check").or_insert(json!(true));
    }
    Value::Object(step)
}

fn branch(value: Value) -> Value {
    let mut branch = arguments(json!({ "id": "pr-1", "title": "One", "goal": "It works" }));
    branch.extend(arguments(value));
    Value::Object(branch)
}

fn plan_of(branches: Value) -> Value {
    json!({ "title": "Work", "user_asked": "Do it", "why_this_team": "It is small", "branches": branches })
}

/// The problems that a plan is refused with.
fn problems(branches: Value) -> Vec<String> {
    let refusal = propose(plan_of(branches)).expect_err("this plan has mistakes");
    let mut lines = refusal.lines();
    assert_eq!(
        lines.next(),
        Some("Nothing was done. Correct this and call the tool again:")
    );
    lines
        .map(|line| line.trim_start_matches("- ").to_owned())
        .collect()
}

#[test]
fn a_plan_becomes_what_the_hub_takes() {
    let branches = propose(plan_of(json!([
        branch(json!({
            "steps": [
                step(json!({ "check": "cargo test" })),
                step(json!({
                    "id": "look", "does": "review", "reviews": "code", "advice": 17,
                    "agent": {
                        "name": "checker", "model": "opus", "effort": "high",
                        "why_not_its_own": "It is about money",
                    },
                })),
            ],
            "starts_from": "#12",
            "employees_at_once": 2,
        })),
        branch(json!({ "id": "pr-2", "manager": { "name": "lead" }, "after": ["pr-1"] })),
        branch(json!({ "id": "pr-3", "team": "careful", "starts_from": "main" })),
    ])))
    .unwrap();

    let draft = |id: &str| BranchDraft {
        id: BranchId(id.into()),
        title: "One".into(),
        goal: "It works".into(),
        staffing: None,
        manager: Some(choice("lead")),
        steps: vec![],
        after: vec![],
        from: Base::Project,
        limit: 3,
    };
    let code = StepDraft {
        id: StepId("code".into()),
        title: "Code".into(),
        task: "Write it".into(),
        advice: None,
        who: choice("maker"),
        kind: StepKind::Write {
            check: Some("cargo test".into()),
        },
        after: vec![],
    };
    let look = StepDraft {
        id: StepId("look".into()),
        advice: Some(agent_hub_client::Advice::Answer(RequestId(17))),
        who: AgentChoice::Saved {
            name: "checker".into(),
            model: None,
            effort: Some("high".into()),
            why: Some("It is about money".into()),
        },
        kind: StepKind::Review {
            reviews: StepId("code".into()),
        },
        ..code.clone()
    };
    assert_eq!(
        branches,
        [
            BranchDraft {
                manager: None,
                steps: vec![code, look],
                from: Base::PullRequest(12),
                limit: 2,
                ..draft("pr-1")
            },
            BranchDraft {
                after: vec![BranchId("pr-1".into())],
                ..draft("pr-2")
            },
            BranchDraft {
                from: Base::Commit("main".into()),
                limit: 5,
                ..draft("pr-3")
            },
        ]
    );
}

#[test]
fn small_mistakes_that_can_only_mean_one_thing_are_put_right() {
    let sloppy = propose(json!({
        "title": "Work", "user_asked": "Do it",
        "why_this_team": "It is small",
        // One branch instead of a list, and written as text.
        "branches": branch(json!({
            "id": "PR 1",
            "manager": null,
            "team": "",
            "employees_at_once": "2",
            "steps": [
                step(json!({ "id": 1, "after": null, "agent": { "name": "Maker" } })),
                step(json!({
                    "id": "look",
                    "does": "Review",
                    "reviews": 1,
                    // It would wait for itself.
                    "after": "1",
                    "agent": { "name": "checker", "model": "OPUS 5", "new": null },
                })),
            ],
        })).to_string(),
    }))
    .unwrap();
    let exact = propose(plan_of(json!([branch(json!({
        "id": "pr-1",
        "employees_at_once": 2,
        "steps": [
            step(json!({ "id": "1" })),
            step(json!({
                "id": "look",
                "does": "review",
                "reviews": "1",
                "agent": { "name": "checker", "model": "opus" },
            })),
        ],
    }))])))
    .unwrap();
    assert_eq!(sloppy, exact);
}

#[test]
fn all_mistakes_are_said_at_once_with_their_place_and_what_is_possible() {
    assert_eq!(
        problems(json!([
            { "id": "pr-1", "title": "One", "colour": "red", "steps": [
                step(json!({ "agent": { "name": "nobody" }, "after": ["later"] })),
                step(json!({ "id": "look", "does": "judge" })),
                step(json!({ "id": "look", "does": "review", "agent": { "name": "maker" } })),
            ]},
            branch(json!({ "after": "pr-9", "starts_from": "#main" })),
        ])),
        [
            "branches[0].goal: is missing",
            "branches[0].steps[1].does: there is no \"judge\". Choose from: write, review, test, read",
            "branches[0].colour: does not exist. What can be set here: id, title, goal, staffing, \
             manager, steps, team, after, starts_from, employees_at_once",
            "branches[1].id: pr-1 is used twice",
            "branches[0].steps[2].id: look is used twice",
            "branches[0].steps[0].after[0]: there is no \"later\". There is: code, look",
            "branches[0].steps[0].agent: there is no agent \"nobody\". These are saved: lead, maker, \
             checker, script. Describe a new one in `new`",
            "branches[0].steps[2].reviews: is missing: the id of the step whose work it judges",
            "branches[0].steps[2].agent: it runs on codex, which can't be set up to review. What can \
             review: claude",
            "branches[1].after[0]: there is no \"pr-9\". There is: pr-1",
            "branches[1].starts_from: has to be a git branch, or `#` with the number of a pull \
             request",
            "branches[1]: nobody works on it. Give it a `manager` or `steps`",
        ]
    );
}

#[test]
fn a_mistake_of_shape_says_where_the_thing_goes() {
    let new = json!({ "cli": "codex", "instructions": "x", "why": "y", "model": "opus" });
    let review = json!({
        "id": "look", "does": "review", "reviews": "code", "agent": { "name": "checker" },
    });
    assert_eq!(
        problems(json!([
            branch(json!({ "steps": [step(json!({ "agent": { "name": "fresh", "new": new } }))] })),
            branch(json!({ "id": "pr-2", "steps": [step(review)] })),
        ])),
        [
            "branches[0].steps[0].agent.new.model: does not exist here: model and effort go beside \
             `name`",
            "branches[1].steps[0].reviews: there is no \"code\". There is: look. `reviews` names a \
             step of the same branch: put the review into the branch of the work it reads",
        ]
    );
}

#[test]
fn no_step_takes_the_folder_of_its_branch() {
    let steps = json!([step(json!({ "id": "Branch" }))]);
    assert_eq!(
        problems(json!([branch(json!({ "steps": steps }))])),
        [
            "branches[0].steps[0].id: a step can't be called branch, because the folder of the branch is"
        ]
    );
}

#[test]
fn an_agent_has_to_be_able_to_do_its_step() {
    let problem = |changes: Value| {
        let problems = problems(json!([branch(json!({ "steps": [step(changes)] }))]));
        assert_eq!(problems.len(), 1, "{problems:?}");
        problems[0].replace("branches[0].steps[0].", "")
    };
    for (changes, expected) in [
        (
            json!({ "agent": { "name": "script" } }),
            "agent: script runs a command of the user's own, so it can't be part of a plan",
        ),
        (
            json!({ "agent": { "name": "checker", "model": "gpt" } }),
            "agent.model: claude has no model \"gpt\". It has: opus, haiku",
        ),
        (
            json!({ "agent": {
                "name": "checker", "model": "haiku", "effort": "high", "why_not_its_own": "It is easy",
            } }),
            "agent.effort: haiku has no \"high\". It has: low",
        ),
        (
            json!({ "agent": { "name": "checker", "model": "haiku" } }),
            "agent.why_not_its_own: is missing. The user has checker on opus, low, so leave out \
             `model` and `effort`, or say what about this work needs another one",
        ),
        (
            json!({ "does": "read", "agent": { "name": "checker" }, "check": "ls" }),
            "check: only a step that writes has a check",
        ),
        (
            json!({ "check": "", "no_check": false }),
            "check: is missing: the shell command that shows that the work is right. Set \
             `no_check` if nothing can be run for it",
        ),
        (
            json!({ "reviews": "code" }),
            "reviews: only a step that does `review` has this",
        ),
        (
            json!({ "agent": { "name": "new", "new": { "cli": "amp", "instructions": "x", "why": "y" } } }),
            "agent.new.cli: there is no \"amp\". Choose from: claude, codex",
        ),
        (
            json!({ "agent": { "name": "maker", "new": { "cli": "codex", "instructions": "x", "why": "y" } } }),
            "agent: there is a saved agent maker already. Leave `new` out to take it, or choose \
             another name",
        ),
    ] {
        assert_eq!(problem(changes), expected);
    }
}

#[test]
fn a_saved_agent_that_is_given_its_own_model_is_just_that_agent() {
    let agent = json!({
        "name": "checker", "model": "Opus", "effort": "low", "why_not_its_own": "It fits",
    });
    let steps = json!([step(json!({ "agent": agent }))]);
    let branches = propose(plan_of(json!([branch(json!({ "steps": steps }))]))).unwrap();
    assert_eq!(branches[0].steps[0].who, choice("checker"));
}

#[test]
fn a_new_agent_is_described_once_and_named_after_that() {
    let new = json!({ "cli": "claude", "instructions": "You test.", "why": "Nobody tests" });
    let described = json!({ "name": "Tester", "model": "haiku", "effort": "low", "new": new });
    let steps = json!([
        step(json!({ "agent": { "name": "tester" } })),
        step(json!({ "id": "more", "agent": described })),
    ]);
    let branches = propose(plan_of(json!([branch(json!({ "steps": steps }))]))).unwrap();
    let tester = AgentChoice::New(NewAgent {
        name: "tester".into(),
        cli: "claude".into(),
        model: Some("haiku".into()),
        effort: Some("low".into()),
        instructions: "You test.".into(),
        why: "Nobody tests".into(),
    });
    let who = branches[0].steps.iter().map(|step| step.who.clone());
    assert_eq!(who.collect::<Vec<_>>(), [tester.clone(), tester]);

    let other = json!({ "cli": "codex", "instructions": "You test.", "why": "Nobody tests" });
    let steps = json!([
        step(json!({ "agent": described })),
        step(json!({ "id": "more", "agent": { "name": "tester", "new": other } })),
    ]);
    assert_eq!(
        problems(json!([branch(json!({ "steps": steps }))])),
        [
            "branches[0].steps[1].agent: tester is described twice, and not in the same way. \
             Describe it once and only name it after that",
        ]
    );
}

#[test]
fn a_new_agent_has_the_model_and_effort_that_each_step_needs() {
    let new = json!({ "cli": "claude", "instructions": "You write.", "why": "Nobody writes" });
    let described = json!({ "name": "coder", "model": "opus", "effort": "high", "new": new });
    let steps = |last: Value| {
        json!([branch(json!({ "steps": [
            step(json!({ "agent": described })),
            step(json!({ "id": "docs", "agent": last })),
        ] }))])
    };
    let docs = json!({ "name": "coder", "model": "haiku", "effort": "low" });
    let branches = propose(plan_of(steps(docs))).unwrap();
    let runs_on = branches[0].steps.iter().map(|step| match &step.who {
        AgentChoice::New(agent) => (agent.model.as_deref(), agent.effort.as_deref()),
        AgentChoice::Saved { .. } => panic!("it is new"),
    });
    assert_eq!(
        runs_on.collect::<Vec<_>>(),
        [(Some("opus"), Some("high")), (Some("haiku"), Some("low"))]
    );
    assert_eq!(
        problems(steps(json!({ "name": "coder", "model": "haiku" }))),
        ["branches[0].steps[1].agent.effort: haiku has no \"high\". It has: low"]
    );
}

#[test]
fn somebody_has_to_decide_about_the_model() {
    let mut project = project();
    // The user saved it without a model, so it would run on whatever Claude takes.
    project.saved[2] = saved("checker", Some("claude"), None);
    let problems_of = |agent: Value| {
        let plan = plan_of(json!([branch(
            json!({ "steps": [step(json!({ "agent": agent }))] })
        )]));
        let (input, mut problems) = read_partly::<input::ProposePlan>(arguments(plan), &project);
        drafts::branches(input.branches, None, &project, &mut problems);
        problems.check().err().map(|error| error.to_string())
    };
    let refused = |agent: Value, words: &str| {
        let problems = problems_of(agent).expect("it is refused");
        assert!(problems.contains(words), "{problems}");
    };
    refused(
        json!({ "name": "checker" }),
        "agent.model: is missing, as the agent has none of its own. Choose the one that the work \
         needs. claude has: opus, haiku",
    );
    refused(
        json!({ "name": "checker", "model": "opus" }),
        "agent.effort: is missing, as the agent has none of its own. Choose the one that the work \
         needs. opus has: low, high",
    );
    let chosen = json!({ "name": "checker", "model": "haiku", "effort": "low" });
    assert_eq!(problems_of(chosen), None);
    // Nobody can choose from what is not known.
    assert_eq!(problems_of(json!({ "name": "maker" })), None);
}

/// A plan with `pr-1`, which has the steps `code` and `docs`, and `pr-2` after it.
fn running_plan() -> Plan {
    let branches = propose(plan_of(json!([
        branch(json!({
            "manager": { "name": "lead" },
            "steps": [step(json!({})), step(json!({ "id": "docs", "after": ["code"] }))],
            "employees_at_once": 1,
        })),
        branch(json!({ "id": "pr-2", "manager": { "name": "lead" }, "after": ["pr-1"] })),
    ])));
    Plan {
        state: PlanState::Running,
        ..Plan::new(
            PlanId(3),
            "shop".into(),
            "Work".into(),
            party("t1", "manager"),
            0,
            branches.unwrap().into_iter().map(Branch::new).collect(),
        )
    }
}

fn party(address: &str, name: &str) -> Party {
    Party {
        address: Some(address.into()),
        name: name.into(),
    }
}

fn change(value: Value) -> Result<Vec<BranchDraft>, String> {
    let (project, plan) = (project(), running_plan());
    let mut change = arguments(json!({ "plan": 3, "why": "It is better" }));
    change.extend(arguments(value));
    let (input, mut problems) = read_partly::<input::ChangePlan>(change, &project);
    let plan = Some((&plan, input.drop.as_slice()));
    let branches = drafts::branches(input.branches, plan, &project, &mut problems);
    match problems.check() {
        Ok(()) => Ok(branches),
        Err(error) => Err(error.to_string()),
    }
}

#[test]
fn a_change_leaves_everything_as_it_is_that_it_does_not_name() {
    let before = running_plan().branches;
    let before = before.iter().map(Branch::draft).collect::<Vec<_>>();

    let new = branch(json!({ "id": "pr-3", "team": "careful", "after": "pr-2" }));
    let after = change(json!({ "branches": [new] })).unwrap();
    assert_eq!(after[..2], before[..]);
    assert_eq!(after[2].after, [BranchId("pr-2".into())]);

    let other = branch(json!({ "goal": "More", "steps": [step(json!({ "task": "Again" }))] }));
    let after = change(json!({ "branches": [other] })).unwrap();
    let mut expected = before;
    expected[0].goal = "More".into();
    expected[0].steps[0].task = "Again".into();
    assert_eq!(after, expected);
}

#[test]
fn what_is_dropped_is_waited_for_by_nobody() {
    let after = change(json!({ "drop": "pr-1" })).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!((after[0].id.0.as_str(), &after[0].after), ("pr-2", &vec![]));

    let after = change(json!({ "drop": ["pr-1/code"] })).unwrap();
    let steps = after[0]
        .steps
        .iter()
        .map(|step| (step.id.0.as_str(), step.after.len()));
    assert_eq!(steps.collect::<Vec<_>>(), [("docs", 0)]);

    assert!(
        change(json!({ "drop": ["pr-7"] }))
            .unwrap_err()
            .contains("drop[0]: there is no \"pr-7\". There is: pr-1, pr-1/code, pr-1/docs, pr-2")
    );
}

#[test]
fn a_branch_manager_changes_single_steps() {
    let (project, branch) = (project(), running_plan().branches.remove(0));
    let input =
        json!({ "steps": step(json!({ "id": "tests", "after": ["code"] })), "drop": "docs" });
    let (input, mut problems) = read_partly::<input::PlanBranch>(arguments(input), &project);
    let input::PlanBranch { steps, drop, .. } = input;
    let steps = drafts::steps(steps, &drop, &branch, &project, &mut problems);
    problems.check().unwrap();
    assert_eq!(steps[0], branch.steps[0].draft);
    assert_eq!(steps[1].id.0, "tests");
    assert_eq!(steps.len(), 2);
}

#[test]
fn whoever_judges_gives_a_verdict_and_nobody_else_does() {
    let project = project();
    let finish =
        |role: Role| listed(Tool::Finish, Audience::Role(role), &project)["inputSchema"].clone();
    for role in [Role::Reviewer, Role::Tester] {
        assert_eq!(finish(role)["required"], json!(["verdict", "answer"]));
        assert_eq!(
            finish(role)["properties"]["verdict"]["enum"],
            json!(["good", "needs_changes"])
        );
    }
    let is_so = &finish(Role::Runner)["properties"]["is_so"];
    assert_eq!(is_so["enum"], json!(["yes", "no", "unclear"]));
    assert_eq!(finish(Role::Runner)["required"], json!(["is_so", "answer"]));
    for role in [Role::Writer, Role::Reader, Role::BranchManager] {
        assert_eq!(finish(role)["required"], json!(["answer"]));
        assert!(finish(role)["properties"].get("verdict").is_none());
    }
    let review = json!({ "verdict": "Needs changes", "answer": "a.rs:1 is wrong" });
    let (review, problems) = read_partly::<input::FinishVerdict>(arguments(review), &project);
    problems.check().unwrap();
    assert_eq!(
        review.verdict,
        Some(agent_hub_client::Verdict::NeedsChanges)
    );
}

#[test]
fn everybody_can_choose_only_a_memory_that_they_have() {
    let about = |audience| {
        let schema = &listed(Tool::Remember, audience, &project())["inputSchema"];
        schema["properties"]["about"]["enum"].clone()
    };
    assert_eq!(about(MANAGER), json!(["project", "yourself"]));
    let on_a_branch = Audience::Role(Role::Writer);
    let all = json!(["branch", "project", "yourself"]);
    assert_eq!(about(on_a_branch), all);
    // Nothing is kept of a chat of the user's own, also when it leads the project.
    for audience in [Audience::Own, Audience::Leading] {
        assert_eq!(about(audience), Value::Null);
    }
}

#[test]
fn a_schema_is_plain_and_says_what_can_be_chosen() {
    let schema = schema::schema_of::<input::ProposePlan>(&Choices::of(&project()));
    let text = schema.to_string();
    for noise in [
        "$ref",
        "$defs",
        "anyOf",
        "oneOf",
        "null",
        "choices",
        "\"default\"",
    ] {
        assert!(!text.contains(noise), "{noise} in {text}");
    }
    let branch = &schema["properties"]["branches"]["items"];
    assert_eq!(branch["required"], json!(["id", "title", "goal"]));
    assert_eq!(branch["additionalProperties"], false);
    assert_eq!(branch["properties"]["team"]["enum"], json!(["careful"]));
    let step = &branch["properties"]["steps"]["items"];
    assert_eq!(
        step["required"],
        json!(["id", "title", "task", "agent", "does"])
    );
    assert_eq!(step["properties"]["does"]["type"], "string");
    let advice = &step["properties"]["advice"];
    assert_eq!(advice["type"], json!(["integer", "object"]));
    assert_eq!(advice["required"], json!(["ask", "question"]));
    assert_eq!(
        step["properties"]["agent"]["properties"]["new"]["properties"]["cli"]["enum"],
        json!(["claude", "codex"])
    );
}

#[test]
fn every_field_that_is_not_obvious_is_described() {
    fn undescribed(schema: &Value, at: &str, found: &mut Vec<String>) {
        for (name, field) in schema["properties"].as_object().into_iter().flatten() {
            let at = format!("{at}.{name}");
            if field.get("description").is_none() {
                found.push(at.clone());
            }
            undescribed(field, &at, found);
            undescribed(&field["items"], &at, found);
        }
    }
    let mut found = Vec::new();
    let roles = Role::ALL.iter().map(|role| Audience::Role(*role));
    for audience in roles.chain([Audience::Own, Audience::Leading]) {
        for tool in audience.tools() {
            let schema = &listed(tool, audience, &project())["inputSchema"];
            undescribed(schema, tool.name(), &mut found);
        }
    }
    found.sort();
    found.dedup();
    // What a branch and an agent are stands in `propose_plan`.
    let elsewhere = ["change_plan.branches.", "try_out.agent."];
    found.retain(|it| !elsewhere.iter().any(|known| it.starts_with(known)));
    assert_eq!(found, ["propose_plan.branches", "tell.message"]);
}

#[test]
fn only_what_is_saved_or_installed_changes_the_tools() {
    let definitions = |project: &ProjectState| {
        let tools = Audience::Own.tools();
        let tools = tools.map(|tool| listed(tool, Audience::Own, project));
        tools.collect::<Value>()
    };
    let mut project = project();
    let before = definitions(&project);
    let text = before.to_string();
    assert!(text.contains("started when asked: lead, maker"), "{text}");
    assert!(text.contains(r#""enum":["careful"]"#), "{text}");

    project.agents.push(Agent::default());
    project.plans.push(running_plan());
    assert_eq!(definitions(&project), before);
    project.saved.pop();
    assert_ne!(definitions(&project), before);
}

#[test]
fn the_list_shows_everything_that_matters() {
    let agent = |address: &str, name: &str, status, seat| Agent {
        address: address.into(),
        name: name.into(),
        cli: Some("claude".into()),
        status,
        seat,
        ..Agent::default()
    };
    let mut project = ProjectState {
        agents: vec![
            agent("t1", "orc", AgentStatus::Working, None),
            agent(
                "t2",
                "pr-1",
                AgentStatus::NeedsUser(Need::Screen),
                Some(Seat::BranchManager {
                    plan: PlanId(3),
                    branch: BranchId("pr-1".into()),
                }),
            ),
        ],
        requests: vec![Request {
            id: RequestId(4),
            project: "shop".into(),
            from: party("t1", "orc"),
            to: party("t2", "pr-1"),
            task: "Task".into(),
            asked_ms: 0,
            finished_ms: None,
            outcome: Outcome::Waiting,
        }]
        .into_iter()
        .chain((5..9).map(|id| Request {
            id: RequestId(id),
            project: "shop".into(),
            from: party("t2", "pr-1"),
            to: party("t1", "orc"),
            task: "Look\nagain".into(),
            asked_ms: 0,
            finished_ms: Some(1),
            outcome: Outcome::Answered {
                text: "Done".into(),
                places: Vec::new(),
                sure: None,
            },
        }))
        .collect(),
        overlaps: vec![Overlap {
            path: "src/a.rs".into(),
            agents: vec![party("t1", "orc"), party("t2", "pr-1")],
        }],
        typical: vec![Typical {
            role: Role::Writer,
            cli: "claude".into(),
            model: Some("opus".into()),
            tokens: 63_900,
            seats: 4,
        }],
        ..project()
    };
    let claude = &mut project.clis[0];
    claude.account = Some(Account {
        plan: Some("Claude Pro".into()),
        limits: vec![Limit {
            name: "5 hours".into(),
            used_percent: 23,
            resets_ms: Some(2 * 60 * 60 * 1_000),
            only_models: Vec::new(),
        }],
    });
    let models = claude.models.as_mut().unwrap();
    models[0].about = Some("For hard work".into());
    assert_eq!(
        words::everybody(&project, project.agent("t1"), None, 0),
        "Running in this project:\n\
         - orc (t1, claude, working, you)\n\
         - pr-1 (t2, claude, needs the user, who has to answer in its terminal, manages pr-1 of \
         plan 3)\n\
         Saved agents:\n\
         - lead (claude, opus, low)\n\
         - maker (codex): Writes code\n\
         - checker (claude, opus, low): Reviews code\n\
         - script (not for plans)\n\
         Saved teams:\n\
         - careful (lead): For risky changes\n\
         Installed command line agents:\n\
         - claude\n  \
           - subscription: Claude Pro\n  \
           - limit: 5 hours, 23% used, new in 2 h\n  \
           - model opus (efforts: low, high): For hard work\n  \
           - model haiku (efforts: low)\n\
         - codex (can only write)\n\
         - amp (not for plans)\n\
         What one agent used for its part of a plan so far, half of them less:\n\
         - write on claude, opus: 64k tokens\n\
         Open requests:\n\
         - 4: orc asked pr-1, has not begun: \"Task\"\n\
         Last requests that are over, whose answers `check_request` shows:\n\
         - 8: pr-1 asked orc: \"Look again\"\n\
         - 7: pr-1 asked orc: \"Look again\"\n\
         - 6: pr-1 asked orc: \"Look again\"\n\
         Worked on by more than one agent and not committed or merged yet:\n\
         - src/a.rs (orc, pr-1)"
    );

    let shown = |role| words::everybody(&project, project.agent("t2"), Some(role), 0);
    let above = shown(Role::ProjectManager);
    assert!(above.contains("Running in this project"), "{above}");
    assert!(!above.contains("amp"), "it can't be in a plan: {above}");
    let below = shown(Role::BranchManager);
    for left_out in ["Running in this", "Open requests", "Worked on by", "amp"] {
        assert!(!below.contains(left_out), "{below}");
    }
    assert!(
        below.contains("write on claude, opus: 64k tokens"),
        "{below}"
    );

    let mut heavy = project.clone();
    heavy.rules = Some(Rules {
        file: "CLAUDE.md".into(),
        tokens: 19_500,
    });
    let told = words::everybody(&heavy, None, Some(Role::ProjectManager), 0);
    assert!(told.contains("CLAUDE.md is about 20k tokens"), "{told}");
}

#[test]
fn models_that_are_good_for_the_same_are_named_together() {
    let mut project = project();
    let model = |id: &str, efforts: &[&str], about: &str| Model {
        id: id.into(),
        name: String::new(),
        efforts: efforts.iter().map(|it| (*it).to_owned()).collect(),
        about: Some(about.into()),
    };
    project.clis[0].models = Some(vec![
        model("opus", &["low", "high"], "For hard work"),
        model("haiku", &["low", "high"], "Fast"),
        model("opus-5", &["low", "high"], "For hard work"),
        model("opus-4", &["low"], "For hard work"),
    ]);
    let list = words::everybody(&project, None, None, 0);
    assert!(
        list.contains(
            "- model opus or opus-5 (efforts: low, high): For hard work\n  \
             - model haiku (efforts: low, high): Fast\n  \
             - model opus-4 (efforts: low): For hard work\n"
        ),
        "{list}"
    );
}

#[test]
fn a_change_does_not_explain_again_what_a_proposal_does() {
    let length = |tool: Tool| listed(tool, MANAGER, &project())["inputSchema"].to_string();
    let (proposal, change) = (length(Tool::ProposePlan), length(Tool::ChangePlan));
    assert!(proposal.contains("merges it back there"), "{proposal}");
    assert!(change.len() * 2 < proposal.len(), "{change}");
    assert!(change.contains("Only what is new or different"), "{change}");
    for part in ["goal", "check", "reviews", "careful", "required"] {
        assert!(change.contains(part), "{change}");
    }
}

#[test]
fn a_stopped_writer_is_not_reported_as_working_on_its_last_commit() {
    let mut plan = running_plan();
    plan.state = PlanState::Cancelled;
    let branch = &mut plan.branches[0];
    branch.state = BranchState::Dropped;
    branch.steps[0].state = StepState::Working;
    branch.steps[0].attempts.push(Attempt {
        commit: Some("7e7698c".into()),
        ..Default::default()
    });
    let report = reports::report_plan(&plan, &ProjectState::default(), MANAGER);
    assert!(report.contains("closed without merging"), "{report}");
    assert!(
        report.contains("Last accepted commit of `code`: 7e7698c"),
        "{report}"
    );
    assert!(!report.contains("working"), "{report}");
    let mut project = project();
    project.plans = vec![plan];
    let error = plans::running_branch(&project, "pr-1").expect_err("stopped");
    assert!(
        error.to_string().contains("Plan 3 was cancelled"),
        "{error}"
    );
}

#[test]
fn a_report_names_the_actual_destination_even_after_the_folder_goes() {
    let mut plan = running_plan();
    let project = ProjectState::default();
    let report = |plan: &Plan| reports::report_plan(plan, &project, MANAGER);
    plan.branches[0].from = Base::Commit("intendo/icons".into());
    assert!(report(&plan).contains("starts_from `intendo/icons`"));
    let branch = &mut plan.branches[0];
    branch.state = BranchState::ready("Ready");
    branch.place = Some(BranchPlace {
        git_branch: "intendo/send".into(),
        into: "intendo/icons".into(),
        started_from: "7e7698c".into(),
        folder: "/work/send".into(),
        pushed: None,
    });
    assert!(report(&plan).contains("`intendo/send` merges into `intendo/icons`"));
    let branch = &mut plan.branches[0];
    branch.place = None;
    branch.state = BranchState::Merged {
        summary: String::new(),
        commit: Some("82d7f09".into()),
        into: Some("intendo/icons".into()),
    };
    assert!(report(&plan).contains("merged into `intendo/icons` at 82d7f09"));
    plan.change = Some(agent_hub_client::PlanChange {
        number: 1,
        by: plan.by.clone(),
        why: "Change the buttons".into(),
        branches: plan.branches.iter().map(Branch::draft).collect(),
        proposed_ms: 1,
    });
    plan.branches.pop();
    assert!(report(&plan).contains("has no work running"));

    plan.branches[0].state = serde_json::from_value(json!({
        "state": "merged", "commit": "82d7f09"
    }))
    .expect("an older plan");
    assert!(report(&plan).contains("destination not recorded"));
}

#[test]
fn a_report_says_how_everything_stands_and_what_to_do() {
    let mut plan = running_plan();
    let project = ProjectState::default();
    plan.branches[0].state = BranchState::Working;
    plan.branches[0].steps[0].state = StepState::done("Added\nit");
    assert_eq!(
        reports::report_plan(&plan, &project, MANAGER),
        "Plan 3, \"Work\", is running.\n\
         - pr-1, \"One\": working\n  \
           - code: done\n  \
           - docs: waiting\n\
         - pr-2, \"One\": waiting, comes after pr-1\n\
         There is nothing for you to do now."
    );
    assert_eq!(
        reports::report_branch(plan.id, &plan.branches[0], &[]),
        "Branch pr-1, \"One\": working.\n\
         Goal: It works\n\
         - code, \"Code\", by maker: done\n  \
           Added\n  \
           it\n\
         - docs, \"Code\", by maker: waiting, comes after code\n\
         There is nothing for you to do now. End your turn: you get a message when there is."
    );

    let long = "word ".repeat(200);
    plan.branches[0].steps[0].state = StepState::done(long.clone());
    let step = &plan.branches[0].steps[0];
    assert!(reports::report_step(step, &[]).ends_with(&long));
    let short = reports::report_branch(plan.id, &plan.branches[0], &[]);
    assert!(short.contains("word …\n"), "{short}");
    assert!(short.contains("call check_branch with its step"), "{short}");
    assert!(short.len() < long.len(), "{short}");

    plan.branches[0].state = BranchState::Ready {
        summary: "All there".into(),
        merging: Some(Merging::Refused(Refusal {
            reason: "a check does not pass".into(),
            printed: None,
        })),
    };
    let report = reports::report_plan(&plan, &project, MANAGER);
    let refused = "Nothing was merged: a check does not pass\n";
    assert!(report.contains(refused), "{report}");

    plan.branches[0].state = BranchState::ready("All there");
    let report = reports::report_plan(&plan, &project, MANAGER);
    assert!(
        report.contains("- pr-1, \"One\": ready. All there\n"),
        "{report}"
    );
    assert!(
        report.contains("Compare pr-1 with what the user asked for"),
        "{report}"
    );
    let own = reports::report_plan(&plan, &project, Audience::Own);
    assert!(!own.contains("send_back"), "{own}");
}

#[test]
fn a_report_says_what_a_plan_waits_for() {
    let mut plan = running_plan();
    let mut project = project();
    project.clis[0].account = Some(Account {
        plan: None,
        limits: vec![Limit {
            name: "5 hours".into(),
            used_percent: 100,
            resets_ms: Some(now_ms() + 3 * 60 * 60 * 1_000),
            only_models: Vec::new(),
        }],
    });
    let report = reports::report_plan(&plan, &project, MANAGER);
    let claude =
        "for Claude Code is used up (5 hours, 100% used, new in 3 h). Whoever needs it begins";
    assert!(report.contains(claude), "{report}");
    assert!(!report.contains("Nothing new begins"), "{report}");

    plan.budget.tokens = Some(0);
    let report = reports::report_plan(&plan, &project, MANAGER);
    assert!(
        report.contains("has used up its 0 tokens. Only the user"),
        "{report}"
    );
}

#[test]
fn without_a_number_the_open_plans_are_shown() {
    let mut project = project();
    assert_eq!(
        reports::open_plans(&project, MANAGER),
        "There is no open plan."
    );
    let mut done = running_plan();
    done.state = PlanState::Done;
    let mut unwanted = running_plan();
    unwanted.id = PlanId(4);
    unwanted.state = PlanState::ChangesWanted {
        note: "Smaller".into(),
    };
    project.plans = vec![done, unwanted];
    let report = reports::open_plans(&project, MANAGER);
    assert!(report.starts_with("Plan 4, "), "{report}");
    assert!(
        report.ends_with(
            "What the user wants: Smaller\nCall propose_plan with the plan as it should be."
        ),
        "{report}"
    );
}

#[test]
fn a_call_ends_before_the_cli_gives_up_on_it() {
    assert_eq!(hold_of("claude-code", None), None);
    assert_eq!(hold_of("codex-mcp-client", None), Some(DEFAULT_HOLD));
    let chosen = Some(Duration::from_secs(600));
    assert_eq!(hold_of("codex-mcp-client", Some("600")), chosen);
    assert_eq!(hold_of("claude-code", Some("nonsense")), None);
}

#[test]
fn who_does_the_work_is_for_the_manager_of_a_branch_that_has_one() {
    let staffing = "claude writes, codex reviews";
    let managed = branch(json!({ "staffing": staffing, "manager": { "name": "lead" } }));
    let team = branch(json!({ "id": "pr-2", "staffing": staffing, "team": "careful" }));
    let drafts = propose(plan_of(json!([managed, team]))).unwrap();
    for draft in drafts {
        assert_eq!(draft.staffing.as_deref(), Some(staffing), "{}", draft.id.0);
    }

    let alone = branch(json!({ "staffing": staffing, "steps": [step(json!({}))] }));
    assert_eq!(
        problems(json!([alone])),
        [
            "branches[0].staffing: is told to the manager, and this branch has none. Choose the \
             `agent` of each step by it, or give the branch a `manager`"
        ]
    );
}
