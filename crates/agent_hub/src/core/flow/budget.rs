//! What a plan may use, and what happens when that is not enough.

use agent_hub_client::{Budget, SetBudget};

use super::*;

const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1_000;

fn budget(at_once: u32, tokens: Option<u64>) -> Budget {
    Budget { at_once, tokens }
}

fn set(world: &mut World, plan: PlanId, budget: Budget) {
    let set = SetBudget {
        plan,
        before: world.core.plan(plan).unwrap().budget,
        budget,
    };
    world.core.set_budget(set, world.now_ms).expect("a budget");
    world.settle();
}

fn proposed(branches: Vec<BranchDraft>, budget: Budget) -> (World, PlanId) {
    let mut world = World::new();
    let plan = world.propose(branches).expect("a plan");
    set(&mut world, plan, budget);
    (world, plan)
}

#[test]
fn a_second_window_cannot_overwrite_a_new_budget() {
    let branches = vec![branch("pr-1", false, vec![writes("api", None)])];
    let before = budget(2, None);
    let (mut world, plan) = proposed(branches, before);
    set(&mut world, plan, budget(3, None));
    let old = SetBudget {
        plan,
        before,
        budget: budget(1, None),
    };
    assert_refused(world.core.set_budget(old, world.now_ms), STALE);
    assert_eq!(world.core.plan(plan).unwrap().budget, budget(3, None));
}

fn at_work(world: &World, plan: PlanId) -> u32 {
    world.core.plan(plan).expect("the plan").at_work()
}

#[test]
fn a_plan_of_twelve_branches_never_has_more_at_work_than_it_may() {
    let names = (1..=12).map(|number| format!("b{number}"));
    let names = names.collect::<Vec<_>>();
    let branches = names.iter().map(|name| {
        let steps = vec![
            writes("one", None),
            writes("two", None),
            reviews("look", "one"),
        ];
        branch(name, false, steps)
    });
    let (mut world, plan) = proposed(branches.collect(), budget(4, None));
    world.approve(plan);
    assert_eq!(at_work(&world, plan), 4);
    let mut done = 0;
    while done < world.launches.len() {
        assert!(at_work(&world, plan) <= 4, "after {done} were done");
        let name = world.launches[done].1.name.clone().expect("a name");
        let verdict = name.ends_with("look").then_some(Verdict::Good);
        world.finish(&name, "done", verdict).expect("finish");
        done += 1;
    }
    assert_eq!(done, 36);
    for name in &names {
        assert!(matches!(world.state(plan, name), BranchState::Ready { .. }));
    }
}

#[test]
fn what_has_begun_is_finished_before_something_new_begins() {
    let steps = || vec![writes("one", None), writes("two", None)];
    let branches = vec![branch("a", false, steps()), branch("b", false, steps())];
    let (mut world, plan) = proposed(branches, budget(1, None));
    world.approve(plan);
    for name in ["a-one", "a-two", "b-one", "b-two"] {
        assert_eq!(world.started().last(), Some(&name));
        world.finish(name, "done", None).expect("finish");
    }
}

#[test]
fn nothing_new_begins_once_the_tokens_are_used_up_until_the_user_gives_more() {
    let mut second = writes("two", None);
    second.after = vec![StepId("one".into())];
    let branches = vec![branch("a", false, vec![writes("one", None), second])];
    let (mut world, plan) = proposed(branches, budget(6, Some(50_000)));
    world.uses = Spent {
        input: 60_000,
        ..Spent::default()
    };
    world.approve(plan);
    world.finish("a-one", "done", None).expect("finish");
    assert!(world.core.plan(plan).expect("the plan").is_used_up());
    assert_eq!(world.started(), ["a-one"]);

    let agent = Caller::Agent(USER_AGENT.into());
    let more = SetBudget {
        before: world.core.plan(plan).unwrap().budget,
        plan,
        budget: budget(6, Some(200_000)),
    };
    assert_refused(world.may::<SetBudget>(&agent), "only the user");
    set(&mut world, plan, more.budget);
    assert_eq!(world.started(), ["a-one", "a-two"]);
}

#[test]
fn a_plan_is_proposed_with_more_than_is_expected_and_a_change_adds_to_it() {
    let mut world = World::new();
    let first = branch("a", false, vec![writes("one", None)]);
    let plan = world.propose(vec![first.clone()]).expect("a plan");
    let tokens = |world: &World| {
        let budget = world.core.plan(plan).expect("the plan").budget;
        budget.tokens.expect("an end")
    };
    // Nobody knows better yet: twice a writer and a project manager.
    let small = tokens(&world);
    assert_eq!(small, 2 * (70_000 + 45_000));
    world.approve(plan);
    let more = branch("b", false, vec![writes("one", None), writes("two", None)]);
    world.change(plan, vec![first, more]);
    world.approve(plan);
    assert_eq!(tokens(&world), small + 2 * 2 * 70_000);
}

#[test]
fn nobody_is_started_on_a_subscription_that_is_used_up() {
    let branches = vec![branch("a", false, vec![writes("one", None)])];
    let (mut world, plan) = proposed(branches, Budget::default());
    let resets_ms = world.now_ms + TWO_HOURS_MS;
    world.use_subscription(100, resets_ms);
    world.approve(plan);
    assert!(world.launches.is_empty());
    assert_eq!(world.state(plan, "a"), BranchState::Waiting);
    // Nobody has to do anything for it to go on.
    assert_eq!(world.core.wake_ms(), Some(resets_ms));
    world.now_ms = resets_ms;
    world.settle();
    assert_eq!(world.started(), ["a-one"]);
}

#[test]
fn whoever_was_stopped_by_a_limit_goes_on_when_it_is_new() {
    // Not every CLI calls that an error, and it can happen before Herdr knows which it is.
    for (reports_an_error, shows_its_program) in [(true, true), (true, false), (false, true)] {
        let branches = vec![branch("a", true, vec![writes("one", None)])];
        let (mut world, plan) = proposed(branches, Budget::default());
        let resets_ms = world.now_ms + TWO_HOURS_MS;
        world.broken = reports_an_error.then_some("a-one");
        world.shows_its_program = shows_its_program;
        // Nobody knows before somebody is stopped by it.
        world.limit_found = Some(resets_ms);
        world.approve(plan);
        world.now_ms += TWO_HOURS_MS / 2;
        world.settle();
        let (writer, manager) = (world.address_of("a-one"), world.address_of("a"));
        assert!(!world.typed_to(&manager).contains("reports an error"));
        assert_eq!(world.typed_to(&writer), "", "{reports_an_error}");
        assert_eq!(world.status_of("a-one"), AgentStatus::AtLimit);
        assert!(world.core.waits_for_limits());

        world.broken = None;
        world.now_ms = resets_ms;
        world.settle();
        let typed = world.typed_to(&writer);
        assert!(typed.contains("It is new again. Go on"), "{typed}");
        assert!(!world.core.waits_for_limits());
        assert_ne!(world.status_of("a-one"), AgentStatus::AtLimit);
    }
}
