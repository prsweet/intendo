//! The user and the project manager disagree about what the project does.

use crate::orders::try_out;
use crate::world::World;

const CLAIM: &str = "`sh add.sh 2.50` adds an item";

#[test]
#[ignore = "needs hc"]
fn somebody_tries_it_in_a_copy_and_the_manager_gets_the_answer() {
    let mut world = World::new();
    world.commit("add.sh", "test \"$1\" -eq \"$1\"\n", "Add items");
    // Only half done, and the user has not committed it.
    let half_done = "echo half done\n";
    std::fs::write(world.project.join("add.sh"), half_done).expect("write a file");
    let manager = world.start_manager();
    let orders = [
        "read add.sh".to_owned(),
        "write add.sh: broken".to_owned(),
        "call finish {\"is_so\": \"no\", \"answer\": \"It wants a whole number\"}".to_owned(),
    ];
    let order = try_out(CLAIM, &orders);
    world.say(&manager, &format!("It does add it.\n> {order}"));

    world.wait("the manager is told", |world| {
        let told = world.told("project-manager");
        told.iter()
            .any(|told| {
                let words = [CLAIM, "It is not so.", "It wants a whole number"];
                words.iter().all(|words| told.contains(words))
            })
            .then_some(())
    });
    assert_eq!(world.answers("runner", "read add.sh"), [half_done]);
    world.wait("it is over", |world| {
        world.state.try_outs.is_empty().then_some(())
    });
    assert!(world.state.plans.is_empty());
    assert_eq!(world.file("add.sh").as_deref(), Some(half_done));
    assert_eq!(world.commits(), ["Begin", "Add items"]);
    world.assert_cleaned_up();
}
