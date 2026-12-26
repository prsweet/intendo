//! Questions go up the tree, and answers come down.

use agent_hub_client::Need;
use serde_json::json;

use crate::orders::{branch, finish, led_branch, plan, plan_branch, write};
use crate::world::World;

/// A writer that asks, and writes what it is told.
fn asker(question: &str, answer: &str) -> serde_json::Value {
    write(
        "paint",
        "Paint it",
        &[
            format!("call ask_manager {}", json!({ "question": question })),
            format!("when \"{answer}\": write colour.txt: {answer}"),
            format!("when \"{answer}\": {}", finish("painted")),
        ],
    )
}

fn tell(to: &str, message: &str) -> String {
    format!("call tell {}", json!({ "to": to, "message": message }))
}

#[test]
#[ignore = "needs hc"]
fn a_branch_manager_answers_an_employee() {
    let mut world = World::new();
    let steps = [asker("Which colour?", "blue")];
    let led = led_branch(
        "b",
        &[
            plan_branch(&steps),
            format!("when \"Which colour?\": {}", tell("paint", "Take blue")),
            format!("when \"painted\": {}", finish("Done")),
        ],
    );
    let proposed = world.propose(plan(&[led]));
    world.approve(&proposed);
    world.wait_ready("b");
    world.merge(&proposed, "b");
    assert_eq!(world.file("colour.txt").as_deref(), Some("blue\n"));
}

#[test]
#[ignore = "needs hc"]
fn a_question_goes_on_to_the_project_manager_and_back_down() {
    let mut world = World::new();
    let steps = [asker("Which colour?", "green")];
    let ask = json!({ "question": "Which colour does the user like?" });
    let led = led_branch(
        "b",
        &[
            plan_branch(&steps),
            format!("when \"Which colour?\": call ask_manager {ask}"),
            format!("when \"Green it is\": {}", tell("paint", "Take green")),
            format!("when \"painted\": {}", finish("Done")),
        ],
    );
    let manager = world.start_manager();
    let proposal = plan(&[led]);
    let answer = tell("b", "Green it is");
    world.say(
        &manager,
        &format!(
            "Please do this.\n> when \"does the user like?\": {answer}\n> call propose_plan {proposal}"
        ),
    );
    let proposed = world.wait("a plan is proposed", |world| {
        world.state.plans.first().cloned()
    });
    world.approve(&proposed);
    world.wait_ready("b");
    world.merge(&proposed, "b");
    assert_eq!(world.file("colour.txt").as_deref(), Some("green\n"));
}

#[test]
#[ignore = "needs hc"]
fn the_user_answers_where_nobody_else_can() {
    let mut world = World::new();
    let proposed = world.propose(plan(&[branch("b", &[asker("Which colour?", "red")])]));
    let manager = world
        .state
        .project_manager()
        .expect("a manager")
        .address
        .clone();
    world
        .core
        .rpc_call("terminal.kill", json!({ "terminal": manager }));
    world.wait("the manager is gone", |world| {
        world.state.project_manager().is_none().then_some(())
    });
    world.approve(&proposed);

    let question = world.wait_need("an employee asks the user", |need| match need {
        Need::Answer { question } => Some(question.clone()),
        _ => None,
    });
    assert_eq!(question, "Which colour?");
    let writer = world.works_on("b", "paint");
    world.say(&writer, "I like red best.");
    world.wait_ready("b");
}
