use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, TestAppContext};

use super::*;
use crate::tracker::{BASE_INTERVAL, next_interval};

async fn run_repo_git(directory: &Path, args: &[&str]) -> String {
    let mut command = new_command("git");
    command
        .current_dir(directory)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args);
    let output = command.output().await.unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

async fn init_committed_repo(path: &Path) -> PathBuf {
    run_repo_git(path, &["init"]).await;
    std::fs::write(path.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(path.join("del.txt"), "bye1\nbye2\n").unwrap();
    std::fs::write(path.join("old.txt"), "line1\nline2\nline3\n").unwrap();
    std::fs::write(path.join("bin.dat"), [0u8, 1, 2, 3]).unwrap();
    run_repo_git(path, &["add", "."]).await;
    run_repo_git(path, &["commit", "-m", "init"]).await;
    std::fs::canonicalize(path).unwrap()
}

fn find_file<'a>(summary: &'a ChangeSummary, name: &str) -> &'a ChangedFile {
    summary
        .files
        .iter()
        .find(|file| file.path == Path::new(name))
        .unwrap_or_else(|| panic!("missing {name:?} in {:?}", summary.files))
}

#[test]
fn backoff_doubles_on_slow_refreshes_and_resets_when_fast() {
    assert_eq!(
        next_interval(BASE_INTERVAL, Duration::from_millis(500)),
        Duration::from_secs(2)
    );
    let slow = Duration::from_millis(600);
    let i1 = next_interval(BASE_INTERVAL, slow);
    let i2 = next_interval(i1, slow);
    let i3 = next_interval(i2, slow);
    let i4 = next_interval(i3, slow);
    assert_eq!(i1, Duration::from_secs(4));
    assert_eq!(i2, Duration::from_secs(8));
    assert_eq!(i3, Duration::from_secs(15));
    assert_eq!(i4, Duration::from_secs(15));
    assert_eq!(
        next_interval(i4, Duration::from_millis(50)),
        Duration::from_secs(2)
    );
}

#[gpui::test]
async fn summarize_reports_non_repo_as_none(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let result = summarize(dir.path()).await.unwrap();
    assert_eq!(result, None);
}

#[gpui::test]
async fn summarize_covers_modified_staged_untracked_deleted_renamed_binary_and_odd_names(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let root = init_committed_repo(dir.path()).await;

    std::fs::write(root.join("a.txt"), "one\nTWO\nthree\nfour\n").unwrap();

    std::fs::write(root.join("staged.txt"), "s1\ns2\n").unwrap();
    run_repo_git(&root, &["add", "staged.txt"]).await;

    std::fs::write(root.join("both.txt"), "b1\nb2\n").unwrap();
    run_repo_git(&root, &["add", "both.txt"]).await;
    std::fs::write(root.join("both.txt"), "b1\nb2\nb3\n").unwrap();

    std::fs::write(root.join("untracked.txt"), "u1\nu2\nu3").unwrap();
    std::fs::write(root.join("empty.txt"), "").unwrap();
    std::fs::write(root.join("untracked_bin.dat"), [10u8, 0, 20]).unwrap();
    let large_bytes = "x\n".repeat(UNTRACKED_READ_LIMIT);
    std::fs::write(root.join("large.txt"), large_bytes).unwrap();

    std::fs::remove_file(root.join("del.txt")).unwrap();

    run_repo_git(&root, &["mv", "old.txt", "renamed.txt"]).await;

    std::fs::write(root.join("bin.dat"), [0u8, 1, 2, 99, 100]).unwrap();

    let odd_name = "dir with spaces/café\n日本語.txt";
    std::fs::create_dir_all(root.join("dir with spaces")).unwrap();
    std::fs::write(root.join(odd_name), "hi\n").unwrap();

    let summary = summarize(&root.join("dir with spaces"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(summary.root, root);
    assert_eq!(summary.branch.as_deref(), Some("main"));
    assert!(!summary.is_linked_worktree);

    let a = find_file(&summary, "a.txt");
    assert_eq!(a.kind, ChangeKind::Modified);
    assert_eq!((a.added, a.removed, a.binary), (2, 1, false));

    let staged = find_file(&summary, "staged.txt");
    assert_eq!(staged.kind, ChangeKind::Added);
    assert_eq!((staged.added, staged.removed, staged.binary), (2, 0, false));

    let both = find_file(&summary, "both.txt");
    assert_eq!(both.kind, ChangeKind::Added);
    assert_eq!((both.added, both.removed, both.binary), (3, 0, false));

    let untracked = find_file(&summary, "untracked.txt");
    assert_eq!(untracked.kind, ChangeKind::Untracked);
    assert_eq!(
        (untracked.added, untracked.removed, untracked.binary),
        (3, 0, false)
    );

    let empty = find_file(&summary, "empty.txt");
    assert_eq!(empty.kind, ChangeKind::Untracked);
    assert_eq!((empty.added, empty.removed, empty.binary), (0, 0, false));

    let untracked_bin = find_file(&summary, "untracked_bin.dat");
    assert_eq!(untracked_bin.kind, ChangeKind::Untracked);
    assert_eq!(
        (
            untracked_bin.added,
            untracked_bin.removed,
            untracked_bin.binary
        ),
        (0, 0, true)
    );

    let large = find_file(&summary, "large.txt");
    assert_eq!(large.kind, ChangeKind::Untracked);
    assert_eq!(large.added, (UNTRACKED_READ_LIMIT / 2) as u32);
    assert!(!large.binary);

    let del = find_file(&summary, "del.txt");
    assert_eq!(del.kind, ChangeKind::Deleted);
    assert_eq!((del.added, del.removed, del.binary), (0, 2, false));

    let renamed = find_file(&summary, "renamed.txt");
    assert_eq!(
        renamed.kind,
        ChangeKind::Renamed {
            from: PathBuf::from("old.txt")
        }
    );
    assert_eq!(
        (renamed.added, renamed.removed, renamed.binary),
        (0, 0, false)
    );

    let bin = find_file(&summary, "bin.dat");
    assert_eq!(bin.kind, ChangeKind::Modified);
    assert_eq!((bin.added, bin.removed, bin.binary), (0, 0, true));

    let odd = find_file(&summary, odd_name);
    assert_eq!(odd.kind, ChangeKind::Untracked);
    assert_eq!((odd.added, odd.removed, odd.binary), (1, 0, false));

    assert_eq!(
        summary.added(),
        2 + 2 + 3 + 3 + (UNTRACKED_READ_LIMIT / 2) as u32 + 1
    );
    assert_eq!(summary.removed(), 1 + 2);
}

#[gpui::test]
async fn summarize_handles_repo_with_no_commits(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    run_repo_git(&root, &["init"]).await;

    std::fs::write(root.join("staged.txt"), "one\ntwo\n").unwrap();
    run_repo_git(&root, &["add", "staged.txt"]).await;
    std::fs::write(root.join("staged.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(root.join("untracked.txt"), "u1\n").unwrap();

    let summary = summarize(&root).await.unwrap().unwrap();
    assert_eq!(summary.root, root);
    assert_eq!(summary.branch.as_deref(), Some("main"));
    assert!(!summary.is_linked_worktree);

    let staged = find_file(&summary, "staged.txt");
    assert_eq!(staged.kind, ChangeKind::Added);
    assert_eq!((staged.added, staged.removed, staged.binary), (3, 0, false));

    let untracked = find_file(&summary, "untracked.txt");
    assert_eq!(untracked.kind, ChangeKind::Untracked);
    assert_eq!(
        (untracked.added, untracked.removed, untracked.binary),
        (1, 0, false)
    );
}

#[gpui::test]
async fn summarize_handles_detached_head_and_linked_worktree(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let root = init_committed_repo(dir.path()).await;
    let short_head = run_repo_git(&root, &["rev-parse", "--short", "HEAD"])
        .await
        .trim()
        .to_owned();

    assert!(checked_out(&root).await.unwrap().is_some());
    run_repo_git(&root, &["checkout", "--detach", "HEAD"]).await;
    assert_eq!(checked_out(&root).await.unwrap(), None);
    let detached = summarize(&root).await.unwrap().unwrap();
    assert_eq!(detached.branch.as_deref(), Some(short_head.as_str()));
    assert!(!detached.is_linked_worktree);

    let wt_dir = tempfile::tempdir().unwrap();
    let wt_path = wt_dir.path().join("linked");
    run_repo_git(
        &root,
        &[
            "worktree",
            "add",
            "-b",
            "feature",
            wt_path.to_str().unwrap(),
        ],
    )
    .await;
    let wt_root = std::fs::canonicalize(&wt_path).unwrap();
    std::fs::write(wt_root.join("new.txt"), "wt\n").unwrap();

    let wt_summary = summarize(&wt_root).await.unwrap().unwrap();
    assert_eq!(wt_summary.root, wt_root);
    assert_eq!(wt_summary.branch.as_deref(), Some("feature"));
    assert!(wt_summary.is_linked_worktree);
    assert_eq!(
        find_file(&wt_summary, "new.txt").kind,
        ChangeKind::Untracked
    );
}

#[gpui::test]
async fn tracker_notifies_once_per_change_ref_counts_and_stops_after_untrack(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let root = init_committed_repo(dir.path()).await;

    let tracker = cx.new(ChangeTracker::new);
    let notifications = Rc::new(Cell::new(0usize));
    let notifications_clone = notifications.clone();
    let _subscription = cx.update(|cx| {
        cx.observe(&tracker, move |_, _| {
            notifications_clone.set(notifications_clone.get() + 1);
        })
    });

    tracker.update(cx, |tracker, cx| {
        tracker.track(root.clone(), cx);
        tracker.track(root.clone(), cx);
    });
    wait_for(cx, Duration::from_secs(5), "initial summary", |cx| {
        tracker.read_with(cx, |tracker, _| tracker.summary(&root).is_some())
    });
    assert_eq!(notifications.get(), 1);
    assert!(tracker.read_with(cx, |tracker, _| {
        tracker.summary(&root).unwrap().files.is_empty()
    }));

    // No change: polling should not emit a second notification.
    cx.executor().advance_clock(Duration::from_secs(3));
    std::thread::sleep(Duration::from_millis(150));
    cx.run_until_parked();
    assert_eq!(notifications.get(), 1);

    // Dropping one of two references must keep polling alive.
    tracker.update(cx, |tracker, cx| tracker.untrack(&root, cx));
    std::fs::write(root.join("changed.txt"), "hello\n").unwrap();
    cx.executor().advance_clock(Duration::from_secs(3));
    wait_for(cx, Duration::from_secs(5), "change notification", |_| {
        notifications.get() == 2
    });
    assert_eq!(
        tracker.read_with(cx, |tracker, _| tracker.summary(&root).unwrap().added()),
        1
    );

    // Dropping the last reference stops polling.
    tracker.update(cx, |tracker, cx| tracker.untrack(&root, cx));
    std::fs::write(root.join("after_untrack.txt"), "ignored\n").unwrap();
    cx.executor().advance_clock(Duration::from_secs(10));
    std::thread::sleep(Duration::from_millis(150));
    cx.run_until_parked();
    assert_eq!(notifications.get(), 2);
    assert!(tracker.read_with(cx, |tracker, _| tracker.summary(&root).is_none()));
}

fn wait_for(
    cx: &mut TestAppContext,
    timeout: Duration,
    what: &str,
    mut condition: impl FnMut(&mut TestAppContext) -> bool,
) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        cx.run_until_parked();
        if condition(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    panic!("timed out after {timeout:?} waiting for {what}");
}

#[test]
fn lines_changed_since_a_commit_are_counted_by_file() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let git = |args: &[&str]| -> Result<()> {
        let mut command = git_command(folder.path());
        command.args(["-c", "user.name=a", "-c", "user.email=a@example.com"]);
        command.args(args);
        let output = smol::block_on(command.output())?;
        anyhow::ensure!(output.status.success(), "git {args:?} failed");
        Ok(())
    };
    let file = folder.path().join("a.txt");
    git(&["init", "--quiet"])?;
    std::fs::write(&file, "one\ntwo\n")?;
    git(&["add", "a.txt"])?;
    git(&["commit", "--quiet", "-m", "first"])?;
    std::fs::write(&file, "one\nthree\nfour\n")?;
    git(&["commit", "--quiet", "-a", "-m", "second"])?;

    let files = smol::block_on(changed_since(folder.path().into(), "HEAD~1".into()))?;
    let expected = LinesChanged {
        path: "a.txt".into(),
        added: 2,
        removed: 1,
        binary: false,
    };
    assert_eq!(files, [expected]);
    Ok(())
}
