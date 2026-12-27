use anyhow::bail;

use super::authors::names_file;
use super::changes::Remembered;
use super::*;

fn worker(address: &str, directory: &Path, is_working: bool) -> Worker {
    Worker {
        party: Party {
            address: Some(address.into()),
            name: address.into(),
        },
        project: "app".into(),
        directory: directory.into(),
        is_working,
    }
}

struct Watch {
    tracker: Tracker,
    now: Instant,
}

impl Watch {
    fn new() -> Self {
        Self {
            tracker: Tracker::default(),
            now: Instant::now(),
        }
    }

    /// Long enough after the last time that everything is looked at again.
    fn look(
        &mut self,
        workers: &[Worker],
        read_terminal: &dyn Fn(&str) -> String,
    ) -> Vec<(String, Vec<Overlap>)> {
        self.now += RECHECK_INTERVAL;
        self.tracker.look(workers, read_terminal, self.now)
    }
}

fn repository(directory: &Path) {
    std::fs::create_dir_all(directory).unwrap();
    run(directory, &["init", "-q", "-b", "main"]);
    std::fs::write(directory.join("a.txt"), "a").unwrap();
    std::fs::write(directory.join("b.txt"), "b").unwrap();
    commit(directory);
}

fn commit(directory: &Path) {
    run(directory, &["add", "-A"]);
    run(directory, &["commit", "-q", "-m", "x"]);
}

fn run(directory: &Path, arguments: &[&str]) {
    let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
    smol::block_on(git::run(directory, &[&identity[..], arguments].concat())).unwrap();
}

fn found(changes: &[(String, Vec<Overlap>)]) -> Vec<(String, Vec<&str>)> {
    let overlaps = changes.iter().flat_map(|(_, overlaps)| overlaps);
    overlaps
        .map(|overlap| {
            let agents = overlap.agents.iter().map(|agent| agent.name.as_str());
            (overlap.path.display().to_string(), agents.collect())
        })
        .collect()
}

#[test]
fn two_agents_that_change_a_file_one_after_the_other_overlap() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("app");
    repository(&root);
    // The user's own change is nobody's.
    std::fs::write(root.join("b.txt"), "user").unwrap();
    let mut watch = Watch::new();
    let mut look = |first: bool, second: bool| {
        watch.look(
            &[worker("t1", &root, first), worker("t2", &root, second)],
            &|_| String::new(),
        )
    };
    assert!(look(true, false).is_empty());
    std::fs::write(root.join("a.txt"), "first").unwrap();
    assert!(look(false, false).is_empty());
    std::fs::write(root.join("b.txt"), "user again").unwrap();
    assert!(look(false, true).is_empty());
    std::fs::write(root.join("a.txt"), "second!").unwrap();
    let changes = look(false, false);
    assert_eq!(found(&changes), [("a.txt".to_owned(), vec!["t1", "t2"])]);
    assert!(look(false, false).is_empty(), "it is only told once");

    commit(&root);
    assert_eq!(look(false, false), [("app".to_owned(), vec![])]);
}

#[test]
fn agents_that_work_at_the_same_time_overlap_in_the_files_they_name() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("app");
    repository(&root);
    let mut watch = Watch::new();
    let mut look = |are_working: [bool; 2], terminals: [&str; 2]| {
        let [first, second] = are_working;
        let workers = [worker("t1", &root, first), worker("t2", &root, second)];
        let changes = watch.look(&workers, &|address| {
            let [first, second] = terminals;
            if address == "t1" { first } else { second }.to_owned()
        });
        (changes, watch.tracker.has_to_look_again())
    };
    let nothing = (vec![], true);
    assert_eq!(look([true, true], ["", ""]), nothing);

    // Each has a file of its own, however long both work.
    std::fs::write(root.join("a.txt"), "first").unwrap();
    std::fs::write(root.join("b.txt"), "second").unwrap();
    let apart = ["Update(a.txt)", "Update(b.txt)"];
    assert_eq!(look([true, true], apart), nothing);

    // One shows only later what it did.
    std::fs::write(root.join("a.txt"), "both").unwrap();
    assert_eq!(look([true, true], apart), nothing);
    let (changes, _) = look([true, false], [apart[0], "echo >> a.txt"]);
    assert_eq!(found(&changes), [("a.txt".to_owned(), vec!["t1", "t2"])]);

    // What it reads after it stopped says nothing about the past.
    look([false, false], apart);
    let (changes, _) = look([false, false], ["Read(b.txt)", apart[1]]);
    assert!(changes.is_empty());

    commit(&root);
    let resolved = (vec![("app".to_owned(), vec![])], false);
    assert_eq!(look([false, false], apart), resolved);
}

#[test]
fn a_file_is_named_by_its_path_or_the_end_of_it() {
    let path = Path::new("web/src/index.ts");
    for text in [
        "Update(web/src/index.ts)",
        "I changed ./src/index.ts.",
        "sed -i s/a/b/ index.ts && ls",
        "/home/me/app/web/src/index.ts:12",
    ] {
        assert!(names_file(text, path), "{text}");
    }
    for text in ["", ".", "Update(api/src/index.ts)", "reindex.ts", "src/"] {
        assert!(!names_file(text, path), "{text}");
    }
}

#[test]
fn a_file_changed_in_two_worktrees_overlaps() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("app");
    let other = temp.path().join("other");
    repository(&root);
    run(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "other",
            other.to_str().unwrap(),
        ],
    );
    let workers = [worker("t1", &root, false), worker("t2", &other, false)];
    let mut watch = Watch::new();
    std::fs::write(root.join("a.txt"), "here").unwrap();
    std::fs::write(root.join("b.txt"), "same").unwrap();
    std::fs::write(other.join("b.txt"), "same").unwrap();
    assert!(watch.look(&workers, &|_| String::new()).is_empty());

    // Committed work counts as well.
    std::fs::write(other.join("a.txt"), "there").unwrap();
    commit(&other);
    let changes = watch.look(&workers, &|_| String::new());
    assert_eq!(found(&changes), [("a.txt".to_owned(), vec!["t1", "t2"])]);
}

#[test]
fn a_folder_that_git_cannot_compare_hides_no_overlap() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("app");
    let other = temp.path().join("other");
    repository(&root);
    let add = ["worktree", "add", "-q", "-b", "other"];
    run(&root, &[&add[..], &[other.to_str().unwrap()]].concat());
    let foreign = temp.path().join("foreign");
    repository(&foreign);
    run(&foreign, &["commit", "-q", "--amend", "-m", "Another one"]);
    let empty = temp.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    run(&empty, &["init", "-q"]);
    for folder in [&root, &other, &foreign, &empty] {
        std::fs::write(folder.join("a.txt"), folder.to_str().unwrap()).unwrap();
    }

    let workers = [
        worker("t1", &root, false),
        worker("t2", &other, false),
        worker("t3", &foreign, false),
        worker("t4", &empty, false),
    ];
    let mut watch = Watch::new();
    let changes = watch.look(&workers, &|_| String::new());
    assert_eq!(found(&changes), [("a.txt".to_owned(), vec!["t1", "t2"])]);
}

#[test]
fn what_lies_between_commits_is_asked_once_and_forgotten_when_it_is_not_needed() {
    let commits = |other: &str| ("one".to_owned(), other.to_owned());
    let mut remembered = Remembered::default();
    assert_eq!(*remembered.get(commits("two"), |_| Ok(1)).unwrap(), 1);
    assert_eq!(*remembered.get(commits("two"), |_| Ok(2)).unwrap(), 1);
    assert!(remembered.get(commits("three"), |_| bail!("no")).is_err());
    assert_eq!(*remembered.get(commits("three"), |_| Ok(3)).unwrap(), 3);

    remembered.forget_unused();
    assert_eq!(*remembered.get(commits("two"), |_| Ok(4)).unwrap(), 1);
    remembered.forget_unused();
    assert_eq!(*remembered.get(commits("three"), |_| Ok(5)).unwrap(), 5);
}

#[test]
fn a_folder_counts_as_it_was_until_somebody_stops_there_or_time_goes_by() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("app");
    let other = temp.path().join("other");
    repository(&root);
    let add = ["worktree", "add", "-q", "-b", "other"];
    run(&root, &[&add[..], &[other.to_str().unwrap()]].concat());
    let workers = |first| [worker("t1", &root, first), worker("t2", &other, true)];
    let mut watch = Watch::new();
    assert!(watch.look(&workers(false), &|_| String::new()).is_empty());
    assert!(!watch.tracker.has_to_look_again());

    std::fs::write(root.join("a.txt"), "here").unwrap();
    std::fs::write(other.join("a.txt"), "there").unwrap();
    let mut soon = |workers: &[Worker]| {
        let now = watch.now + RECHECK_INTERVAL / 2;
        let changes = watch.tracker.look(workers, &|_| String::new(), now);
        (changes, watch.tracker.has_to_look_again())
    };
    assert_eq!(soon(&workers(true)), (vec![], true));
    let changes = watch.look(&workers(true), &|_| String::new());
    assert_eq!(found(&changes), [("a.txt".to_owned(), vec!["t1", "t2"])]);
}
