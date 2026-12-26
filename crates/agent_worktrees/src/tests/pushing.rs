use super::*;

/// The project with an `origin`, and where that is.
fn with_origin() -> (Project, PathBuf) {
    let project = Project::new();
    let origin = project.path("origin.git");
    let path = origin.to_str().unwrap();
    git(project.root(), &["clone", "--quiet", "--bare", ".", path]);
    git(project.root(), &["remote", "add", "origin", path]);
    (project, origin)
}

fn push(project: &Project, branch: &BranchPlace, from: &Base) -> Result<Pushed> {
    block_on(project.repository.push(branch, from))
}

#[test]
fn a_branch_is_pushed_as_one_of_its_own() {
    let (project, origin) = with_origin();
    let mut branch = project.branch_with("pr-1", "one.txt", "1");
    let pushed = push(&project, &branch, &Base::Project).unwrap();
    assert_eq!(pushed.commit, head(&branch.folder));
    assert_eq!(head_of(&origin, "intendo/pr-1"), pushed.commit);

    // The link is only printed the first time.
    let link = Some("https://example.com/pull/new/pr-1".to_owned());
    branch.pushed = Some(Pushed {
        link: link.clone(),
        ..pushed
    });
    project.do_step(&branch, "more", "two.txt", "2");
    let pushed = push(&project, &branch, &Base::Project).unwrap();
    assert_eq!(pushed.link, link);
    assert_eq!(head_of(&origin, "intendo/pr-1"), head(&branch.folder));
}

#[test]
fn a_git_branch_of_others_is_not_pushed_to() {
    let (project, origin) = with_origin();
    git(&origin, &["branch", "intendo/pr-1", "main"]);
    let before = head_of(&origin, "intendo/pr-1");
    let branch = project.branch_with("pr-1", "one.txt", "1");
    let pushed = push(&project, &branch, &Base::Project).unwrap();
    assert_eq!(head_of(&origin, "intendo/pr-1"), before);
    assert_eq!(head_of(&origin, "intendo/pr-1-2"), pushed.commit);
}

#[test]
fn a_pull_request_is_pushed_where_it_comes_from() {
    let (project, origin) = with_origin();
    let theirs = project.path("theirs");
    git(
        &origin,
        &["clone", "--quiet", ".", theirs.to_str().unwrap()],
    );
    git(&theirs, &["config", "user.name", "They"]);
    git(&theirs, &["config", "user.email", "they@example.com"]);
    write(&theirs, "theirs.txt", "theirs");
    save(&theirs, "Theirs");
    let feature = "HEAD:refs/heads/feature";
    git(
        &theirs,
        &[
            "push",
            "--quiet",
            "origin",
            feature,
            "HEAD:refs/pull/7/head",
        ],
    );
    write(&theirs, "fork.txt", "fork");
    save(&theirs, "Fork");
    git(
        &theirs,
        &["push", "--quiet", "origin", "HEAD:refs/pull/8/head"],
    );

    let start = |number| {
        let from = Base::PullRequest(number);
        let branch = project
            .try_branch(&format!("pr-{number}"), &from, &[])
            .unwrap();
        project.do_step(&branch, "work", "mine.txt", "mine");
        (branch, from)
    };
    let (branch, from) = start(7);
    let pushed = push(&project, &branch, &from).unwrap();
    assert_eq!(head_of(&origin, "feature"), pushed.commit);
    let (fork, from_fork) = start(8);
    let pushed = push(&project, &fork, &from_fork).unwrap();
    assert_eq!(head_of(&origin, "intendo/pr-8"), pushed.commit);

    // Others went on with it meanwhile: never over their work.
    git(&theirs, &["fetch", "--quiet"]);
    git(&theirs, &["checkout", "--quiet", "feature"]);
    write(&theirs, "more.txt", "more");
    save(&theirs, "More");
    git(&theirs, &["push", "--quiet", "origin", "feature"]);
    project.do_step(&branch, "again", "again.txt", "again");
    assert!(refusal(push(&project, &branch, &from)).contains("`origin` did not take it"));
    assert_eq!(head_of(&origin, "feature"), head(&theirs));
}

#[test]
fn the_users_hook_runs_before_a_push() {
    let (project, _origin) = with_origin();
    let branch = project.branch_with("pr-1", "one.txt", "1");
    let ran = hook(project.root(), "pre-push", false);
    assert!(refusal(push(&project, &branch, &Base::Project)).contains("the hook says no"));
    assert!(ran.exists());
}

#[test]
fn a_project_without_an_origin_can_not_push() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    assert!(refusal(push(&project, &branch, &Base::Project)).contains("no `origin`"));
}

fn head_of(origin: &Path, git_branch: &str) -> String {
    git(origin, &["rev-parse", git_branch])
}
