//! Plans as a manager gives them to `propose_plan` and `plan_branch`, with the orders
//! for the others inside of their tasks.

use serde_json::{Value, json};

/// The order to hand work in.
pub fn finish(answer: &str) -> String {
    format!("call finish {}", json!({ "answer": answer }))
}

/// The order of a reviewer or a tester to hand in what it thinks.
pub fn verdict(verdict: &str, answer: &str) -> String {
    format!(
        "call finish {}",
        json!({ "verdict": verdict, "answer": answer })
    )
}

/// One line of orders for whoever has this role.
pub fn to(role: &str, order: &str) -> String {
    format!("> {role}: {order}")
}

fn step(id: &str, title: &str, agent: &str, does: &str, role: &str, orders: &[String]) -> Value {
    let lines = orders
        .iter()
        .map(|order| to(role, order))
        .collect::<Vec<_>>();
    json!({
        "id": id,
        "title": title,
        "agent": { "name": agent },
        "does": does,
        "task": lines.join("\n"),
    })
}

pub fn write(id: &str, title: &str, orders: &[String]) -> Value {
    let mut step = step(id, title, "writer", "write", "writer", orders);
    step["no_check"] = json!(true);
    step
}

/// A step that writes `file` and hands it in.
pub fn write_file(id: &str, title: &str, file: &str, content: &str) -> Value {
    let orders = [
        format!("write {file}: {content}"),
        finish(&format!("{file} is there")),
    ];
    write(id, title, &orders)
}

pub fn review(id: &str, reviews: &str, orders: &[String]) -> Value {
    let mut review = step(id, "Read it", "checker", "review", "reviewer", orders);
    review["reviews"] = json!(reviews);
    review
}

pub fn test(id: &str, after: &[&str], orders: &[String]) -> Value {
    let mut test = step(id, "Try it", "checker", "test", "tester", orders);
    test["after"] = json!(after);
    test
}

/// The order of a project manager to have a runner do what `orders` say.
pub fn try_out(claim: &str, orders: &[String]) -> String {
    let lines = orders.iter().map(|order| to("runner", order));
    let how = lines.collect::<Vec<_>>().join("\n");
    format!(
        "call try_out {}",
        json!({ "claim": claim, "how": how, "agent": { "name": "checker" } })
    )
}

/// A branch without a manager.
pub fn branch(id: &str, steps: &[Value]) -> Value {
    json!({ "id": id, "title": id, "goal": format!("{id} is done"), "steps": steps })
}

/// A branch with a manager, which does what `orders` say.
pub fn led_branch(id: &str, orders: &[String]) -> Value {
    let lines = orders.iter().map(|order| to("branch-manager", order));
    let goal = std::iter::once(format!("{id} is done"))
        .chain(lines)
        .collect::<Vec<_>>()
        .join("\n");
    json!({ "id": id, "title": id, "goal": goal, "manager": { "name": "lead" } })
}

/// The order of a branch manager to plan these steps.
pub fn plan_branch(steps: &[Value]) -> String {
    format!(
        "call plan_branch {}",
        json!({ "steps": steps, "why": "It came up" })
    )
}

pub fn plan(branches: &[Value]) -> Value {
    json!({ "title": "The work", "user_asked": "Do the work", "why_this_team": "As few as it takes", "branches": branches })
}
