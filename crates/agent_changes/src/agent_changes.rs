use anyhow::{Context as _, Result, bail};
use collections::HashMap;
use gpui::{AppContext as _, Context, SharedString, Task};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use util::command::{Stdio, new_command};

const UNTRACKED_READ_LIMIT: usize = 1024 * 1024;
const BASE_INTERVAL: Duration = Duration::from_secs(2);
const SLOW_REFRESH_THRESHOLD: Duration = Duration::from_millis(500);
const MAX_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeSummary {
    pub root: PathBuf,
    pub branch: Option<SharedString>,
    pub is_linked_worktree: bool,
    pub files: Vec<ChangedFile>,
}

impl ChangeSummary {
    pub fn added(&self) -> u32 {
        self.files
            .iter()
            .fold(0u32, |total, file| total.saturating_add(file.added))
    }

    pub fn removed(&self) -> u32 {
        self.files
            .iter()
            .fold(0u32, |total, file| total.saturating_add(file.removed))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: PathBuf,
    pub kind: ChangeKind,
    pub added: u32,
    pub removed: u32,
    pub binary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed { from: PathBuf },
    Untracked,
    Conflicted,
}

pub async fn summarize(directory: &Path) -> Result<Option<ChangeSummary>> {
    let Some(repo) = resolve_repository(directory).await? else {
        return Ok(None);
    };

    let status_output = run_git(
        &repo.root,
        ["status", "--porcelain=v2", "--branch", "-z", "-uall"],
    )
    .await
    .with_context(|| format!("running git status in {}", repo.root.display()))?;
    let parsed = parse_status(&status_output);

    let branch = if parsed.detached {
        match run_git(&repo.root, ["rev-parse", "--short", "HEAD"]).await {
            Ok(stdout) => non_empty_trimmed(&stdout).map(SharedString::from),
            Err(error) => {
                log::warn!(
                    "agent_changes: failed to resolve detached HEAD in {}: {error:#}",
                    repo.root.display()
                );
                None
            }
        }
    } else {
        parsed.branch.map(SharedString::from)
    };

    let has_tracked_changes = parsed
        .files
        .iter()
        .any(|file| !matches!(file.kind, ChangeKind::Untracked));
    let numstats = if has_tracked_changes {
        let base_ref = if parsed.has_commits {
            "HEAD".to_owned()
        } else {
            empty_tree_oid(&repo.root).await?
        };
        let diff_output = run_git(
            &repo.root,
            ["diff", "--no-ext-diff", "--numstat", "-z", "-M", &base_ref],
        )
        .await
        .with_context(|| format!("running git diff in {}", repo.root.display()))?;
        parse_numstat(&diff_output)
    } else {
        HashMap::default()
    };

    let mut files = parsed.files;
    for file in &mut files {
        match file.kind {
            ChangeKind::Untracked => {
                let stats = count_untracked_file(&repo.root.join(&file.path));
                file.added = stats.added;
                file.removed = 0;
                file.binary = stats.binary;
            }
            _ => {
                if let Some(stats) = numstats.get(&file.path) {
                    file.added = stats.added;
                    file.removed = stats.removed;
                    file.binary = stats.binary;
                }
            }
        }
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));

    Ok(Some(ChangeSummary {
        root: repo.root,
        branch,
        is_linked_worktree: repo.is_linked_worktree,
        files,
    }))
}

/// How much of a file is different.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinesChanged {
    pub path: PathBuf,
    pub added: u32,
    pub removed: u32,
    pub binary: bool,
}

/// What is different in `folder` from what `commit` has, by path. Files that git
/// does not know yet are not among them.
pub async fn changed_since(folder: PathBuf, commit: String) -> Result<Vec<LinesChanged>> {
    let output = run_git(
        &folder,
        [
            "diff",
            "--no-ext-diff",
            "--numstat",
            "-z",
            "-M",
            &commit,
            "--",
        ],
    )
    .await
    .with_context(|| format!("running git diff in {}", folder.display()))?;
    let stats = parse_numstat(&output).into_iter();
    let mut files = stats
        .map(|(path, stats)| LinesChanged {
            path,
            added: stats.added,
            removed: stats.removed,
            binary: stats.binary,
        })
        .collect::<Vec<_>>();
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

struct RepoInfo {
    root: PathBuf,
    is_linked_worktree: bool,
}

async fn resolve_repository(directory: &Path) -> Result<Option<RepoInfo>> {
    let mut command = git_command(directory);
    command.args([
        "rev-parse",
        "--show-toplevel",
        "--git-dir",
        "--git-common-dir",
        "--is-inside-work-tree",
    ]);
    let output = command
        .output()
        .await
        .with_context(|| format!("running git rev-parse in {}", directory.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.to_ascii_lowercase().contains("not a git repository") {
            return Ok(None);
        }
        bail!(
            "git rev-parse failed in {}: {}",
            directory.display(),
            stderr.trim()
        );
    }

    let trimmed = output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout);
    let mut parts = trimmed.rsplitn(4, |byte| *byte == b'\n');
    let inside_work_tree = parts.next();
    let git_common_dir = parts.next();
    let git_dir = parts.next();
    let show_toplevel = parts.next();

    let (Some(inside_work_tree), Some(git_common_dir), Some(git_dir), Some(show_toplevel)) =
        (inside_work_tree, git_common_dir, git_dir, show_toplevel)
    else {
        bail!("unexpected git rev-parse output in {}", directory.display());
    };

    if inside_work_tree != b"true" {
        return Ok(None);
    }

    let root = path_from_bytes(show_toplevel);
    // rev-parse reports relative git dirs relative to `directory`, not the repo root.
    let git_dir_path = directory.join(path_from_bytes(git_dir));
    let git_common_dir_path = directory.join(path_from_bytes(git_common_dir));
    let is_linked_worktree = match (
        std::fs::canonicalize(&git_dir_path),
        std::fs::canonicalize(&git_common_dir_path),
    ) {
        (Ok(resolved_git_dir), Ok(resolved_common_dir)) => resolved_git_dir != resolved_common_dir,
        _ => git_dir_path != git_common_dir_path,
    };

    Ok(Some(RepoInfo {
        root,
        is_linked_worktree,
    }))
}

async fn empty_tree_oid(root: &Path) -> Result<String> {
    let stdout = run_git(root, ["hash-object", "-t", "tree", "/dev/null"])
        .await
        .with_context(|| format!("computing empty tree id in {}", root.display()))?;
    non_empty_trimmed(&stdout)
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("git hash-object returned empty output"))
}

fn git_command(directory: &Path) -> util::command::Command {
    let mut command = new_command("git");
    command
        .current_dir(directory)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .args([
            "--no-optional-locks",
            "--no-pager",
            "-c",
            "color.ui=never",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotepath=false",
            "-c",
            "core.pager=cat",
            "-c",
            "diff.external=",
            "-c",
            "diff.noprefix=false",
            "-c",
            "diff.mnemonicPrefix=false",
            "-c",
            "diff.renames=true",
            "-c",
            "gc.auto=0",
            "-c",
            "log.showSignature=false",
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "credential.helper=",
        ]);
    command
}

async fn run_git<const N: usize>(directory: &Path, args: [&str; N]) -> Result<Vec<u8>> {
    let mut command = git_command(directory);
    command.args(args);
    let output = command.output().await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "git {} failed ({}): {}",
            args.join(" "),
            output.status,
            stderr.trim()
        );
    }
    Ok(output.stdout)
}

fn non_empty_trimmed(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes)
        .ok()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt as _;
    PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

struct ParsedStatus {
    branch: Option<String>,
    detached: bool,
    has_commits: bool,
    files: Vec<ChangedFile>,
}

fn parse_status(output: &[u8]) -> ParsedStatus {
    let mut branch = None;
    let mut detached = false;
    let mut has_commits = true;
    let mut files = Vec::new();

    let mut records = output.split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        if record.is_empty() {
            continue;
        }
        if let Some(oid) = record.strip_prefix(b"# branch.oid ") {
            if oid == b"(initial)" {
                has_commits = false;
            }
        } else if let Some(head) = record.strip_prefix(b"# branch.head ") {
            if head == b"(detached)" {
                detached = true;
                branch = None;
            } else {
                detached = false;
                branch = Some(String::from_utf8_lossy(head).into_owned());
            }
        } else if let Some(rest) = record.strip_prefix(b"1 ") {
            if let (Some(xy), Some(path_bytes)) = (rest.get(0..2), field_after_spaces(rest, 7)) {
                let kind = status_kind(xy[0], xy[1]);
                files.push(ChangedFile {
                    path: path_from_bytes(path_bytes),
                    kind,
                    added: 0,
                    removed: 0,
                    binary: false,
                });
            }
        } else if let Some(rest) = record.strip_prefix(b"2 ") {
            // Porcelain v2 `-z` emits `2 <XY> ... <X><score> <path>\0<origPath>\0`.
            let orig_path = records.next().unwrap_or_default();
            if let (Some(xy), Some(score_field), Some(path_bytes)) = (
                rest.get(0..2),
                nth_space_field(rest, 7),
                field_after_spaces(rest, 8),
            ) {
                let kind = if score_field.starts_with(b"R") {
                    ChangeKind::Renamed {
                        from: path_from_bytes(orig_path),
                    }
                } else if score_field.starts_with(b"C") {
                    ChangeKind::Added
                } else {
                    status_kind(xy[0], xy[1])
                };
                files.push(ChangedFile {
                    path: path_from_bytes(path_bytes),
                    kind,
                    added: 0,
                    removed: 0,
                    binary: false,
                });
            }
        } else if let Some(rest) = record.strip_prefix(b"u ") {
            if let Some(path_bytes) = field_after_spaces(rest, 9) {
                files.push(ChangedFile {
                    path: path_from_bytes(path_bytes),
                    kind: ChangeKind::Conflicted,
                    added: 0,
                    removed: 0,
                    binary: false,
                });
            }
        } else if let Some(path_bytes) = record.strip_prefix(b"? ") {
            files.push(ChangedFile {
                path: path_from_bytes(path_bytes),
                kind: ChangeKind::Untracked,
                added: 0,
                removed: 0,
                binary: false,
            });
        }
    }

    ParsedStatus {
        branch,
        detached,
        has_commits,
        files,
    }
}

fn status_kind(index_status: u8, worktree_status: u8) -> ChangeKind {
    match (index_status, worktree_status) {
        (b'A', _) | (_, b'A') => ChangeKind::Added,
        (b'D', _) | (_, b'D') => ChangeKind::Deleted,
        _ => ChangeKind::Modified,
    }
}

fn field_after_spaces(bytes: &[u8], count: usize) -> Option<&[u8]> {
    let mut seen = 0;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b' ' {
            seen += 1;
            if seen == count {
                return Some(&bytes[index + 1..]);
            }
        }
    }
    None
}

fn nth_space_field(bytes: &[u8], target: usize) -> Option<&[u8]> {
    bytes.split(|byte| *byte == b' ').nth(target)
}

struct FileStats {
    added: u32,
    removed: u32,
    binary: bool,
}

fn parse_numstat(output: &[u8]) -> HashMap<PathBuf, FileStats> {
    let mut stats = HashMap::default();
    let mut records = output.split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        if record.is_empty() {
            continue;
        }
        let Some((added_bytes, rest)) = split_once_byte(record, b'\t') else {
            continue;
        };
        let Some((removed_bytes, path_bytes)) = split_once_byte(rest, b'\t') else {
            continue;
        };
        // With `-z`, rename entries leave the inline path empty and follow with `old\0new\0`.
        let actual_path_bytes = if path_bytes.is_empty() {
            let _old_path = records.next();
            let Some(new_path) = records.next() else {
                continue;
            };
            new_path
        } else {
            path_bytes
        };

        let binary = added_bytes == b"-" || removed_bytes == b"-";
        let added = if binary { 0 } else { parse_count(added_bytes) };
        let removed = if binary {
            0
        } else {
            parse_count(removed_bytes)
        };
        stats.insert(
            path_from_bytes(actual_path_bytes),
            FileStats {
                added,
                removed,
                binary,
            },
        );
    }
    stats
}

fn split_once_byte(bytes: &[u8], needle: u8) -> Option<(&[u8], &[u8])> {
    let index = bytes.iter().position(|byte| *byte == needle)?;
    Some((&bytes[..index], &bytes[index + 1..]))
}

fn parse_count(bytes: &[u8]) -> u32 {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0)
}

fn count_untracked_file(path: &Path) -> FileStats {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return FileStats {
                added: 0,
                removed: 0,
                binary: false,
            };
        }
        Err(error) => {
            log::warn!(
                "agent_changes: failed to stat untracked file {}: {error}",
                path.display()
            );
            return FileStats {
                added: 0,
                removed: 0,
                binary: false,
            };
        }
    };
    if !metadata.is_file() {
        return FileStats {
            added: 0,
            removed: 0,
            binary: false,
        };
    }

    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return FileStats {
                added: 0,
                removed: 0,
                binary: false,
            };
        }
        Err(error) => {
            log::warn!(
                "agent_changes: failed to open untracked file {}: {error}",
                path.display()
            );
            return FileStats {
                added: 0,
                removed: 0,
                binary: false,
            };
        }
    };

    let mut buffer = Vec::new();
    if let Err(error) = file
        .take(UNTRACKED_READ_LIMIT as u64)
        .read_to_end(&mut buffer)
    {
        log::warn!(
            "agent_changes: failed to read untracked file {}: {error}",
            path.display()
        );
        return FileStats {
            added: 0,
            removed: 0,
            binary: false,
        };
    }

    if buffer.contains(&0) {
        return FileStats {
            added: 0,
            removed: 0,
            binary: true,
        };
    }
    FileStats {
        added: count_text_lines(&buffer),
        removed: 0,
        binary: false,
    }
}

fn count_text_lines(bytes: &[u8]) -> u32 {
    if bytes.is_empty() {
        return 0;
    }
    let newlines = bytes.iter().filter(|byte| **byte == b'\n').count();
    let lines = if bytes.ends_with(b"\n") {
        newlines
    } else {
        newlines.saturating_add(1)
    };
    u32::try_from(lines).unwrap_or(u32::MAX)
}

fn next_interval(current: Duration, elapsed: Duration) -> Duration {
    if elapsed > SLOW_REFRESH_THRESHOLD {
        current.saturating_mul(2).min(MAX_INTERVAL)
    } else {
        BASE_INTERVAL
    }
}

struct TrackedFolder {
    ref_count: usize,
    // Guards against stale completions after an untrack + immediate re-track.
    generation: u64,
    summary: Option<ChangeSummary>,
    in_flight: bool,
    pending_refresh: bool,
    interval: Duration,
    error_logged: bool,
    _poll_task: Task<()>,
}

pub struct ChangeTracker {
    next_generation: u64,
    folders: HashMap<PathBuf, TrackedFolder>,
}

impl ChangeTracker {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self {
            next_generation: 0,
            folders: HashMap::default(),
        }
    }

    pub fn track(&mut self, directory: PathBuf, cx: &mut Context<Self>) {
        if let Some(folder) = self.folders.get_mut(&directory) {
            folder.ref_count += 1;
            return;
        }

        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1);

        let poll_directory = directory.clone();
        let poll_task = cx.spawn(async move |this, cx| {
            loop {
                let delay = this
                    .read_with(cx, |tracker, _| {
                        tracker
                            .folders
                            .get(&poll_directory)
                            .filter(|folder| folder.generation == generation)
                            .map(|folder| folder.interval)
                    })
                    .ok()
                    .flatten();
                let Some(delay) = delay else {
                    return;
                };
                cx.background_executor().timer(delay).await;
                let keep_going = this
                    .update(cx, |tracker, cx| {
                        let still_tracked = tracker
                            .folders
                            .get(&poll_directory)
                            .is_some_and(|folder| folder.generation == generation);
                        if !still_tracked {
                            return false;
                        }
                        tracker.start_refresh(&poll_directory, false, cx);
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    return;
                }
            }
        });

        self.folders.insert(
            directory.clone(),
            TrackedFolder {
                ref_count: 1,
                generation,
                summary: None,
                in_flight: false,
                pending_refresh: false,
                interval: BASE_INTERVAL,
                error_logged: false,
                _poll_task: poll_task,
            },
        );
        self.start_refresh(&directory, false, cx);
    }

    pub fn untrack(&mut self, directory: &Path, _cx: &mut Context<Self>) {
        let should_remove = match self.folders.get_mut(directory) {
            Some(folder) if folder.ref_count > 1 => {
                folder.ref_count -= 1;
                false
            }
            Some(_) => true,
            None => false,
        };
        if should_remove {
            self.folders.remove(directory);
        }
    }

    pub fn summary(&self, directory: &Path) -> Option<&ChangeSummary> {
        self.folders
            .get(directory)
            .and_then(|folder| folder.summary.as_ref())
    }

    pub fn refresh(&mut self, directory: &Path, cx: &mut Context<Self>) {
        self.start_refresh(directory, true, cx);
    }

    fn start_refresh(
        &mut self,
        directory: &Path,
        queue_if_in_flight: bool,
        cx: &mut Context<Self>,
    ) {
        let generation = match self.folders.get_mut(directory) {
            Some(folder) if folder.in_flight => {
                if queue_if_in_flight {
                    folder.pending_refresh = true;
                }
                return;
            }
            Some(folder) => {
                folder.in_flight = true;
                folder.pending_refresh = false;
                folder.generation
            }
            None => return,
        };

        let target = directory.to_path_buf();
        let target_for_work = target.clone();
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let result = cx
                .background_spawn(async move { summarize(&target_for_work).await })
                .await;
            let elapsed = started.elapsed();

            let update_result = this.update(cx, |tracker, cx| {
                let Some(folder) = tracker.folders.get_mut(&target) else {
                    return;
                };
                if folder.generation != generation {
                    return;
                }
                folder.in_flight = false;
                folder.interval = next_interval(folder.interval, elapsed);

                match result {
                    Ok(new_summary) => {
                        folder.error_logged = false;
                        if folder.summary != new_summary {
                            folder.summary = new_summary;
                            cx.notify();
                        }
                    }
                    Err(error) => {
                        if !folder.error_logged {
                            folder.error_logged = true;
                            log::error!(
                                "agent_changes: failed to summarize {}: {error:#}",
                                target.display()
                            );
                        }
                    }
                }

                if folder.pending_refresh {
                    tracker.start_refresh(&target, false, cx);
                }
            });
            if update_result.is_err() {
                log::debug!("agent_changes: tracker dropped before refresh finished");
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::cell::Cell;
    use std::rc::Rc;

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

        run_repo_git(&root, &["checkout", "--detach", "HEAD"]).await;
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
}
