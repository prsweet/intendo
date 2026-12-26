//! The project manager has somebody try out whether something is so.

use agent_hub_client::{AskManager, StartManager, TryOut};

use super::sentences::recall;
use super::*;

pub(super) const RUNNER: &str = "try-out-runner";
const CLAIM: &str = "`shop add 2.50 3` adds an item";

pub(super) fn with_manager(mut world: World) -> (World, Caller) {
    let start = StartManager {
        directory: world.root.clone().into(),
        who: saved("lead"),
    };
    let now_ms = world.now_ms;
    let started = world.core.start_manager(&Caller::Editor, start, now_ms);
    started.expect("a manager");
    world.settle();
    let manager = world.address_of(agent_files::PROJECT_MANAGER);
    (world, Caller::Agent(manager))
}

pub(super) fn claim(claim: &str) -> TryOut {
    TryOut {
        claim: claim.into(),
        how: "The user says it does".into(),
        who: saved("worker"),
    }
}

pub(super) fn try_out(world: &mut World, manager: &Caller, try_out: TryOut) {
    let tried = world.core.try_out(manager, try_out, world.now_ms);
    tried.expect("a try-out");
    world.settle();
}

fn told(world: &World, manager: &Caller) -> String {
    let Caller::Agent(address) = manager else {
        panic!("a manager is an agent");
    };
    world.typed_to(address)
}

fn open(world: &mut World) -> Vec<String> {
    let state = world.core.project_state(Path::new(&world.root));
    assert!(state.plans.is_empty(), "the user would see it as a plan");
    let claims = state.try_outs.into_iter().map(|it| it.claim);
    claims.collect()
}

fn is_there(world: &World, address: &str) -> bool {
    world.core.terminals.contains_key(address)
}

#[test]
fn the_manager_gets_an_answer_that_nobody_approves_or_merges() {
    let (mut world, manager) = with_manager(World::new());
    world.uses = Spent {
        input: 1_000,
        ..Spent::default()
    };
    try_out(&mut world, &manager, claim(CLAIM));
    assert_eq!(open(&mut world), [CLAIM]);
    let runner = world.address_of(RUNNER);
    let state = world.core.project_state(Path::new(ROOT));
    let found = state.runner(state.try_outs[0].id);
    assert_eq!(found.map(|it| &it.address), Some(&runner));
    let folder = PathBuf::from("/worktrees/try-out/runner_copy");
    let launch = &world.launches.last().expect("a runner").1;
    assert_eq!(launch.directory.as_ref(), Some(&folder));
    let first = world.message_of(RUNNER);
    assert_eq!(
        first,
        format!("Is this so?\n{CLAIM}\n\nThe user says it does")
    );
    let recalled = recall(&world, &runner);
    assert!(recalled.starts_with(first), "{recalled}");
    assert!(!recalled.contains("ask_manager"), "{recalled}");
    let rules = Role::Runner.instructions();
    assert!(rules.contains("begins with \"Is this so?\""), "{rules}");

    let question = AskManager {
        question: "Which one?".into(),
    };
    let asked = world
        .core
        .ask_manager(&Caller::Agent(runner.clone()), question, world.now_ms);
    assert_refused(asked, "`ask_manager` is not for a runner");

    let verdict = Some(Verdict::NeedsChanges);
    world
        .finish(RUNNER, "It says: invalid literal", verdict)
        .expect("finish");
    let told = told(&world, &manager);
    for words in [CLAIM, "It is not so.", "It says: invalid literal"] {
        assert!(told.contains(words), "{words} is not in: {told}");
    }
    assert!(open(&mut world).is_empty());
    assert!(!is_there(&world, &runner));
    let removed = world
        .jobs
        .iter()
        .filter(|job| matches!(job, Job::RemoveCopy { folder: it } if *it == folder));
    assert_eq!(removed.count(), 1);
    // What the manager uses in the meantime is for its conversation with the user.
    let used = world.core.plans.values().flat_map(|saved| &saved.plan.used);
    let used = used.map(|used| used.role).collect::<Vec<_>>();
    assert_eq!(used, [Role::Runner]);
}

#[test]
fn another_one_takes_its_place_and_one_that_can_not_be_done_says_so() {
    let (mut world, manager) = with_manager(World::new());
    try_out(&mut world, &manager, claim("The first is so"));
    let first = world.address_of(RUNNER);
    try_out(&mut world, &manager, claim("The second is so"));
    assert_eq!(open(&mut world), ["The second is so"]);
    assert!(!is_there(&world, &first));

    let second = world.address_of(RUNNER);
    let now_ms = world.now_ms;
    world.core.terminal_ended(&second, End::Finished, now_ms);
    world.settle();
    let told = told(&world, &manager);
    assert!(!told.contains("The first is so"), "{told}");
    assert!(told.contains("It could not be tried out"), "{told}");
    assert!(told.contains("The second is so"), "{told}");
    assert!(open(&mut world).is_empty());
}

#[test]
fn a_runner_that_can_not_go_on_is_known_to_the_manager() {
    let (mut world, manager) = with_manager(World::new());
    world.broken = Some(RUNNER);
    try_out(&mut world, &manager, claim(CLAIM));
    let told = told(&world, &manager);
    assert!(told.contains("reports an error"), "{told}");
    assert!(told.contains("call `try_out` again"), "{told}");
}

#[test]
fn what_did_not_become_clear_is_no_answer() {
    let (mut world, manager) = with_manager(World::new());
    try_out(&mut world, &manager, claim(CLAIM));
    world
        .finish(RUNNER, "There is no .env", None)
        .expect("finish");
    let told = told(&world, &manager);
    assert!(told.contains("That did not become clear."), "{told}");
    assert!(!told.contains("It is so"), "{told}");
}

#[test]
fn it_goes_on_when_the_hub_is_replaced() {
    let (mut world, manager) = with_manager(World::new());
    world.holds = |job| matches!(job, Job::CopyProject { .. });
    try_out(&mut world, &manager, claim(CLAIM));
    assert!(!world.started().contains(&RUNNER));
    world.replace_hub();
    assert!(world.started().contains(&RUNNER));
    world
        .finish(RUNNER, "It is there", Some(Verdict::Good))
        .expect("finish");
    assert!(told(&world, &manager).contains("It is so."));
    assert!(open(&mut world).is_empty());
}

#[test]
fn it_waits_for_the_limits_of_the_user() {
    let (mut world, manager) = with_manager(World::new());
    let resets_ms = world.now_ms + 60 * 60 * 1_000;
    world.use_subscription(100, resets_ms);
    try_out(&mut world, &manager, claim(CLAIM));
    assert!(!world.started().contains(&RUNNER));
    assert_eq!(open(&mut world), [CLAIM]);
    world.now_ms = resets_ms;
    world.settle();
    assert!(world.started().contains(&RUNNER));
}

#[test]
fn only_a_project_manager_has_something_tried_out() {
    let (mut world, manager) = with_manager(World::new());
    let now_ms = world.now_ms;
    let user_agent = Caller::Agent(USER_AGENT.into());
    let tried = world.core.try_out(&user_agent, claim(CLAIM), now_ms);
    assert_refused(tried, "`try_out` is not for");
    assert_refused(
        world.core.try_out(&manager, claim("  "), now_ms),
        "say what should be so",
    );
    let nobody = TryOut {
        who: saved("nobody"),
        ..claim(CLAIM)
    };
    let tried = world.core.try_out(&manager, nobody, now_ms);
    assert_refused(tried, "no agent is saved as nobody");
}
