use super::*;

#[test]
fn a_commit_has_everything_in_the_folder() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "api");
    let folder = &step.folder;
    assert!(!project.commit(folder, "Nothing"));
    write(folder, "a \"new\"\nfile", "new");
    fs::rename(folder.join("shared.txt"), folder.join("moved.txt")).unwrap();
    write(folder, "ignored/built", "built");
    assert!(project.commit(folder, "#1 Work"));
    assert_eq!(git(folder, &["status", "--porcelain"]), "");
    assert_eq!(git(folder, &["log", "-1", "--format=%s"]), "#1 Work");
    assert_eq!(
        git(folder, &["ls-files", "-z"]).trim_end_matches('\0'),
        ".gitignore\0a \"new\"\nfile\0moved.txt"
    );
}

#[test]
fn hooks_and_signing_are_left_out_in_our_own_folders() {
    let project = Project::new();
    let root = project.root();
    git(root, &["config", "commit.gpgSign", "true"]);
    git(root, &["config", "gpg.program", "false"]);
    let ran = ["pre-commit", "commit-msg", "post-checkout", "post-merge"]
        .map(|name| hook(root, name, false));
    project.branch_with("pr-1", "new.txt", "new");
    for ran in ran {
        assert!(!ran.exists(), "{}", ran.display());
    }
}

#[test]
fn a_broken_folder_is_not_taken_for_a_repository_around_it() {
    let project = Project::new();
    init(project.around.path());
    let branch = project.branch("pr-1");
    fs::remove_file(branch.folder.join(".git")).unwrap();
    assert!(block_on(project.repository.commit(&branch.folder, "Work")).is_err());
    let around = try_git(project.around.path(), &["rev-parse", "--verify", "HEAD"]);
    assert!(!around.status.success());
}

#[test]
fn what_is_new_in_a_branch_is_brought_in() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "docs");
    let bring_in = || project.bring_in(&step.folder, &branch.git_branch);
    assert_eq!(bring_in(), BroughtIn::NothingNew);

    write(&step.folder, "docs.txt", "docs");
    project.do_step(&branch, "api", "api.txt", "api");
    project.commit(&step.folder, "Work");
    assert_eq!(bring_in(), BroughtIn::Joined);
    assert_eq!(read(&step.folder, "api.txt"), "api");
    assert_eq!(read(&step.folder, "docs.txt"), "docs");
    assert_eq!(bring_in(), BroughtIn::NothingNew);
}

#[test]
fn a_conflict_stays_until_it_is_committed() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "docs");
    let file = "a \"file\"\nwith lines";
    write(&step.folder, file, "mine\n");
    project.commit(&step.folder, "Work");
    project.do_step(&branch, "api", file, "theirs\n");

    let bring_in = || project.bring_in(&step.folder, &branch.git_branch);
    let conflict = BroughtIn::Conflict(vec![file.into()]);
    assert_eq!(bring_in(), conflict);
    let marked = read(&step.folder, file);
    assert!(marked.contains("<<<<<<<") && marked.contains("mine") && marked.contains("theirs"));
    write(&step.folder, file, "both\n");
    assert_eq!(bring_in(), conflict);
    assert!(project.commit(&step.folder, "Sorted out"));
    assert_eq!(bring_in(), BroughtIn::NothingNew);
}

#[test]
fn a_conflict_that_ends_as_it_was_is_committed_too() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "docs");
    write(&step.folder, "x.txt", "mine\n");
    project.commit(&step.folder, "Work");
    project.do_step(&branch, "api", "x.txt", "theirs\n");
    project.bring_in(&step.folder, &branch.git_branch);
    write(&step.folder, "x.txt", "mine\n");
    assert!(project.commit(&step.folder, "Mine is right"));
    assert_eq!(
        project.bring_in(&step.folder, &branch.git_branch),
        BroughtIn::NothingNew
    );
}

#[test]
fn a_step_is_one_commit_with_exactly_its_files() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "api");
    write(&step.folder, "one.txt", "1");
    project.commit(&step.folder, "Some");
    write(&step.folder, "two.txt", "2");
    fs::remove_file(step.folder.join("shared.txt")).unwrap();
    project.commit(&step.folder, "More");
    for _again in 0..2 {
        project.accept(&branch, &step, "The API");
        assert_eq!(titles(&branch.folder, "HEAD"), ["The API", "First"]);
        assert_eq!(
            git(&branch.folder, &["ls-files"]),
            ".gitignore\none.txt\ntwo.txt"
        );
        assert_eq!(git(&branch.folder, &["status", "--porcelain"]), "");
        assert!(!branch.folder.join("shared.txt").exists());
    }
    block_on(project.repository.remove_step(&branch, &step)).unwrap();
    project.accept(&branch, &step, "The API");
    assert_eq!(titles(&branch.folder, "HEAD"), ["The API", "First"]);
}

#[test]
fn only_what_was_checked_with_everything_else_is_accepted() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "docs");
    write(&step.folder, "docs.txt", "docs");
    let accept = || refusal(block_on(project.repository.accept(&branch, &step, "Docs")));
    project.commit(&step.folder, "Work");
    project.do_step(&branch, "api", "api.txt", "api");
    assert!(accept().contains("does not have everything yet"));
    assert_eq!(titles(&branch.folder, "HEAD"), ["The api", "First"]);
}

#[test]
fn a_step_without_changes_adds_no_commit() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "api");
    project.accept(&branch, &step, "Nothing");
    assert_eq!(titles(&branch.folder, "HEAD"), ["First"]);
}

#[test]
fn a_conflict_with_the_project_is_only_sorted_out_once() {
    let project = Project::new();
    let branch = project.branch_with("pr-1", "x.txt", "branch\n");
    write(project.root(), "x.txt", "project\n");
    save(project.root(), "Second");
    let conflict = vec![PathBuf::from("x.txt")];
    assert_eq!(
        project.merge(&branch).unwrap(),
        Merged::Conflict(conflict.clone())
    );

    let step = project.step(&branch, "sort-out");
    assert_eq!(
        project.bring_in(&step.folder, &branch.into),
        BroughtIn::Conflict(conflict)
    );
    // As the branch had it, so that no file of it changes.
    write(&step.folder, "x.txt", "branch\n");
    project.commit(&step.folder, "Sorted out");
    for _again in 0..2 {
        project.accept(&branch, &step, "Join the project");
    }
    assert_eq!(
        titles(&branch.folder, "HEAD"),
        ["Join the project", "The work", "First"]
    );
    assert!(matches!(project.merge(&branch).unwrap(), Merged::Done(_)));
    assert_eq!(read(project.root(), "x.txt"), "branch\n");
}

#[test]
fn what_is_left_after_the_commit_neither_counts_nor_keeps_the_git_branch() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "docs");
    write(&step.folder, "docs.txt", "docs");
    project.commit(&step.folder, "Work");
    project.do_step(&branch, "api", "api.txt", "api");
    write(&step.folder, "cache/built.log", "built");

    let joined = project.bring_in(&step.folder, &branch.git_branch);
    assert_eq!(joined, BroughtIn::Joined);
    project.accept(&branch, &step, "Docs");
    assert_eq!(
        git(&branch.folder, &["ls-files"]),
        ".gitignore\napi.txt\ndocs.txt\nshared.txt"
    );
    assert_eq!(read(&step.folder, "cache/built.log"), "built");

    block_on(project.repository.remove_step(&branch, &step)).unwrap();
    assert!(!step.folder.exists());
    assert_eq!(project.git_branches(), "intendo/pr-1\nmain");
    let kept = "refs/intendo/kept/pr-1/docs:cache/built.log";
    assert_eq!(git(project.root(), &["show", kept]), "built");
}

#[test]
fn what_is_not_committed_can_be_discarded_in_our_folders_only() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "docs");
    write(&step.folder, "docs.txt", "docs");
    project.commit(&step.folder, "Work");
    write(&step.folder, "docs.txt", "changed by the check");
    write(&step.folder, "cache/built.log", "built");
    write(&step.folder, "ignored/built", "kept");
    write(project.root(), "mine.txt", "mine");

    let discard = |folder: &Path| block_on(project.repository.discard_uncommitted(folder));
    discard(&step.folder).unwrap();
    assert_eq!(read(&step.folder, "docs.txt"), "docs");
    assert!(!step.folder.join("cache").exists());
    assert_eq!(read(&step.folder, "ignored/built"), "kept");
    assert!(discard(project.root()).is_err());
    assert_eq!(read(project.root(), "mine.txt"), "mine");
}

#[test]
fn what_is_never_source_is_neither_committed_nor_unsaved() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "api");
    let junk = [
        "src/__pycache__/api.pyc",
        "old.pyc",
        ".pytest_cache/v/cache",
        "node_modules/left/index.js",
        "sub/.DS_Store",
        "Thumbs.db",
        "build/CACHEDIR.TAG",
        "build/deep/out",
    ];
    for file in junk {
        write(&step.folder, file, "junk");
    }
    write(&step.folder, "src/api.py", "api");
    assert!(project.commit(&step.folder, "Work"));
    assert_eq!(
        git(&step.folder, &["ls-files"]),
        ".gitignore\nshared.txt\nsrc/api.py"
    );
    assert!(!project.commit(&step.folder, "Again"));

    project.accept(&branch, &step, "The API");
    block_on(project.repository.remove_step(&branch, &step)).unwrap();
    assert!(!step.folder.exists());
    assert_eq!(project.git_branches(), "intendo/pr-1\nmain");
    // Nothing of it was worth keeping, and nothing of the user's changed.
    let kept = git(project.root(), &["for-each-ref", "refs/intendo"]);
    assert_eq!(kept, "");
    let excluded = fs::read_to_string(project.root().join(".git/info/exclude"));
    assert!(!excluded.unwrap_or_default().contains("pycache"));
}

#[test]
fn a_tracked_file_counts_whatever_its_name_is() {
    let project = Project::new();
    write(project.root(), "data.pyc", "one");
    write(project.root(), "cache/CACHEDIR.TAG", "tag");
    git(project.root(), &["add", "--force", "data.pyc", "cache"]);
    git(project.root(), &["commit", "--quiet", "-m", "Tracked"]);
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "api");
    write(&step.folder, "data.pyc", "two");
    write(&step.folder, "cache/new.txt", "new");
    assert!(project.commit(&step.folder, "Work"));
    assert_eq!(git(&step.folder, &["show", "HEAD:data.pyc"]), "two");
    assert_eq!(git(&step.folder, &["show", "HEAD:cache/new.txt"]), "new");
}
