use super::*;

#[cfg(unix)]
fn after_merge(root: &Path, command: &str) {
    use std::os::unix::fs::PermissionsExt as _;

    let path = ".git/hooks/post-merge";
    write(root, path, &format!("#!/bin/sh\nset -e\n{command}\n"));
    fs::set_permissions(root.join(path), fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn a_later_commit_does_not_get_credit_for_the_merge() {
    let project = Project::new();
    let root = project.root();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    after_merge(
        root,
        "echo later > later.txt\ngit add later.txt\ngit commit -m Later",
    );
    let result = project.merge(&branch).unwrap();
    assert_eq!(titles(root, "main"), ["Later", "Merge it", "First"]);
    assert_eq!(
        result,
        Merged::Done(Some(MergeCommit {
            commit: git(root, &["rev-parse", "HEAD^"]),
            tree: git(root, &["rev-parse", "HEAD^^{tree}"]),
        }))
    );
}

#[cfg(unix)]
#[test]
fn the_parents_identify_a_merge_even_when_a_hook_changes_its_files() {
    let project = Project::new();
    let root = project.root();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    let before = head(root);
    let work = head(&branch.folder);
    // Git can still have MERGE_HEAD during post-merge, so commit --amend would refuse.
    after_merge(
        root,
        r#"echo changed > new.txt
git add new.txt
original=$(git rev-parse HEAD)
tree=$(git write-tree)
changed=$(git commit-tree "$tree" -p "$original^1" -p "$original^2" -m 'Merge it')
git update-ref HEAD "$changed" "$original""#,
    );
    let result = project.merge(&branch).unwrap();
    assert_eq!(git(root, &["show", "HEAD:new.txt"]), "changed");
    assert_eq!(
        git(root, &["log", "-1", "--format=%P"]),
        format!("{before} {work}")
    );
    assert!(project.is_clean());
    assert_eq!(
        result,
        Merged::Done(Some(MergeCommit {
            commit: head(root),
            tree: git(root, &["rev-parse", "HEAD^{tree}"]),
        }))
    );
}

#[cfg(unix)]
#[test]
fn an_edit_left_by_a_post_merge_hook_stays_outside_the_reported_tree() {
    let project = Project::new();
    let root = project.root();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    after_merge(root, "echo changed > new.txt");
    let result = project.merge(&branch).unwrap();
    assert_eq!(read(root, "new.txt"), "changed\n");
    assert_eq!(git(root, &["show", ":new.txt"]), "new");
    assert_eq!(git(root, &["show", "HEAD:new.txt"]), "new");
    assert_eq!(
        result,
        Merged::Done(Some(MergeCommit {
            commit: head(root),
            tree: git(&branch.folder, &["rev-parse", "HEAD^{tree}"]),
        }))
    );
}

#[cfg(unix)]
#[test]
fn a_destination_that_took_the_work_another_way_has_nothing_left_to_merge() {
    let project = Project::new();
    let root = project.root();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    after_merge(root, "git update-ref HEAD HEAD^2");
    assert_eq!(project.merge(&branch).unwrap(), Merged::Done(None));
    assert_eq!(head(root), head(&branch.folder));
}

#[cfg(unix)]
#[test]
fn a_merge_taken_back_at_once_is_reported_and_the_branch_stays() {
    let project = Project::new();
    let root = project.root();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    let before = head(root);
    after_merge(root, "git update-ref HEAD HEAD^1");
    let error = refusal(project.merge(&branch));
    assert!(
        error.contains("`main` does not have it any more"),
        "{error}"
    );
    assert_eq!(head(root), before);
    assert_eq!(read(&branch.folder, "new.txt"), "new");
}

#[cfg(unix)]
#[test]
fn a_merge_of_the_same_branch_that_is_under_way_is_waited_for() {
    use std::os::unix::fs::PermissionsExt as _;

    let project = Project::new();
    let root = project.root();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    let hook = root.join(".git/hooks/pre-merge-commit");
    write(
        root,
        ".git/hooks/pre-merge-commit",
        "#!/bin/sh\ntouch .git/merging\nsleep 2\n",
    );
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    // As the hub that died left it running.
    let mut left_running = new_command("git")
        .current_dir(root)
        .args(["merge", "--quiet", "--no-ff", "-m", "Merge it"])
        .arg(&branch.git_branch)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .spawn()
        .unwrap();
    while !root.join(".git/merging").exists() {
        std::thread::yield_now();
    }

    assert!(matches!(project.merge(&branch).unwrap(), Merged::Done(_)));
    assert!(block_on(left_running.status()).unwrap().success());
    assert_eq!(titles(root, "main"), ["Merge it", "First"]);
}

#[test]
fn a_merge_keeps_what_the_user_is_working_on() {
    let project = Project::new();
    let root = project.root();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    write(root, "shared.txt", "mine");
    write(root, "notes.txt", "mine");
    for _again in 0..2 {
        assert!(matches!(project.merge(&branch).unwrap(), Merged::Done(_)));
        assert_eq!(titles(root, "main"), ["Merge it", "First"]);
        assert_eq!(read(root, "new.txt"), "new");
        assert_eq!(read(root, "shared.txt"), "mine");
        assert_eq!(read(root, "notes.txt"), "mine");
    }
    block_on(project.repository.remove_branch(&branch)).unwrap();
    assert!(matches!(project.merge(&branch).unwrap(), Merged::Done(_)));
}

#[test]
fn a_conflict_changes_nothing() {
    let project = Project::new();
    let root = project.root();
    let branch = project.branch_with("pr-1", "shared.txt", "theirs\n");
    write(root, "shared.txt", "mine\n");
    save(root, "Mine");
    let before = head(root);
    let conflict = Merged::Conflict(vec!["shared.txt".into()]);
    assert_eq!(project.merge(&branch).unwrap(), conflict);
    assert_eq!(head(root), before);
    assert!(project.is_clean());
}

#[test]
fn files_that_are_in_the_way_are_named_and_kept() {
    let project = Project::new();
    let root = project.root();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "work");
    write(&step.folder, "shared.txt", "theirs");
    write(&step.folder, "new.txt", "theirs");
    write(&step.folder, ".env", "theirs");
    git(&step.folder, &["add", "--force", ".env"]);
    project.commit(&step.folder, "Work");
    project.accept(&branch, &step, "Work");
    let before = head(root);

    write(root, "kept.txt", "mine");
    write(root, "shared.txt", "mine");
    write(root, "new.txt", "mine");
    write(root, ".env", "mine");
    let refusal_now = refusal(project.merge(&branch));
    assert!(
        refusal_now.contains("not committed: .env, new.txt, shared.txt."),
        "{refusal_now}"
    );
    for file in ["shared.txt", "new.txt", ".env"] {
        assert_eq!(read(root, file), "mine");
        fs::remove_file(root.join(file)).unwrap();
    }
    git(root, &["checkout", "--", "shared.txt"]);
    git(root, &["add", "kept.txt"]);
    assert!(refusal(project.merge(&branch)).contains("not committed: kept.txt."));
    assert_eq!(head(root), before);

    git(root, &["reset", "--quiet"]);
    assert!(matches!(project.merge(&branch).unwrap(), Merged::Done(_)));
    assert_eq!(read(root, "kept.txt"), "mine");
}

#[test]
fn a_file_that_only_changes_its_capitals_is_not_in_the_way() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "work");
    git(&step.folder, &["mv", "shared.txt", "Shared.txt"]);
    project.commit(&step.folder, "Work");
    project.accept(&branch, &step, "Work");
    assert!(matches!(project.merge(&branch).unwrap(), Merged::Done(_)));
    let files = git(project.root(), &["ls-files"]);
    assert_eq!(files, ".gitignore\nShared.txt");
    assert!(project.is_clean());
}

#[test]
fn a_branch_is_merged_wherever_it_came_from() {
    let project = Project::new();
    let root = project.root();
    let elsewhere = project.path("else where");
    git(root, &["branch", "nowhere"]);
    let folder = elsewhere.to_str().unwrap();
    git(
        root,
        &["worktree", "add", "--quiet", "-b", "elsewhere", folder],
    );
    let before = head(root);
    for into in ["elsewhere", "nowhere"] {
        let branch = project
            .try_branch(into, &Base::Commit(into.into()), &[])
            .unwrap();
        project.do_step(&branch, "work", "new.txt", "new");
        for _again in 0..2 {
            assert!(matches!(project.merge(&branch).unwrap(), Merged::Done(_)));
        }
        assert_eq!(titles(root, into), ["Merge it", "First"]);
        block_on(project.repository.remove_branch(&branch)).unwrap();
    }
    assert_eq!(read(&elsewhere, "new.txt"), "new");
    assert_eq!(head(root), before);
    assert_eq!(git(root, &["worktree", "list"]).lines().count(), 2);
    assert!(project.has_no_folders());
}

#[test]
#[cfg(unix)]
fn a_merge_aside_does_not_overwrite_a_commit_made_during_a_hook() {
    use std::os::unix::fs::PermissionsExt as _;

    let project = Project::new();
    let root = project.root();
    git(root, &["branch", "elsewhere"]);
    let branch = project
        .try_branch("aside", &Base::Commit("elsewhere".into()), &[])
        .expect("branch");
    project.do_step(&branch, "work", "new.txt", "new");
    write(root, "mine.txt", "mine");
    save(root, "Mine");
    let hook = ".git/hooks/pre-merge-commit";
    write(
        root,
        hook,
        "#!/bin/sh\ngit update-ref refs/heads/elsewhere refs/heads/main\n",
    );
    fs::set_permissions(root.join(hook), fs::Permissions::from_mode(0o755)).expect("hook");
    assert_eq!(project.merge(&branch).expect("merge"), Merged::Moved);
    assert_eq!(git(root, &["rev-parse", "elsewhere"]), head(root));
}

#[test]
fn the_users_hooks_decide_about_a_merge() {
    let project = Project::new();
    let root = project.root();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    git(root, &["branch", "nowhere"]);
    let aside = project
        .try_branch("aside", &Base::Commit("nowhere".into()), &[])
        .unwrap();
    project.do_step(&aside, "work", "aside.txt", "new");
    write(root, "shared.txt", "mine");
    let before = head(root);

    let ran = hook(root, "pre-merge-commit", false);
    for branch in [&branch, &aside] {
        assert!(refusal(project.merge(branch)).contains("the hook says no"));
        assert!(ran.exists());
        fs::remove_file(&ran).unwrap();
        assert_eq!(git(root, &["rev-parse", &branch.into]), before);
    }
    assert!(!root.join("new.txt").exists());
    assert_eq!(read(root, "shared.txt"), "mine");

    hook(root, "pre-merge-commit", true);
    assert!(matches!(project.merge(&branch).unwrap(), Merged::Done(_)));
    assert!(ran.exists());
}

#[test]
fn a_merge_of_the_users_own_is_left_alone() {
    let project = Project::new();
    let root = project.root();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    git(root, &["checkout", "--quiet", "-b", "other"]);
    write(root, "shared.txt", "other");
    save(root, "Other");
    git(root, &["checkout", "--quiet", "main"]);
    write(root, "shared.txt", "main");
    save(root, "Main");
    assert!(!try_git(root, &["merge", "other"]).status.success());
    assert!(refusal(project.merge(&branch)).contains("another merge is not finished"));
    assert!(root.join(".git/MERGE_HEAD").exists());
}

#[test]
fn a_git_branch_that_is_gone_is_named() {
    let project = Project::new();
    let branch = project.branch_with("pr-1", "new.txt", "new");
    git(project.root(), &["branch", "-m", "main", "trunk"]);
    assert!(refusal(project.merge(&branch)).contains("no git branch `main` any more"));
}
