use super::*;

fn joint(project: &Project, branch: &BranchPlace) -> Joint {
    match block_on(project.repository.outcome(branch)).unwrap() {
        Outcome::Joined(joint) => joint,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_trial_has_both_sides_and_leaves_nothing_behind() {
    let project = Project::new();
    let root = project.root();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    assert!(joint(&project, &branch).is_the_branch);
    write(root, "mine.txt", "mine");
    save(root, "Mine");
    let (before, git_branches) = (head(root), project.git_branches());

    let joint = joint(&project, &branch);
    assert_eq!(joint.onto, before);
    assert!(!joint.is_the_branch);
    // The second one is made where a hub that was stopped left the first.
    let folder = block_on(project.repository.start_trial(&branch, &joint)).unwrap();
    write(&folder, "left by a check.txt", "junk");
    let folder = block_on(project.repository.start_trial(&branch, &joint)).unwrap();
    assert!(!folder.join("left by a check.txt").exists());
    assert_eq!(read(&folder, "new.txt"), "new");
    assert_eq!(read(&folder, "mine.txt"), "mine");
    write(&folder, "new.txt", "changed by a check");

    for _again in 0..2 {
        block_on(project.repository.end_trial(&branch)).unwrap();
        assert!(!folder.exists());
    }
    assert_eq!(head(root), before);
    assert_eq!(project.git_branches(), git_branches);
    assert!(project.is_clean());
    assert_eq!(git(root, &["worktree", "list"]).lines().count(), 2);
}

#[test]
fn a_merge_that_was_tried_waits_for_another_try_if_the_project_has_news() {
    let project = Project::new();
    let root = project.root();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    let merge = |tried: &Joint| {
        let checked = Some((tried.onto.as_str(), tried.work.as_str()));
        block_on(project.repository.merge(&branch, "Merge it", checked)).unwrap()
    };
    let tried = joint(&project, &branch);
    write(root, "mine.txt", "mine");
    save(root, "Mine");
    assert_eq!(merge(&tried), Merged::Moved);
    assert_eq!(titles(root, "main"), ["Mine", "First"]);

    assert!(matches!(
        merge(&joint(&project, &branch)),
        Merged::Done(Some(_))
    ));
    let outcome = block_on(project.repository.outcome(&branch)).unwrap();
    assert_eq!(outcome, Outcome::NothingNew);
}

#[test]
fn what_would_keep_it_from_being_merged_shows_before_anything_is_tried() {
    let project = Project::new();
    let root = project.root();
    let branch = project.branch_with("pr-1", "shared.txt", "theirs\n");
    write(root, "shared.txt", "mine\n");
    let refused = block_on(project.repository.outcome(&branch)).unwrap_err();
    assert!(refused.to_string().contains("shared.txt"), "{refused}");
    save(root, "Mine");
    assert_eq!(
        block_on(project.repository.outcome(&branch)).unwrap(),
        Outcome::Conflict(vec!["shared.txt".into()])
    );
}

#[test]
fn a_trial_goes_with_its_branch() {
    let project = Project::new();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    let joint = joint(&project, &branch);
    let folder = block_on(project.repository.start_trial(&branch, &joint)).unwrap();
    block_on(project.repository.remove_branch(&branch)).unwrap();
    assert!(!folder.exists());
    assert!(!branch.folder.parent().unwrap().exists());
}

fn copy(project: &Project, branch: &BranchPlace, id: &str, work: &Path) -> WorkCopy {
    block_on(project.repository.copy_work(branch, id, work)).unwrap()
}

#[test]
fn whoever_tries_work_out_has_a_copy_and_leaves_nothing_behind() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "docs");
    write(&step.folder, "docs.txt", "docs");
    project.commit(&step.folder, "Work");
    write(&step.folder, "ignored/built", "built");
    write(&step.folder, "not committed.txt", "half");

    let git_branches = project.git_branches();
    let first = copy(&project, &branch, "look", &step.folder);
    assert_eq!(first.folder, step.folder.with_file_name("look_copy"));
    assert_eq!(read(&first.folder, "docs.txt"), "docs");
    assert!(!first.folder.join("not committed.txt").exists());
    let changed = |since: &str, commit: &str| {
        let changed = block_on(project.repository.changes_since(since, commit, 1_000)).unwrap();
        let files = changed.into_iter().map(|changed| changed.file);
        files.collect::<Vec<_>>()
    };
    assert_eq!(changed(&first.started_from, &first.commit), ["docs.txt"]);

    // Whatever is done there stays there, and is gone when there is something new.
    write(&first.folder, "docs.txt", "broken");
    write(&first.folder, "ignored/built", "for the next time");
    write(&first.folder, "mine/try.txt", "mine");
    save(&first.folder, "Mine");
    write(&first.folder, "mine/shop/try.txt", "mine");
    init(&first.folder.join("mine/shop"));
    write(&step.folder, "more.txt", "more");
    project.commit(&step.folder, "More");
    let second = copy(&project, &branch, "look", &step.folder);
    assert_eq!(second.folder, first.folder);
    assert_eq!(read(&second.folder, "docs.txt"), "docs");
    assert_eq!(read(&second.folder, "more.txt"), "more");
    assert_eq!(read(&second.folder, "ignored/built"), "for the next time");
    assert!(!second.folder.join("mine").exists());
    let since = changed(&first.commit, &second.commit);
    assert_eq!(since, ["more.txt", "not committed.txt"]);
    assert_eq!(project.git_branches(), git_branches);

    for _again in 0..2 {
        block_on(project.repository.remove_copy(&second.folder)).unwrap();
        assert!(!second.folder.exists());
    }
    let no_copy = block_on(project.repository.remove_copy(&step.folder)).unwrap_err();
    assert!(no_copy.to_string().contains("is no copy"), "{no_copy}");
    assert!(step.folder.exists());
}

#[test]
fn a_copy_of_a_branch_has_all_that_is_new_in_it_and_goes_with_it() {
    let project = Project::new();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    let first = copy(&project, &branch, "try", &branch.folder);
    assert_eq!(first.started_from, branch.started_from);
    assert_eq!(read(&first.folder, "new.txt"), "new");
    // In the middle of a merge that does not work out.
    write(&first.folder, "shared.txt", "mine\n");
    save(&first.folder, "Mine");
    let mine = head(&first.folder);
    git(
        &first.folder,
        &["checkout", "--quiet", "--detach", "HEAD~1"],
    );
    write(&first.folder, "shared.txt", "other\n");
    save(&first.folder, "Other");
    assert!(!try_git(&first.folder, &["merge", &mine]).status.success());
    let second = copy(&project, &branch, "try", &branch.folder);
    assert_eq!(second, first);
    assert_eq!(read(&second.folder, "shared.txt"), "one\ntwo\nthree\n");
    assert_eq!(git(&second.folder, &["status", "--porcelain"]), "");

    block_on(project.repository.remove_branch(&branch)).unwrap();
    assert!(!second.folder.exists());
    assert!(!branch.folder.parent().unwrap().exists());
}

#[test]
fn a_copy_that_was_forgotten_goes_with_whatever_is_in_it() {
    let project = Project::new();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    let left = copy(&project, &branch, "try", &branch.folder);
    write(&left.folder, "mine.txt", "mine");
    assert!(block_on(project.repository.remove_if_saved(&left.folder)).unwrap());
    assert!(!left.folder.exists());
}

#[test]
fn the_project_is_copied_as_it_is_now() {
    let project = Project::new();
    let root = project.root().to_owned();
    write(&root, "gone.txt", "one\n");
    write(&root, "file", "a file\n");
    write(&root, "folder/inside.txt", "inside\n");
    save(&root, "Second");
    let committed = git(&root, &["rev-parse", "HEAD"]);

    write(&root, "shared.txt", "one\nmine\nthree\n");
    write(&root, "staged.txt", "staged\n");
    git(&root, &["add", "staged.txt"]);
    write(&root, "new/deep.txt", "new\n");
    write(&root, ".env", "secret\n");
    fs::remove_file(root.join("gone.txt")).unwrap();
    // What was a file is a folder now, and the other way around.
    fs::remove_file(root.join("file")).unwrap();
    write(&root, "file/inside.txt", "a folder\n");
    fs::remove_dir_all(root.join("folder")).unwrap();
    write(&root, "folder", "a file\n");
    let in_git = || {
        let status = git(&root, &["status", "--porcelain"]);
        [
            status,
            git(&root, &["count-objects"]),
            project.git_branches(),
        ]
    };
    let before = in_git();

    let worktrees = project.worktrees();
    let copy = || {
        block_on(
            project
                .repository
                .copy_project(&worktrees, "try-out", "tester"),
        )
    };
    let first = copy().unwrap();
    assert_eq!(first.folder, worktrees.join("try-out/tester_copy"));
    assert_eq!(first.commit, committed);
    assert_eq!(read(&first.folder, "shared.txt"), "one\nmine\nthree\n");
    assert_eq!(read(&first.folder, "staged.txt"), "staged\n");
    assert_eq!(read(&first.folder, "new/deep.txt"), "new\n");
    assert_eq!(read(&first.folder, "file/inside.txt"), "a folder\n");
    assert_eq!(read(&first.folder, "folder"), "a file\n");
    assert!(!first.folder.join("gone.txt").exists());
    assert!(!first.folder.join(".env").exists());
    assert_eq!(in_git(), before);

    // An earlier hub may have ended while it was made.
    write(&first.folder, "left.txt", "left\n");
    fs::remove_file(root.join("staged.txt")).unwrap();
    let second = copy().unwrap();
    assert_eq!(second.folder, first.folder);
    assert!(!second.folder.join("left.txt").exists());
    assert!(!second.folder.join("staged.txt").exists());

    block_on(project.repository.remove_copy(&second.folder)).unwrap();
    assert!(!worktrees.join("try-out").exists());
    assert_eq!(git(&root, &["worktree", "list"]).lines().count(), 1);
}
