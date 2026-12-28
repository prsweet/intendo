//! What is not allowed, and the words that say so.

use agent_hub_client::{
    About, AnswerPermission, AskManager, AskPermission, NewAgent, Remember, SaveRunCommand,
    StartManager, StopAgent, Tell,
};
use anyhow::Result;

use super::*;

fn finish(world: &mut World, caller: &str, answer: &str, verdict: Option<Verdict>) -> Result<()> {
    let finish = Finish {
        screen: None,
        answer: answer.into(),
        verdict,
    };
    let caller = Caller::Agent(world.address_of(caller));
    world.core.finish(&caller, finish, None, world.now_ms)
}

/// A plan that runs: a managed branch with a writer, its reviewer and a step after it.
fn running() -> (World, PlanId) {
    let mut world = World::new();
    let mut later = writes("docs", None);
    later.after = vec![StepId("api".into())];
    let steps = vec![writes("api", None), reviews("look", "api"), later];
    let plan = world
        .propose(vec![branch("pr-1", true, steps)])
        .expect("propose");
    world.approve(plan);
    (world, plan)
}

#[test]
fn an_answer_has_to_say_something_and_only_a_review_has_a_verdict() {
    let (mut world, _) = running();
    assert_refused(
        finish(&mut world, "pr-1-api", "  ", None),
        "the answer is empty",
    );
    assert_refused(
        finish(&mut world, "pr-1-api", "done", Some(Verdict::Good)),
        "only a review or a test has a verdict",
    );
    finish(&mut world, "pr-1-api", "done", None).expect("finish");
    world.settle();
    assert_refused(
        finish(&mut world, "pr-1-api", "again", None),
        "can't be handed in again",
    );
    assert_refused(
        finish(&mut world, "pr-1-look", "fine", None),
        "your step needs a verdict",
    );
    assert_refused(
        finish(&mut world, "pr-1", "all there", None),
        "not all steps are done yet: api, look, docs",
    );
}

#[test]
fn every_tool_is_only_for_those_whose_role_has_it() {
    let (world, _) = running();
    let writer = Caller::Agent(world.address_of("pr-1-api"));
    let own = Caller::Agent(USER_AGENT.into());
    let refused = "is not for an employee";
    assert_refused(world.may::<Tell>(&writer), "`tell` is not for an employee");
    assert_refused(world.may::<StopAgent>(&writer), refused);
    assert_refused(world.may::<ChangePlan>(&writer), refused);
    assert_refused(world.may::<ChangeBranch>(&writer), refused);
    assert_refused(
        world.may::<AskManager>(&own),
        "`ask_manager` is not for an agent outside of a plan",
    );
    assert!(world.may::<AskManager>(&writer).is_ok());
}

#[test]
fn only_the_user_decides() {
    fn is_the_users<C: agent_hub_client::Call>(world: &World, agents: &[Caller]) {
        for agent in agents {
            assert_refused(world.may::<C>(agent), "only the user can do that");
        }
        assert!(world.may::<C>(&Caller::Editor).is_ok());
    }
    let (world, _) = running();
    let agents = ["pr-1", "pr-1-api"].map(|it| Caller::Agent(world.address_of(it)));
    is_the_users::<DecidePlan>(&world, &agents);
    is_the_users::<StartManager>(&world, &agents);
    is_the_users::<SaveRunCommand>(&world, &agents);
    is_the_users::<AnswerPermission>(&world, &agents);
}

#[test]
fn questions_and_messages_have_to_say_something_to_somebody_there() {
    let (mut world, _) = running();
    let writer = Caller::Agent(world.address_of("pr-1-api"));
    let ask = AskManager {
        question: " ".into(),
    };
    assert_refused(
        world.core.ask_manager(&writer, ask, world.now_ms),
        "the question is empty",
    );
    let manager = Caller::Agent(world.address_of("pr-1"));
    let nobody = Tell {
        to: "somebody".into(),
        message: "hello".into(),
    };
    assert_refused(
        world.core.tell(&manager, nobody, world.now_ms),
        "nobody called somebody works for you. You can tell:",
    );
    let empty = Tell {
        to: "api".into(),
        message: "".into(),
    };
    assert_refused(
        world.core.tell(&manager, empty, world.now_ms),
        "the message is empty",
    );
}

#[test]
fn what_is_decided_has_to_be_open_to_decide() {
    let (mut world, plan) = running();
    let again = DecidePlan {
        about: agent_hub_client::Proposed::Plan,
        id: plan,
        decision: Decision::Approve {
            choices: vec![],
            limits: Default::default(),
        },
    };
    assert_refused(world.core.decide_plan(again, world.now_ms), STALE);
    let merge = DecideBranch {
        revision: world.revision(plan, "pr-1"),
        plan,
        branch: BranchId("pr-1".into()),
        decision: BranchDecision::Merge,
    };
    assert_refused(
        world
            .core
            .decide_branch(&Caller::Editor, merge, world.now_ms),
        "only a branch that is ready can be merged or pushed",
    );
    assert_refused(
        world.decide_step(plan, "docs", StepDecision::Accept),
        "docs has not started, so there is nothing to accept",
    );
    let back = StepDecision::SendBack { note: " ".into() };
    assert_refused(
        world.decide_step(plan, "api", back),
        "say what should be different",
    );
    assert_refused(
        world.decide_step(plan, "nothing", StepDecision::Accept),
        "there is no step nothing in pr-1",
    );
}

/// What the proposal of these branches is refused with.
fn mistakes(branches: Vec<BranchDraft>) -> String {
    let error = World::new().propose(branches).expect_err("taken");
    format!("{error:#}")
}

#[test]
fn a_proposal_says_what_is_wrong_with_each_part() {
    let mut no_text = writes("api", None);
    no_text.title = " ".into();
    let mut reads = step("look", StepKind::Read, &["nothing"]);
    reads.who = saved("nobody");
    let steps = vec![
        no_text,
        writes("api", None),
        writes("branch", None),
        reads,
        reviews("check", "look"),
        reviews("other", "gone"),
    ];
    let mut bad = branch("PR 1", false, steps);
    bad.limit = 0;
    bad.goal = String::new();
    bad.after = vec![BranchId("pr-9".into())];
    let said = mistakes(vec![bad, branch("pr-2", false, vec![])]);
    for words in [
        "PR 1 is no id",
        "PR 1 needs a title and a goal",
        "PR 1 has a limit of 0",
        "two steps of PR 1 are called api",
        "PR 1/api needs a title and a task",
        "PR 1/branch is no id for a step",
        "PR 1/look comes after nothing, which is no step there",
        "PR 1/look: ",
        "PR 1/check reviews look, which is done or does not write",
        "PR 1/other reviews gone, which is no step",
        "PR 1 comes after pr-9, which is no branch",
        "pr-2 has no steps and no manager to plan them",
    ] {
        assert!(said.contains(words), "{words}\n{said}");
    }
}

#[test]
fn a_proposal_has_a_size_and_no_circles() {
    assert!(mistakes(vec![]).contains("there is no branch to work on"));
    let one = |id: &str| branch(id, false, vec![writes("api", None)]);
    let many = (0..13).map(|it| one(&format!("pr-{it}"))).collect();
    assert!(mistakes(many).contains("13 branches, but 12 at most"));
    let long = (0..21).map(|it| writes(&format!("s{it}"), None)).collect();
    let said = mistakes(vec![branch("pr-1", false, long)]);
    assert!(said.contains("pr-1 has more than 20 steps"), "{said}");
    assert!(mistakes(vec![one("pr-1"), one("pr-1")]).contains("two branches are called pr-1"));
    let mut first = one("pr-1");
    first.after = vec![BranchId("pr-1".into())];
    assert!(mistakes(vec![first]).contains("pr-1 waits for itself"));
    let steps = vec![
        step("a", StepKind::Read, &["b"]),
        step("b", StepKind::Read, &["a"]),
    ];
    assert!(mistakes(vec![branch("pr-1", false, steps)]).contains("pr-1/a waits for itself"));
}

#[test]
fn a_plan_needs_a_title_and_two_new_agents_two_names() {
    let mut world = World::new();
    let proposal = ProposePlan {
        title: " ".into(),
        asked: String::new(),
        why_team: String::new(),
        branches: vec![],
    };
    let caller = Caller::Agent(USER_AGENT.into());
    assert_refused(
        world.core.propose(&caller, proposal, world.now_ms),
        "the plan needs a title",
    );
    let new = |instructions: &str| {
        AgentChoice::New(NewAgent {
            name: "expert".into(),
            cli: "claude".into(),
            model: None,
            effort: None,
            instructions: instructions.into(),
            why: String::new(),
        })
    };
    let (mut one, mut other) = (writes("a", None), writes("b", None));
    one.who = new("this");
    other.who = new("that");
    let plan = world
        .propose(vec![branch("pr-1", false, vec![one, other])])
        .expect("propose");
    let decide = DecidePlan {
        about: agent_hub_client::Proposed::Plan,
        id: plan,
        decision: Decision::Approve {
            choices: vec![],
            limits: Default::default(),
        },
    };
    assert_refused(
        world.core.agents_to_save(&decide),
        "two different new agents are called expert",
    );
}

#[test]
fn a_change_comes_from_whoever_may_with_a_reason() {
    let (mut world, plan) = running();
    let change = |why: &str| ChangePlan {
        id: plan,
        asked: String::new(),
        why: why.into(),
        branches: vec![],
    };
    let own = Caller::Agent(USER_AGENT.into());
    assert_refused(
        world.core.change_plan(&own, change(" "), world.now_ms),
        "say why it should change",
    );
    let manager = Caller::Agent(world.address_of("pr-1"));
    let steps = ChangeBranch {
        steps: vec![],
        why: String::new(),
    };
    let decide = DecidePlan {
        about: agent_hub_client::Proposed::Plan,
        id: plan,
        decision: Decision::Stop,
    };
    world
        .core
        .decide_plan(decide.clone(), world.now_ms)
        .expect("cancel");
    assert_refused(world.core.decide_plan(decide, world.now_ms), STALE);
    assert_refused(
        world.core.change_plan(&own, change("x"), world.now_ms),
        "is not running, so propose it anew",
    );
    assert_refused(
        world.core.change_branch(&manager, steps, world.now_ms),
        "only the manager of a branch plans its steps",
    );
    assert_refused(
        world.decide_step(plan, "api", StepDecision::Accept),
        "is not running",
    );
}

#[test]
fn a_branch_that_is_being_merged_or_closed_is_left_alone() {
    let (mut world, plan) = running();
    finish(&mut world, "pr-1-api", "done", None).expect("finish");
    world.settle();
    finish(&mut world, "pr-1-look", "fine", Some(Verdict::Good)).expect("finish");
    world.settle();
    assert_refused(
        world.decide_step(plan, "api", StepDecision::Accept),
        "api is done already",
    );
    let back = StepDecision::SendBack {
        note: "again".into(),
    };
    assert_refused(
        world.decide_step(plan, "look", back),
        "what look reviewed is in the branch already",
    );
    finish(&mut world, "pr-1-docs", "done", None).expect("finish");
    world.settle();
    finish(&mut world, "pr-1", "all there", None).expect("finish");
    world.settle();
    let revision = world.revision(plan, "pr-1");
    let decide = |decision| DecideBranch {
        revision,
        plan,
        branch: BranchId("pr-1".into()),
        decision,
    };
    let empty = BranchDecision::SendBack { note: " ".into() };
    assert_refused(
        world
            .core
            .decide_branch(&Caller::Editor, decide(empty), world.now_ms),
        "say what should be different",
    );
    let manager = Caller::Agent(world.address_of("pr-1"));
    assert_refused(
        world
            .core
            .decide_branch(&manager, decide(BranchDecision::Merge), world.now_ms),
        "only the user decides about a branch",
    );
    world.holds = |job| matches!(job, Job::Merge { .. });
    world
        .core
        .decide_branch(&Caller::Editor, decide(BranchDecision::Merge), world.now_ms)
        .expect("merge");
    world.settle();
    assert_refused(
        world
            .core
            .decide_branch(&Caller::Editor, decide(BranchDecision::Merge), world.now_ms),
        STALE,
    );
    assert_refused(
        world.decide_step(plan, "api", StepDecision::Accept),
        "pr-1 is being merged",
    );
}

#[test]
fn a_permission_expires_even_before_the_next_timer() {
    let mut world = World::new();
    let ask = AskPermission {
        tool: "Bash".into(),
        detail: "ls".into(),
        seconds: 1,
    };
    let caller = Caller::Agent(USER_AGENT.into());
    let id = world
        .core
        .ask_permission(&caller, ask, world.now_ms)
        .unwrap()
        .0;
    let answer = AnswerPermission { id, allow: true };
    assert_refused(
        world.core.answer_permission(answer, world.now_ms + 1000),
        "expired",
    );
    assert_refused(
        world.core.answer_permission(answer, world.now_ms + 1000),
        "nothing waits",
    );
}

#[test]
fn a_permission_does_not_inherit_the_age_of_a_blocked_screen() {
    let mut world = World::new();
    let since = world.now_ms - 500;
    world
        .core
        .terminal_updated(USER_AGENT, world.now_ms, |record| {
            record.status = Some("blocked".into());
            record.status_ms = Some(since);
        });
    let state = world.core.project_state(Path::new(ROOT));
    assert_eq!(state.waiting()[0].since_ms, Some(since));

    let ask = AskPermission {
        tool: "Bash".into(),
        detail: "ls".into(),
        seconds: 60,
    };
    let caller = Caller::Agent(USER_AGENT.into());
    world
        .core
        .ask_permission(&caller, ask, world.now_ms)
        .unwrap();
    let state = world.core.project_state(Path::new(ROOT));
    assert!(matches!(
        state.agent(USER_AGENT).unwrap().status,
        AgentStatus::NeedsUser(Need::Permission(_))
    ));
    let waiting = state.waiting();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].since_ms, None);
}

#[test]
fn only_the_user_or_the_right_agent_may_do_the_rest() {
    let (mut world, plan) = running();
    let writer = Caller::Agent(world.address_of("pr-1-api"));
    let ask = AskPermission {
        tool: "Bash".into(),
        detail: "ls".into(),
        seconds: 60,
    };
    assert_refused(
        world
            .core
            .ask_permission(&Caller::Editor, ask, world.now_ms),
        "only an agent asks for permission",
    );
    let answer = AnswerPermission { id: 1, allow: true };
    assert_refused(
        world.core.answer_permission(answer, world.now_ms),
        "nothing waits for that answer any more",
    );
    let fact = |fact: &str| Remember {
        fact: fact.into(),
        about: About::Branch,
        ..Remember::default()
    };
    assert_refused(
        world.core.remember(&writer, &fact(" "), world.now_ms),
        "there is nothing to remember",
    );
    assert_refused(
        world
            .core
            .remember(&writer, &fact(&"a".repeat(401)), world.now_ms),
        "that is 401 characters long",
    );
    for number in 0..30 {
        let kept = world
            .core
            .remember(&writer, &fact(&format!("Fact {number}")), world.now_ms);
        kept.expect("a note");
    }
    // It is there already, so it takes no room.
    world
        .core
        .remember(&writer, &fact("Fact  7"), world.now_ms)
        .expect("the same note");
    assert_refused(
        world
            .core
            .remember(&writer, &fact("One more"), world.now_ms),
        "this branch has 30 notes already",
    );
    let take_back = Remember {
        instead_of: Some("Fact 7".into()),
        ..fact("")
    };
    assert_refused(
        world.core.remember(&writer, &take_back, world.now_ms),
        "only whoever leads the branch takes back",
    );
    let accept = DecideStep {
        revision: world.revision(plan, "pr-1"),
        plan,
        branch: BranchId("pr-1".into()),
        step: StepId("api".into()),
        decision: StepDecision::Accept,
    };
    assert_refused(
        world.core.decide_step(&writer, accept, world.now_ms),
        "only the user decides about a step",
    );
}
