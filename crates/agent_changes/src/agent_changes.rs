//! What changed in a folder, as git tells it.

mod git_output;
#[cfg(test)]
mod tests;
mod tracker;

use std::io::Read as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use collections::HashMap;
use gpui::SharedString;
use util::command::{Stdio, new_command};

use git_output::{FileStats, non_empty_trimmed, parse_numstat, parse_status, path_from_bytes};

pub use tracker::ChangeTracker;

const UNTRACKED_READ_LIMIT: usize = 1024 * 1024;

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

/// The git branch that is checked out in `folder`. A single commit can be instead.
pub async fn checked_out(folder: &Path) -> Result<Option<SharedString>> {
    let branch = run_git(folder, ["branch", "--show-current"]).await?;
    Ok(non_empty_trimmed(&branch).map(SharedString::from))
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

fn count_untracked_file(path: &Path) -> FileStats {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return FileStats::default();
        }
        Err(error) => {
            log::warn!(
                "agent_changes: failed to stat untracked file {}: {error}",
                path.display()
            );
            return FileStats::default();
        }
    };
    if !metadata.is_file() {
        return FileStats::default();
    }

    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return FileStats::default();
        }
        Err(error) => {
            log::warn!(
                "agent_changes: failed to open untracked file {}: {error}",
                path.display()
            );
            return FileStats::default();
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
        return FileStats::default();
    }

    if buffer.contains(&0) {
        return FileStats {
            binary: true,
            ..FileStats::default()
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
