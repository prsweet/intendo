//! What is not allowed, and the words that say so.

use agent_hub_client::{
    About, AnswerPermission, AskManager, AskPermission, NewAgent, Remember, StartManager, Tell,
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
    let (mut world, _) = running();
    let writer = Caller::Agent(world.address_of("pr-1-api"));
    let tell = Tell {
        to: "pr-1".into(),
        message: "hello".into(),
    };
    assert_refused(
        world.core.tell(&writer, tell, world.now_ms),
        "`tell` is not for an employee",
    );
    let ask = AskManager {
        question: "why".into(),
    };
    let own = Caller::Agent(USER_AGENT.into());
    assert_refused(
        world.core.ask_manager(&own, ask, world.now_ms),
        "`ask_manager` is not for an agent outside of a plan",
    );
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
        id: plan,
        decision: Decision::Approve {
            choices: vec![],
            limits: Default::default(),
        },
    };
    assert_refused(
        world
            .core
            .decide_plan(&Caller::Editor, again.clone(), world.now_ms),
        "does not wait to be approved",
    );
    let agent = Caller::Agent(USER_AGENT.into());
    assert_refused(
        world.core.decide_plan(&agent, again, world.now_ms),
        "only the user decides about a plan",
    );
    let merge = DecideBranch {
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
    let writer = Caller::Agent(world.address_of("pr-1-api"));
    assert_refused(
        world.core.change_plan(&writer, change("x"), world.now_ms),
        "`change_plan` is not for an employee",
    );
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
    assert_refused(
        world
            .core
            .change_branch(&writer, steps.clone(), world.now_ms),
        "is not for an employee",
    );
    let decide = DecidePlan {
        id: plan,
        decision: Decision::Cancel,
    };
    world
        .core
        .decide_plan(&Caller::Editor, decide.clone(), world.now_ms)
        .expect("cancel");
    assert_refused(
        world
            .core
            .decide_plan(&Caller::Editor, decide, world.now_ms),
        "is over already",
    );
    assert_refused(
        world.core.change_plan(&own, change("x"), world.now_ms),
        "is not running, so propose it anew",
    );
    assert_refused(
        world.core.change_branch(&manager, steps, world.now_ms),
        "`plan_branch` is not for an agent outside of a plan",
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
    let decide = |decision| DecideBranch {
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
        "pr-1 is being merged",
    );
    assert_refused(
        world.decide_step(plan, "api", StepDecision::Accept),
        "pr-1 is being merged",
    );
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
        world.core.answer_permission(&writer, answer, world.now_ms),
        "only the user can allow that",
    );
    assert_refused(
        world
            .core
            .answer_permission(&Caller::Editor, answer, world.now_ms),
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
    let start = StartManager {
        directory: ROOT.into(),
        who: saved("lead"),
    };
    assert_refused(
        world.core.start_manager(&writer, start, world.now_ms),
        "only the user can start a project manager",
    );
    assert_refused(
        world.core.stop(&writer, "pr-1"),
        "`stop_agent` is not for an employee",
    );
    let accept = DecideStep {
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
