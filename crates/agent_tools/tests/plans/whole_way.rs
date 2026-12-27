//! From a sentence to the merge.

use agent_hub_client::PlanState;
#[cfg(target_os = "macos")]
use agent_hub_client::{BranchId, Comment, SendComments, StepId, Subject, TerminalScreen};

use crate::orders::{branch, finish, led_branch, plan, plan_branch, review, verdict, write_file};
use crate::world::{World, is_running};

#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs hc"]
fn both_screens_survive_a_correction_and_a_new_hub() {
    let mut world = World::new();
    let step = crate::orders::write(
        "code",
        "Two colours",
        &[
            "write label: First".into(),
            r#"call look {"command":"printf '\\033[31mFirst'","columns":80,"rows":18}"#.into(),
            finish("The first one"),
            r#"when "Change the label": write label: Second"#.into(),
            r#"when "Change the label": call look {"command":"printf '\\033[32mSecond'"}"#.into(),
            format!("when \"Change the label\": {}", finish("Changed it")),
        ],
    );
    let proposed = world.propose(plan(&[branch("labels", &[step])]));
    world.approve(&proposed);
    world.wait_ready("labels");
    let result =
        |world: &mut World| world.wait_plan("the branch", |plan| plan.branches.first().cloned());
    let first = result(&mut world);
    let saved = first.screens.first().expect("file for the first screen");
    assert_eq!(saved.step, StepId("code".into()));
    assert_eq!(saved.who.as_deref(), Some(first.steps[0].draft.who.name()));
    assert_eq!(saved.commit.as_deref(), first.steps[0].commit());
    let path = &saved.file;
    let read = |file: &std::path::Path| {
        serde_json::from_slice::<TerminalScreen>(&std::fs::read(file).unwrap()).unwrap()
    };
    let before = read(path);
    assert_eq!((before.columns, before.rows), (80, 18));
    assert!(!saved.outdated());
    assert!(before.ansi.contains("38;5;1mFirst"));
    world
        .call(SendComments {
            plan: proposed.id,
            branch: BranchId("labels".into()),
            comments: vec![Comment {
                id: "second".into(),
                step: StepId("code".into()),
                is_moved: false,
                text: "Change the label".into(),
                about: Subject::Lines {
                    file: "label".into(),
                    first: 1,
                    last: 1,
                    code: "First".into(),
                    before: None,
                    has_changed: false,
                },
            }],
            in_new_chats: Default::default(),
        })
        .unwrap();
    world.wait_plan("the correction was accepted", |plan| {
        (plan.branches[0].steps[0].attempts.len() == 2).then_some(())
    });
    world.wait_ready("labels");
    world.kill_hub();
    world.start_hub();
    let both = result(&mut world);
    assert_eq!(both.steps[0].attempts.len(), 2);
    assert_eq!(both.screens.len(), 2);
    assert_eq!(&both.screens[0], saved);
    assert_eq!(read(path), before);
    assert_eq!(both.screens[1].commit.as_deref(), both.steps[0].commit());
    assert!(both.screens[1].done_ms >= saved.done_ms);
    let after = read(&both.screens[1].file);
    assert!(after.ansi.contains("38;5;2mSecond"));
    assert_ne!(saved.commit, both.screens[1].commit);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs hc"]
fn a_tester_keeps_the_screen_of_the_copy_without_becoming_its_author() {
    let mut world = World::new();
    let writer = write_file("code", "A label", "label", "Green");
    let tester = crate::orders::test(
        "try",
        &["code"],
        &[
            r#"call look {"command":"cat label"}"#.into(),
            "write scratch: new".into(),
            verdict("good", "The label is there"),
        ],
    );
    let proposed = world.propose(plan(&[branch("labels", &[writer, tester])]));
    world.approve(&proposed);
    world.wait_ready("labels");
    let branch = world.wait_plan("the tested branch", |plan| plan.branches.first().cloned());
    let writer = &branch.steps[0];
    let tester = &branch.steps[1];
    assert!(tester.attempts.is_empty());
    assert_eq!(branch.last_writer(), Some(writer));
    assert_eq!(branch.screens.len(), 1);
    let saved = &branch.screens[0];
    assert_eq!(saved.step, tester.draft.id);
    assert_eq!(saved.who.as_deref(), Some(tester.draft.who.name()));
    assert!(saved.commit.is_some());
    assert_eq!(saved.commit.as_deref(), writer.commit());
    assert_eq!(saved.changes.paths, ["scratch"]);
    assert_eq!(saved.changes.total, 1);
    assert!(!saved.joined);
    let data = std::fs::read(&saved.file).unwrap();
    let screen: TerminalScreen = serde_json::from_slice(&data).unwrap();
    assert!(screen.ansi.contains("Green"));
    assert_eq!(screen.command, "cat label");
}

#[test]
#[ignore = "needs hc"]
fn a_plan_goes_from_a_sentence_to_one_commit_per_step_in_main() {
    let mut world = World::new();
    let mut total = write_file("total", "Add the total", "total.py", "total = 0");
    total["after"] = serde_json::json!(["cart"]);
    let mut cart = write_file("cart", "Add the cart", "cart.py", "items = []");
    cart["check"] = serde_json::json!("test -f cart.py");
    let steps = [
        cart,
        review("look", "cart", &[verdict("good", "Fine")]),
        total,
    ];
    let led = led_branch(
        "cart",
        &[
            plan_branch(&steps),
            format!("when \"total.py is there\": {}", finish("The cart is done")),
        ],
    );
    let small = branch(
        "docs",
        &[write_file("docs", "Write the docs", "docs.md", "A cart")],
    );
    let proposed = world.propose(plan(&[led, small]));

    world.approve(&proposed);
    world.wait_plan("it runs", |plan| is_running(plan).then_some(()));
    world.wait_ready("cart");
    world.wait_ready("docs");
    let commits_before = world.commits();
    assert_eq!(commits_before, ["Begin"], "nothing before the user merges");

    world.merge(&proposed, "cart");
    world.merge(&proposed, "docs");
    world.wait_plan("it is done", |plan| {
        (plan.state == PlanState::Done).then_some(())
    });
    let commits = world.commits();
    let of_cart = commits
        .iter()
        .filter(|title| title.starts_with("Add the"))
        .collect::<Vec<_>>();
    assert_eq!(of_cart, ["Add the cart", "Add the total"], "{commits:?}");
    assert_eq!(commits.len(), 4, "{commits:?}");
    for file in ["cart.py", "total.py", "docs.md"] {
        assert!(world.file(file).is_some(), "{file} is not in main");
    }
    world.assert_cleaned_up();
}

#[test]
#[ignore = "needs hc"]
fn a_small_job_needs_no_branch_manager() {
    let mut world = World::new();
    let job = branch(
        "typo",
        &[write_file("fix", "Fix the typo", "README.md", "A shop.")],
    );
    let proposed = world.propose(plan(&[job]));
    world.approve(&proposed);
    world.wait_ready("typo");
    assert!(world.told("branch-manager").is_empty());
    world.merge(&proposed, "typo");
    assert_eq!(world.commits(), ["Begin", "Fix the typo"]);
    assert_eq!(world.file("README.md").as_deref(), Some("A shop.\n"));
    world.assert_cleaned_up();
}
