use super::*;

impl World {
    fn edits(&mut self, changes: &[(&str, &str)]) {
        let mut edits = Edits::default();
        let workers = self.core.workers();
        for &(address, path) in changes {
            let worker = workers
                .iter()
                .find(|worker| worker.party.address.as_deref() == Some(address))
                .unwrap();
            edits
                .by_chat
                .entry(worker.author().unwrap())
                .or_default()
                .insert(path.into());
        }
        let project = workers[0].project.clone();
        self.core.set_edits(project, edits);
    }
}

#[test]
fn a_task_and_my_work_each_name_the_other_chats_files_once() {
    let mut world = World::new(&[("t1", "Ada"), ("t2", "Ben")]);
    world.edits(&[("t1", "one.rs"), ("t2", "two.rs")]);
    let warning = "Ada has uncommitted changes in one.rs. Ask Ada before editing.";
    assert!(world.my_work("t2").contains(warning));
    assert!(world.typed().is_empty());
    let id = world.ask("t1", "Ben", "Help").unwrap();
    let task = world.typed_text();
    assert!(task.ends_with(warning), "{task}");
    let work = world.my_work("t2");
    assert_eq!(work.matches(warning).count(), 1);
    assert!(!work.contains("two.rs"));
    world.reply("t2", id, "Done").unwrap();
    let answer = world.core.request_of(&World::agent("t1"), id).unwrap();
    assert_eq!(answer.report(), world.core.request(id).unwrap().report());
}

#[test]
fn the_asker_hears_of_every_chat_that_changed_the_same_file() {
    let mut world = World::new(&[("t1", "Ada"), ("t2", "Ben"), ("t3", "Cy")]);
    world.edits(&[
        ("t1", "one.rs"),
        ("t2", "one.rs"),
        ("t3", "one.rs"),
        ("t3", "two.rs"),
    ]);
    let id = world.ask("t1", "Ben", "Help").unwrap();
    let task = world.typed_text();
    assert!(task.contains("\nAda has uncommitted changes in one.rs."));
    assert!(task.contains("\nCy has uncommitted changes in one.rs, two.rs."));
    let asker = World::agent("t1");
    world.core.answer_later(&asker, id).unwrap();
    world.works("t1");
    world.reply("t2", id, "Done").unwrap();
    assert!(world.typed().is_empty());
    let expected = "Ben changed one.rs (also Ada, Cy).";
    let answer = world.core.request_of(&asker, id).unwrap().report();
    assert!(answer.contains(expected), "{answer}");
    assert!(!answer.contains("two.rs"));
    assert!(!world.core.request(id).unwrap().report().contains("one.rs"));
    assert!(
        !world
            .core
            .shown_request(id, Shown::ToLeader)
            .unwrap()
            .report()
            .contains("one.rs")
    );
    world.stops("t1");
    assert!(world.typed_text().contains(expected));
}

#[test]
fn only_five_files_are_named_and_only_in_the_same_folder() {
    let mut world = World::new(&[("t1", "Ada"), ("t2", "Ben"), ("t3", "Cy")]);
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir(folder.path().join(".git")).unwrap();
    let other = folder.path().join("other");
    std::fs::create_dir(&other).unwrap();
    for address in ["t1", "t2", "t3"] {
        world.update(address, |record| {
            record.cwd = folder.path().display().to_string()
        });
    }
    world.edits(&[
        ("t1", "f"),
        ("t1", "a"),
        ("t1", "b"),
        ("t1", "c"),
        ("t1", "d"),
        ("t1", "e"),
        ("t1", "g"),
        ("t3", "private"),
    ]);
    world.update("t3", |record| record.cwd = other.display().to_string());
    assert_eq!(world.core.project_state(&other).agents.len(), 3);
    let work = world.my_work("t2");
    assert!(
        work.contains("Ada has uncommitted changes in a, b, c, d, e and 2 more."),
        "{work}"
    );
    assert!(!work.contains("private"));
    assert!(!world.my_work("t3").contains("uncommitted changes"));
}

#[test]
fn a_commit_before_delivery_clears_the_warning_on_the_answer() {
    let mut world = World::new(&[("t1", "Ada"), ("t2", "Ben")]);
    world.edits(&[("t1", "one.rs"), ("t2", "one.rs")]);
    let id = world.ask("t1", "Ben", "Help").unwrap();
    world.typed();
    let asker = World::agent("t1");
    world.core.answer_later(&asker, id).unwrap();
    world.works("t1");
    world.reply("t2", id, "Done").unwrap();
    assert!(
        world
            .core
            .request_of(&asker, id)
            .unwrap()
            .report()
            .contains("one.rs")
    );
    world.edits(&[]);
    assert!(!world.my_work("t2").contains("one.rs"));
    world.stops("t1");
    assert!(!world.typed_text().contains("one.rs"));
}

#[test]
fn a_chat_that_ended_leaves_no_warning_even_if_its_address_is_reused() {
    let mut world = World::new(&[("t1", "Ada"), ("t2", "Ben")]);
    world.edits(&[("t1", "one.rs")]);
    assert!(world.my_work("t2").contains("one.rs"));
    world.core.terminal_ended("t1", End::Finished, world.now_ms);
    assert!(!world.my_work("t2").contains("one.rs"));
    let mut other = claude("t1", "Cy");
    other.created_ms = world.now_ms;
    world.core.terminal_changed(other, world.now_ms);
    assert!(!world.my_work("t2").contains("one.rs"));
}

#[test]
fn a_restarted_hub_does_not_repeat_old_warnings_with_a_task() {
    let agents = [("t1", "Ada"), ("t2", "Ben")];
    let mut world = World::new(&agents);
    world.edits(&[("t1", "one.rs")]);
    world.ask("t1", "Ben", "Help").unwrap();
    assert!(world.typed_text().contains("one.rs"));
    let mut restarted = World::with_requests(&agents, world.core.requests.into_values().collect());
    let work = restarted.my_work("t2");
    assert!(work.contains("Help"), "{work}");
    assert!(!work.contains("one.rs"));
    restarted.edits(&[("t1", "two.rs")]);
    assert!(restarted.my_work("t2").contains("two.rs"));
}
