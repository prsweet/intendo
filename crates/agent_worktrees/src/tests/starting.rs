use super::*;
use smol::future::{or, poll_once};
use smol::io::AsyncReadExt as _;
use smol::net::TcpListener;

#[test]
fn a_project_without_git_or_commits_is_refused_with_what_to_do() {
    let around = tempfile::tempdir().unwrap();
    let check = |folder: &Path, missing: Missing, command: &str| {
        assert_eq!(block_on(check_branches(folder)).unwrap_err(), missing);
        let words = refusal(block_on(Repository::open(folder.to_path_buf())));
        assert_eq!(words, missing.to_string());
        assert!(words.contains(command), "{words}");
    };
    let gone = around.path().join("none");
    check(&gone, Missing::Folder(gone.clone()), "open the project");
    check(around.path(), Missing::Repository, "git init");
    assert!(!around.path().join(".git").exists());
    init(around.path());
    check(around.path(), Missing::FirstCommit, "git commit");
    git(
        around.path(),
        &["commit", "--quiet", "--allow-empty", "-m", "First"],
    );
    assert_eq!(block_on(check_branches(around.path())), Ok(()));
    block_on(Repository::open(around.path().to_path_buf())).unwrap();
    git(around.path(), &["config", "user.useConfigOnly", "true"]);
    git(around.path(), &["config", "--unset", "user.name"]);
    check(around.path(), Missing::Identity, "git config user.name");
    git(around.path(), &["config", "user.name", "Me"]);
    git(around.path(), &["config", "--unset", "user.email"]);
    check(around.path(), Missing::Identity, "git config user.email");
}

#[test]
fn checking_a_moved_project_does_not_repair_its_branches() {
    let project = Project::new();
    let branch = project.branch("shop");
    let link = branch.folder.join(".git");
    let before = fs::read(&link).unwrap();
    let moved = project.path("moved");
    fs::rename(project.root(), &moved).unwrap();
    block_on(check_branches(&moved)).unwrap();
    assert_eq!(fs::read(&link).unwrap(), before);
    block_on(Repository::open(moved)).unwrap();
    assert_ne!(fs::read(link).unwrap(), before);
}

#[test]
fn a_branch_starts_from_the_last_commit_and_leaves_the_project_alone() {
    let project = Project::new();
    write(project.root(), "shared.txt", "not committed");
    write(project.root(), "new.txt", "not committed");
    let branch = project.branch("pr-1");
    assert_eq!(
        branch,
        BranchPlace {
            folder: project.worktrees().join("pr-1/branch"),
            git_branch: "intendo/pr-1".into(),
            started_from: head(project.root()),
            into: "main".into(),
            pushed: None,
        }
    );
    assert_eq!(read(&branch.folder, "shared.txt"), "one\ntwo\nthree\n");
    assert!(!branch.folder.join("new.txt").exists());
    assert_eq!(read(project.root(), "shared.txt"), "not committed");
    assert_eq!(git(project.root(), &["branch", "--show-current"]), "main");
}

#[test]
fn a_branch_starts_from_what_it_is_told_to() {
    let project = Project::new();
    let root = project.root();
    let first = head(root);
    git(root, &["tag", "v1"]);
    git(root, &["checkout", "--quiet", "-b", "feature/x"]);
    write(root, "x.txt", "x");
    save(root, "X");
    let feature = head(root);
    git(root, &["checkout", "--quiet", "main"]);
    write(root, "main.txt", "main");
    save(root, "Second");

    let start = |id: &str, name: &str| {
        let place = project.try_branch(id, &Base::Commit(name.into()), &[]);
        place.map(|place| (place.started_from, place.into))
    };
    assert_eq!(
        start("a", "feature/x").unwrap(),
        (feature.clone(), "feature/x".into())
    );
    assert_eq!(start("b", "v1").unwrap(), (first.clone(), "main".into()));
    assert_eq!(start("c", &first).unwrap(), (first.clone(), "main".into()));
    assert_eq!(start("d", "main~1").unwrap(), (first, "main".into()));
    for wrong in ["none", "--help", ""] {
        let refusal = refusal(start("e", wrong));
        assert!(refusal.contains("no branch, tag or commit"), "{refusal}");
    }
    assert!(!project.worktrees().join("e").exists());

    git(root, &["checkout", "--quiet", "--detach"]);
    assert_eq!(start("f", "feature/x").unwrap().0, feature);
    let refusal = refusal(project.try_branch("g", &Base::Project, &[]));
    assert!(refusal.contains("check out a git branch first"));
}

#[test]
fn a_pull_request_waiting_for_origin_does_not_block_another_start() {
    let project = Project::new();
    block_on(async {
        let origin = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("git://{}/shop", origin.local_addr().unwrap());
        git(project.root(), &["remote", "add", "origin", &url]);
        let worktrees = project.worktrees();
        let repository = &project.repository;
        let remote = owner(1, "remote");
        let mut fetching = std::pin::pin!(repository.start_branch(
            &worktrees,
            &remote,
            &Base::PullRequest(7),
            &[]
        ));
        let serve = async {
            let (mut connection, _) = origin.accept().await.unwrap();
            connection.read_exact(&mut [0; 4]).await.unwrap();
            assert!(
                poll_once(repository.turns.alone()).await.is_some(),
                "the fetch is holding the repository"
            );
            let local = repository
                .start_branch(&worktrees, &owner(1, "local"), &Base::Project, &[])
                .await
                .unwrap();
            assert_eq!(local.started_from, head(project.root()));
            drop(connection);
        };
        or(serve, async {
            panic!(
                "fetch ended before origin replied: {:?}",
                fetching.as_mut().await
            )
        })
        .await;
        assert!(refusal(fetching.await).contains("getting pull request 7"));
    });
}

#[test]
fn a_branch_starts_from_a_pull_request() {
    let project = Project::new();
    let origin = project.path("origin.git");
    git(
        project.root(),
        &["clone", "--quiet", "--bare", ".", origin.to_str().unwrap()],
    );
    git(
        project.root(),
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    let theirs = project.path("theirs");
    git(
        &origin,
        &["clone", "--quiet", ".", theirs.to_str().unwrap()],
    );
    git(&theirs, &["config", "user.name", "They"]);
    git(&theirs, &["config", "user.email", "they@example.com"]);
    write(&theirs, "theirs.txt", "theirs");
    save(&theirs, "Theirs");
    git(
        &theirs,
        &["push", "--quiet", "origin", "HEAD:refs/pull/7/head"],
    );

    let fetch_head = project.root().join(".git/FETCH_HEAD");
    fs::write(&fetch_head, "the user's fetch").unwrap();
    let branch = project
        .try_branch("pr-7", &Base::PullRequest(7), &[])
        .unwrap();
    assert_eq!(branch.started_from, head(&theirs));
    assert_eq!(branch.into, "main");
    assert_eq!(read(&branch.folder, "theirs.txt"), "theirs");
    assert_eq!(fs::read_to_string(fetch_head).unwrap(), "the user's fetch");
    assert!(git(project.root(), &["for-each-ref", "refs/intendo/fetch"]).is_empty());
    git(&origin, &["update-ref", "-d", "refs/pull/7/head"]);
    assert_eq!(
        project
            .try_branch("pr-7", &Base::PullRequest(7), &[])
            .unwrap(),
        branch
    );
    let refusal = refusal(project.try_branch("pr-8", &Base::PullRequest(8), &[]));
    assert!(refusal.contains("getting pull request 8"));
}

#[test]
fn a_branch_that_has_its_folder_is_the_answer_again() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    git(project.root(), &["checkout", "--quiet", "-b", "other"]);
    write(project.root(), "other.txt", "other");
    save(project.root(), "Other");
    assert_eq!(project.branch("pr-1"), branch);
}

#[test]
fn a_numbered_name_and_two_plans_with_the_same_branch_keep_their_own_work() {
    for order in [
        [owner(2, "ui"), owner(1, "ui-2")],
        [owner(1, "ui-2"), owner(2, "ui")],
    ] {
        let project = Project::new();
        let start = |who: &BranchOwner| {
            block_on(project.repository.start_branch(
                &project.worktrees(),
                who,
                &Base::Project,
                &[],
            ))
            .unwrap()
        };
        let first = project.branch("ui");
        let [second, third] = order;
        let two = start(&second);
        let three = start(&third);
        assert_ne!(first.folder, two.folder);
        assert_ne!(first.folder, three.folder);
        assert_ne!(two.folder, three.folder);
        block_on(project.repository.remove_branch(&first)).unwrap();
        assert_eq!(start(&second), two);
        assert_eq!(start(&third), three);
        block_on(
            project
                .repository
                .remove_abandoned(&project.worktrees(), &Abandoned::Branch(second)),
        )
        .unwrap();
        assert!(!two.folder.exists());
        assert!(three.folder.exists());
    }
}

#[test]
fn an_older_folder_without_an_owner_stays_available_by_its_saved_place_only() {
    let project = Project::new();
    let old = project.branch("ui");
    git(
        project.root(),
        &["config", "--unset", "branch.intendo/ui.intendoOwner"],
    );
    let new = project.branch("ui");
    assert_ne!(old.folder, new.folder);
    let step = project.step(&old, "api");
    assert_eq!(step.folder.parent(), old.folder.parent());
    assert!(new.folder.exists());
}

#[test]
fn a_missing_folder_loses_its_owner_but_keeps_its_commits() {
    let project = Project::new();
    let old = project.branch("ui");
    git(
        project.root(),
        &["worktree", "remove", old.folder.to_str().unwrap()],
    );
    let next = project.branch("ui");
    assert_ne!(next.git_branch, old.git_branch);
    for key in ["intendoOwner", "intendoStart", "intendoInto"] {
        let key = format!("branch.{}.{}", old.git_branch, key);
        assert_eq!(
            try_git(project.root(), &["config", "--local", "--get", &key])
                .status
                .code(),
            Some(1)
        );
    }
    assert_eq!(
        git(project.root(), &["rev-parse", &old.git_branch]),
        old.started_from
    );
}

#[test]
fn a_branch_cannot_be_named_like_a_try_out() {
    let project = Project::new();
    let branch = project.branch(".try-out-1");
    assert_eq!(branch.folder, project.worktrees().join("try-out-1/branch"));
}

#[test]
fn a_name_that_is_taken_is_changed() {
    let project = Project::new();
    git(project.root(), &["branch", "intendo/PR-1"]);
    let second = project.branch("pr-1");
    assert_eq!(second.git_branch, "intendo/pr-1-2");
    assert_eq!(second.folder, project.worktrees().join("pr-1-2/branch"));
    assert_eq!(project.branch("pr-1"), second);

    fs::create_dir_all(project.worktrees().join("mine")).unwrap();
    assert_eq!(project.branch("mine").git_branch, "intendo/mine-2");
    assert_eq!(
        project.branch("../../Über \"all\"").git_branch,
        "intendo/ber-all"
    );
    assert_eq!(project.branch("…").git_branch, "intendo/work");
}

#[test]
fn a_branch_has_everything_that_it_builds_on() {
    let project = Project::new();
    let one = project.branch_with("one", "one.txt", "1");
    let two = project.branch_with("two", "two.txt", "2");
    let merged = project.branch_with("merged", "merged.txt", "3");
    assert!(matches!(project.merge(&merged).unwrap(), Merged::Done(_)));

    let three = project
        .try_branch("three", &Base::Project, &[one.clone(), two])
        .unwrap();
    for file in ["one.txt", "two.txt", "merged.txt"] {
        assert!(three.folder.join(file).exists(), "{file}");
    }
    assert_eq!(three.into, "main");
    assert_eq!(head(&three.folder), three.started_from);

    let other = project.branch_with("other", "one.txt", "different");
    let refusal = refusal(project.try_branch("four", &Base::Project, &[one, other]));
    assert!(refusal.contains("the same lines in one.txt"), "{refusal}");
    assert!(!project.worktrees().join("four").exists());
}

#[test]
fn a_step_starts_from_the_newest_state_of_its_branch() {
    let project = Project::new();
    let branch = project.branch_with("pr-1", "before.txt", "before");
    let step = project.step(&branch, "tests");
    assert_eq!(
        step,
        StepPlace {
            folder: project.worktrees().join("pr-1/tests"),
            git_branch: "intendo/pr-1-tests".into(),
        }
    );
    assert_eq!(read(&step.folder, "before.txt"), "before");

    write(&step.folder, "mine.txt", "mine");
    assert_eq!(project.step(&branch, "tests"), step);
    assert_eq!(read(&step.folder, "mine.txt"), "mine");
}

#[test]
fn two_steps_never_share_a_folder() {
    let project = Project::new();
    let taken = project.branch("pr-1-tests");
    let branch = project.branch("pr-1");
    let tests = project.step(&branch, "tests");
    assert_ne!(tests.git_branch, taken.git_branch);
    let one = project.step(&branch, "a-b");
    let other = project.step(&branch, "A_b");
    assert_ne!(one, other);
    assert_eq!(project.step(&branch, "A_b"), other);
    let refusal = refusal(block_on(
        project.repository.start_step(&branch, "Branch", None),
    ));
    assert!(refusal.contains("can't be called `Branch`"));
}

#[test]
fn a_new_folder_has_what_the_project_names() {
    let project = Project::new();
    let root = project.root();
    write(root, ".worktreeinclude", ".env\n/ignored/kept\n*.txt\n");
    save(root, "Include");
    write(root, ".env", "secret");
    write(root, "in side/.env", "secret 2");
    write(root, "ignored/kept/a \"file\"\nwith lines", "kept");
    write(root, "ignored/other", "other");
    write(root, "draft.txt", "not ignored");
    #[cfg(unix)]
    std::os::unix::fs::symlink("a", root.join("ignored/kept/link")).unwrap();

    let branch = project.branch("pr-1");
    for _again in 0..2 {
        let step = project.step(&branch, "tests");
        let folder = &step.folder;
        assert_eq!(read(folder, ".env"), "secret");
        assert_eq!(read(folder, "in side/.env"), "secret 2");
        assert_eq!(read(folder, "ignored/kept/a \"file\"\nwith lines"), "kept");
        assert!(!folder.join("ignored/other").exists());
        assert!(!folder.join("draft.txt").exists());
        #[cfg(unix)]
        assert_eq!(
            fs::read_link(folder.join("ignored/kept/link")).unwrap(),
            Path::new("a")
        );
        assert!(!project.commit(folder, "Nothing"));
        fs::write(folder.join(".env"), "half").unwrap();
    }
}

#[test]
fn a_secret_never_gets_into_the_work() {
    let project = Project::new();
    let root = project.root();
    // An older branch that does not ignore it, and one that has its own.
    git(root, &["checkout", "--quiet", "-b", "old"]);
    write(root, ".gitignore", "");
    save(root, "Old");
    git(root, &["checkout", "--quiet", "-b", "own"]);
    write(root, ".env", "example");
    save(root, "Own");
    git(root, &["checkout", "--quiet", "main"]);
    write(root, ".worktreeinclude", ".env\n");
    save(root, "Include");
    write(root, ".env", "secret");

    for (name, expected) in [("old", None), ("own", Some("example"))] {
        let branch = project
            .try_branch(name, &Base::Commit(name.into()), &[])
            .unwrap();
        let step = project.step(&branch, "tests");
        let found = fs::read_to_string(step.folder.join(".env")).ok();
        assert_eq!(found.as_deref(), expected);
        assert!(!project.commit(&step.folder, "Nothing"));
    }
}

#[test]
fn what_is_asked_at_the_same_time_is_done_one_after_the_other() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let start = |id| project.repository.start_step(&branch, id, None);
    let (one, other) = block_on(smol::future::zip(start("one"), start("other")));
    assert_ne!(one.unwrap(), other.unwrap());
}

#[cfg(target_os = "macos")]
#[test]
fn a_large_build_is_copied_in_parts_and_all_of_it_arrives() {
    let project = Project::new();
    let root = project.root();
    write(root, ".gitignore", "target/\n");
    save(root, "Builds are ignored");
    for number in 0..700 {
        write(root, &format!("target/debug/deps/{number}.o"), "flat");
        write(root, &format!("target/debug/build/{number}/out/a"), "deep");
    }
    write(root, "target/debug/.fingerprint/app", "books");
    let link = root.join("target/latest");
    std::os::unix::fs::symlink("debug/deps", &link).unwrap();
    std::os::unix::fs::symlink("nowhere", root.join("target/broken")).unwrap();

    let target = project.branch("pr-1").folder.join("target");
    let count = |folder: &str| fs::read_dir(target.join(folder)).unwrap().count();
    assert_eq!((count("debug/deps"), count("debug/build")), (700, 700));
    assert_eq!(read(&target, "debug/build/699/out/a"), "deep");
    assert_eq!(read(&target, "debug/.fingerprint/app"), "books");
    let link = |name: &str| fs::read_link(target.join(name)).unwrap();
    assert_eq!(link("latest"), Path::new("debug/deps"));
    assert_eq!(link("broken"), Path::new("nowhere"));
}

/// Only on a disk that can copy without taking space, which every Mac has.
#[cfg(target_os = "macos")]
#[test]
fn a_new_folder_begins_with_what_the_project_has_built() {
    let project = Project::new();
    let root = project.root();
    write(root, ".gitignore", "target/\nnode_modules/\nlogs/\n");
    write(root, "web/index.js", "web");
    save(root, "Builds are ignored");
    for built in [
        "target/debug/app",
        "web/node_modules/lib/a.js",
        "new/node_modules/lib/a.js",
        "logs/today",
    ] {
        write(root, built, "built");
    }
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "api");
    for folder in [&branch.folder, &step.folder] {
        assert_eq!(read(folder, "target/debug/app"), "built");
        assert_eq!(read(folder, "web/node_modules/lib/a.js"), "built");
        assert!(
            !folder.join("logs").exists(),
            "that is nothing to build from"
        );
        assert!(
            !folder.join("new").exists(),
            "the branch has no such package"
        );
        assert_eq!(git(folder, &["status", "--porcelain"]), "");

        let time = |path: &str| fs::metadata(folder.join(path)).unwrap().modified().unwrap();
        assert!(time("target/debug/app") < time("web/index.js"));
    }
    write(&step.folder, "target/debug/app", "newer");
    assert_eq!(read(root, "target/debug/app"), "built");
    let aside = project.worktrees().join(".builds");
    assert_eq!(fs::read_dir(aside).unwrap().count(), 0);

    // An older commit that did not ignore them would have them committed.
    let old = git(root, &["rev-parse", "HEAD~1"]);
    let branch = project.try_branch("pr-2", &Base::Commit(old), &[]).unwrap();
    assert!(!branch.folder.join("target").exists());
}

/// A branch with an accepted step, which has built something and left an edit.
fn accepted(project: &Project) -> (BranchPlace, StepPlace) {
    write(project.root(), ".gitignore", ".env\ntarget/\n");
    write(project.root(), ".worktreeinclude", ".env\n");
    save(project.root(), "Ignore");
    write(project.root(), ".env", "the project's");
    let branch = project.branch("pr-1");
    let one = project.step(&branch, "one");
    write(&one.folder, "one.txt", "1");
    write(&one.folder, "target/app", "built");
    write(&one.folder, ".env", "changed");
    project.commit(&one.folder, "Work");
    project.accept(&branch, &one, "One");
    write(&one.folder, "later.txt", "an edit of the user's");
    (branch, one)
}

fn next(project: &Project, branch: &BranchPlace, before: &StepPlace) -> StepPlace {
    let next = project.repository.start_step(branch, "two", Some(before));
    block_on(next).unwrap()
}

#[test]
fn a_step_goes_on_in_the_folder_of_the_one_before_it() {
    let project = Project::new();
    let (branch, one) = accepted(&project);
    let meanwhile = project.step(&branch, "meanwhile");
    write(&meanwhile.folder, "shared.txt", "newer");
    project.commit(&meanwhile.folder, "Work");
    project.bring_in(&meanwhile.folder, &branch.git_branch);
    project.accept(&branch, &meanwhile, "Meanwhile");
    let time = |folder: &Path| fs::metadata(folder.join("one.txt")).unwrap().modified();
    let written = time(&one.folder).unwrap();

    for _again in 0..2 {
        let two = next(&project, &branch, &one);
        assert!(!one.folder.exists());
        assert_eq!(two.folder.file_name().unwrap(), "two");
        assert_eq!(
            git(&two.folder, &["branch", "--show-current"]),
            two.git_branch
        );
        assert_eq!(head(&two.folder), head(&branch.folder));
        assert_eq!(git(&two.folder, &["status", "--porcelain"]), "");
        assert_eq!(read(&two.folder, "shared.txt"), "newer");
        assert_eq!(read(&two.folder, "target/app"), "built");
        assert_eq!(read(&two.folder, ".env"), "the project's");
        // Or a build tool would do everything again.
        assert_eq!(time(&two.folder).unwrap(), written);
        block_on(project.repository.remove_step(&branch, &one)).unwrap();
    }
    let kept = "refs/intendo/kept/pr-1/one:later.txt";
    assert_eq!(
        git(project.root(), &["show", kept]),
        "an edit of the user's"
    );
    let two = next(&project, &branch, &one);
    write(&two.folder, "two.txt", "2");
    project.commit(&two.folder, "Work");
    project.accept(&branch, &two, "Two");
    for step in [&two, &meanwhile] {
        block_on(project.repository.remove_step(&branch, step)).unwrap();
    }
    assert_eq!(titles(&branch.folder, "HEAD")[..2], ["Two", "Meanwhile"]);
    assert_eq!(project.git_branches(), "intendo/pr-1\nmain");
}

#[test]
fn a_step_gets_a_folder_of_its_own_where_the_one_before_it_is_unusual() {
    let is_fresh = |project: &Project, branch: &BranchPlace, one: &StepPlace| {
        let two = next(project, branch, one);
        assert_eq!(
            git(&two.folder, &["branch", "--show-current"]),
            two.git_branch
        );
        assert_eq!(read(&two.folder, "one.txt"), "1");
        one.folder.exists() && !two.folder.join("target").exists()
    };
    let project = Project::new();
    let (branch, one) = accepted(&project);
    git(&one.folder, &["checkout", "--quiet", "-b", "elsewhere"]);
    assert!(is_fresh(&project, &branch, &one));

    let project = Project::new();
    let (branch, one) = accepted(&project);
    let folder = one.folder.to_str().unwrap();
    git(project.root(), &["worktree", "lock", folder]);
    assert!(is_fresh(&project, &branch, &one));
    let on = git(&one.folder, &["branch", "--show-current"]);
    assert_eq!(on, one.git_branch);

    let project = Project::new();
    let (branch, _) = accepted(&project);
    let unfinished = project.step(&branch, "unfinished");
    write(&unfinished.folder, "half.txt", "half");
    assert!(is_fresh(&project, &branch, &unfinished));
    assert_eq!(read(&unfinished.folder, "half.txt"), "half");
}
