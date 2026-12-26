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
    let merge =
        |onto: &str| block_on(project.repository.merge(&branch, "Merge it", Some(onto))).unwrap();
    let tried = joint(&project, &branch).onto;
    write(root, "mine.txt", "mine");
    save(root, "Mine");
    assert_eq!(merge(&tried), Merged::Moved);
    assert_eq!(titles(root, "main"), ["Mine", "First"]);

    assert!(matches!(
        merge(&joint(&project, &branch).onto),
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
