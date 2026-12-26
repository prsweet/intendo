use super::*;

fn remove_step(project: &Project, branch: &BranchPlace, step: &StepPlace) {
    block_on(project.repository.remove_step(branch, step)).unwrap();
}

#[test]
fn nothing_is_left_of_a_step_whose_work_is_in_the_branch() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let accepted = project.step(&branch, "api");
    write(&accepted.folder, "api.txt", "api");
    write(&accepted.folder, "ignored/built", "built");
    project.commit(&accepted.folder, "Work");
    project.accept(&branch, &accepted, "The API");
    let empty = project.step(&branch, "empty");
    for _again in 0..2 {
        remove_step(&project, &branch, &accepted);
        remove_step(&project, &branch, &empty);
        assert!(!accepted.folder.exists() && !empty.folder.exists());
        assert_eq!(project.git_branches(), "intendo/pr-1\nmain");
    }
}

#[test]
fn unfinished_work_is_kept_but_in_no_git_branch() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "api");
    write(&step.folder, "done.txt", "done");
    project.commit(&step.folder, "Some");
    write(&step.folder, "half.txt", "half");
    for _again in 0..2 {
        remove_step(&project, &branch, &step);
        assert!(!step.folder.exists());
        let half = "refs/intendo/kept/pr-1/api:half.txt";
        assert_eq!(git(project.root(), &["show", half]), "half");
        assert_eq!(project.git_branches(), "intendo/pr-1\nmain");
    }
    // The step starts again under the same name, and what was kept stays.
    let again = project.step(&branch, "api");
    assert_eq!(again.git_branch, step.git_branch);
    assert!(!again.folder.join("half.txt").exists());
    write(&again.folder, "other.txt", "other");
    remove_step(&project, &branch, &again);
    let kept = [
        "refs/intendo/kept/pr-1/api:half.txt",
        "refs/intendo/kept/pr-1/api-2:other.txt",
    ];
    assert_eq!(git(project.root(), &["show", kept[0]]), "half");
    assert_eq!(git(project.root(), &["show", kept[1]]), "other");
}

#[test]
fn work_is_kept_wherever_an_agent_went_with_it() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "api");
    write(&step.folder, "one.txt", "1");
    project.commit(&step.folder, "One");
    git(&step.folder, &["checkout", "--quiet", "--detach", "HEAD~1"]);
    write(&step.folder, "two.txt", "2");
    remove_step(&project, &branch, &step);
    let everything = git(
        project.root(),
        &["log", "--all", "--format=%s", "--name-only"],
    );
    assert!(everything.contains("one.txt") && everything.contains("two.txt"));

    let step = project.step(&branch, "docs");
    git(&step.folder, &["checkout", "--quiet", "--detach"]);
    write(&step.folder, "docs.txt", "docs");
    remove_step(&project, &branch, &step);
    let docs = "refs/intendo/kept/pr-1/docs:docs.txt";
    assert_eq!(git(project.root(), &["show", docs]), "docs");
    assert_eq!(project.git_branches(), "intendo/pr-1\nmain");
}

#[test]
fn a_folder_that_the_user_deleted_is_forgotten() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "api");
    fs::remove_dir_all(&step.folder).unwrap();
    remove_step(&project, &branch, &step);
    assert_eq!(project.git_branches(), "intendo/pr-1\nmain");
    assert_eq!(project.step(&branch, "api"), step);
}

#[test]
fn a_dropped_branch_keeps_its_work_and_a_merged_one_goes() {
    let project = Project::new();
    let dropped = project.branch_with("dropped", "one.txt", "1");
    let merged = project.branch_with("merged", "two.txt", "2");
    let empty = project.branch("empty");
    assert!(matches!(project.merge(&merged).unwrap(), Merged::Done(_)));
    for _again in 0..2 {
        for branch in [&dropped, &merged, &empty] {
            block_on(project.repository.remove_branch(branch)).unwrap();
        }
        assert_eq!(project.git_branches(), "intendo/dropped\nmain");
        assert!(project.has_no_folders());
    }
    assert!(project.is_clean());
}

#[test]
fn a_branch_that_was_merged_as_one_commit_elsewhere_goes_too() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    project.do_step(&branch, "one", "one.txt", "1");
    project.do_step(&branch, "two", "two.txt", "2");
    git(project.root(), &["merge", "--squash", &branch.git_branch]);
    save(project.root(), "Squashed");
    block_on(project.repository.remove_branch(&branch)).unwrap();
    assert_eq!(project.git_branches(), "main");
}

#[test]
fn a_folder_with_submodules_goes_once_they_are_saved() {
    let project = Project::new();
    let library = project.path("library");
    fs::create_dir(&library).unwrap();
    init(&library);
    write(&library, "lib.txt", "lib");
    save(&library, "Library");
    let url = library.to_str().unwrap();
    git(project.root(), &["submodule", "--quiet", "add", url, "lib"]);
    save(project.root(), "With library");

    let branch = project.branch("pr-1");
    let step = project.step(&branch, "api");
    let update = ["submodule", "--quiet", "update", "--init"];
    git(&step.folder, &update);
    let inside = step.folder.join("lib");
    git(&inside, &["config", "user.name", "Me"]);
    git(&inside, &["config", "user.email", "me@example.com"]);

    write(&inside, "lib.txt", "changed");
    let remove = || block_on(project.repository.remove_step(&branch, &step));
    assert!(refusal(remove()).contains("committed: lib"));
    save(&inside, "Only here");
    assert!(refusal(remove()).contains("commits that are nowhere else"));
    assert_eq!(read(&inside, "lib.txt"), "changed");

    git(
        &inside,
        &["push", "--quiet", "origin", "HEAD:refs/heads/changed"],
    );
    remove().unwrap();
    assert!(!step.folder.exists());
    block_on(project.repository.remove_branch(&branch)).unwrap();
    let kept = "refs/intendo/kept/pr-1/api";
    assert!(!git(project.root(), &["rev-parse", "--verify", kept]).is_empty());
    assert!(!project.git_branches().contains(&step.git_branch));
}

#[test]
fn a_folder_is_only_removed_if_everything_in_it_is_committed() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "api");
    let remove = || block_on(project.repository.remove_if_saved(&step.folder)).unwrap();
    write(&step.folder, "half.txt", "half");
    assert!(!remove());
    assert!(step.folder.join("half.txt").exists());

    project.commit(&step.folder, "Some");
    assert!(remove());
    assert!(!step.folder.exists());
    // The project has not got this, so it is kept.
    assert_eq!(project.git_branches(), "intendo/pr-1\nmain");
    let half = "refs/intendo/kept/pr-1/api:half.txt";
    assert_eq!(git(project.root(), &["show", half]), "half");
    assert!(!remove());

    assert!(block_on(project.repository.remove_if_saved(&branch.folder)).unwrap());
    assert_eq!(project.git_branches(), "main");
    assert!(!block_on(project.repository.remove_if_saved(project.root())).unwrap());
}

#[test]
fn a_folder_that_the_user_has_locked_stays_with_everything_in_it() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "api");
    write(&step.folder, "ignored/mine", "mine");
    let folder = step.folder.to_str().unwrap();
    git(project.root(), &["worktree", "lock", folder]);
    let removed = block_on(project.repository.remove_step(&branch, &step));
    assert!(refusal(removed).contains("locked"));
    assert_eq!(read(&step.folder, "ignored/mine"), "mine");

    git(project.root(), &["worktree", "unlock", folder]);
    remove_step(&project, &branch, &step);
    assert!(!step.folder.exists());
}

#[test]
fn what_a_stopped_hub_had_not_deleted_yet_goes_with_the_next_branch() {
    let project = Project::new();
    let left = project.worktrees().join(".removed/1-0");
    write(&left, "target/built", "built");
    let branch = project.branch("pr-1");
    block_on(project.repository.remove_branch(&branch)).unwrap();
    assert!(project.has_no_folders());
}

/// Such as a pull request that was only read: nothing of it is the user's to keep.
#[test]
fn a_branch_to_which_nothing_was_added_leaves_nothing_behind() {
    let project = Project::new();
    let theirs = project.branch("theirs");
    project.do_step(&theirs, "api", "api.txt", "new");
    let started_from = Base::Commit(theirs.git_branch.clone());
    let [read, changed] =
        ["read", "changed"].map(|id| project.try_branch(id, &started_from, &[]).unwrap());
    project.do_step(&changed, "docs", "docs.txt", "new");
    for branch in [&read, &changed] {
        block_on(project.repository.remove_branch(branch)).unwrap();
    }
    let left = project.git_branches();
    assert!(!left.contains(&read.git_branch), "{left}");
    assert!(left.contains(&changed.git_branch), "{left}");
    assert!(left.contains(&theirs.git_branch), "{left}");
}
