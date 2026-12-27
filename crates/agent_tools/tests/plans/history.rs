use serde_json::json;

use crate::mcp_client::McpClient;
use crate::orders::{branch, finish, plan, write};
use crate::world::World;

#[test]
#[ignore = "needs hc"]
fn history_survives_a_merge_and_a_new_hub() {
    let mut world = World::new();
    let step = write(
        "code",
        "Colour choice",
        &[
            "call history".into(),
            "write label: blue".into(),
            finish("Kept the shade of the sea."),
        ],
    );
    let proposed = world.propose(plan(&[branch("labels", &[step])]));
    world.approve(&proposed);
    world.wait_ready("labels");
    let answers = world.answers("writer", "call history");
    assert!(answers.iter().any(|s| s.contains("Active:")), "{answers:?}");
    world.merge(&proposed, "labels");
    world.kill_hub();
    world.start_hub();
    world.commit("other", "a [rare] thing\n", "Add an example");
    world.commit("other", "erased\n", "Rewrite it");
    let mut outside = McpClient::start(world.core.program(&world.project));
    let id = format!("{}/labels/code", proposed.id);
    for arguments in [
        json!({}),
        json!({"file":"label","line":1}),
        json!({"query":"shade of the sea"}),
        json!({"id":id}),
    ] {
        let (text, failed) = outside.call_tool("history", arguments.clone());
        assert!(!failed && text.contains(&id), "{arguments}: {text}");
        if arguments.get("file").is_some() {
            assert!(text.contains("Kept the shade"), "{text}");
            assert!(!text.contains("Possible job"), "{text}");
        }
    }
    let (text, failed) = outside.call_tool("history", json!({"query":"a [rare] thing"}));
    assert!(!failed && text.contains("absent in HEAD"), "{text}");
    assert!(
        text.contains("appeared") && text.contains("disappeared"),
        "{text}"
    );
    let (text, failed) = outside.call_tool("history", json!({"file":"missing","line":1}));
    assert!(!failed && text.contains("Unknown from Git"), "{text}");
    for arguments in [
        json!({"query":"shade","line":1}),
        json!({"file":"../other","line":1}),
        json!({"file":"label","line":0}),
    ] {
        let (text, failed) = outside.call_tool("history", arguments);
        assert!(failed, "{text}");
    }
}
