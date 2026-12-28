//! Merging a branch where it came from, by the user's own rules: their hooks run
//! and their signature is on it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use agent_hub_client::BranchPlace;
use anyhow::{Context as _, Result, bail};
use util::ResultExt as _;

use crate::git::{Git, Joined, complaint, listed, reference};
use crate::remove::remove_folder;
use crate::start::names_like;
use crate::{MergeCommit, Merged};

/// How long a merge of the same branch that is under way may still take.
const UNFINISHED_LIMIT: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(200);

/// What a merge has to do, found out without changing anything.
pub enum Planned {
    NothingLeft,
    /// These files have changes of both sides in the same lines.
    Conflict(Vec<PathBuf>),
    Join {
        /// The last commit of what it is merged into.
        into: String,
        /// The last commit of the branch.
        work: String,
        /// The files that both together result in.
        tree: String,
    },
}

/// Fails if git would refuse the merge.
pub async fn planned(git: &Git<'_>, branch: &BranchPlace) -> Result<Planned> {
    let Some(work) = git.find_tip(&branch.git_branch).await? else {
        // Both only go once the branch is merged, so this is a second time.
        if !branch.folder.exists() {
            return Ok(Planned::NothingLeft);
        }
        bail!("there is no git branch `{}` any more", branch.git_branch);
    };
    let unfinished_in = wait_for_the_same_merge(git, branch, &work).await?;
    let into = git.tip(&branch.into).await?;
    if git.is_in(&work, &into).await? {
        return Ok(Planned::NothingLeft);
    }
    if let Some(folder) = unfinished_in {
        bail!(
            "the merge of `{}` is still not finished in {}: finish or abort it first",
            branch.git_branch,
            folder.display()
        );
    }
    let tree = match git.join(&into, &work).await? {
        Joined::Tree(tree) => tree,
        Joined::Conflict(files) => return Ok(Planned::Conflict(files)),
    };
    if let Some(folder) = checked_out_in(git, branch).await? {
        ensure_not_in_the_way(&folder, &into, &tree).await?;
    }
    Ok(Planned::Join { into, work, tree })
}

pub async fn merge(
    root: &Path,
    branch: &BranchPlace,
    message: &str,
    checked: Option<(&str, &str)>,
) -> Result<Merged> {
    let git = Git::with_our_rules(root);
    let (into, work) = match planned(&git, branch).await? {
        Planned::NothingLeft => return Ok(Merged::Done(None)),
        Planned::Conflict(files) => return Ok(Merged::Conflict(files)),
        Planned::Join { into, work, .. } => (into, work),
    };
    if checked.is_some_and(|tried| tried != (into.as_str(), work.as_str())) {
        return Ok(Merged::Moved);
    }
    match checked_out_in(&git, branch).await? {
        Some(folder) => {
            let there = Git::with_our_rules(&folder);
            if there.run(["symbolic-ref", "HEAD"]).await? != reference(&branch.into)
                || there.head().await? != into
            {
                return Ok(Merged::Moved);
            }
            merge_in(&folder, &work, message).await?;
            merged_in(&git, &branch.into, &into, &work).await
        }
        None => merge_aside(&git, branch, &into, &work, message).await,
    }
}

async fn merged_in(git: &Git<'_>, destination: &str, before: &str, work: &str) -> Result<Merged> {
    // A hook or another writer may already have added a commit above the merge.
    if let Some(tip) = git.find_tip(destination).await? {
        let merges = git
            .run([
                "rev-list",
                "--first-parent",
                "--merges",
                "--no-commit-header",
                "--format=%H %T %P",
                &format!("{before}..{tip}"),
                "--",
            ])
            .await?;
        for line in merges.lines() {
            let mut fields = line.split_whitespace();
            let commit = fields.next().context("reading the merge commit")?;
            let tree = fields.next().context("reading the merged files")?;
            if fields.eq([before, work]) {
                return Ok(Merged::Done(Some(MergeCommit {
                    commit: commit.to_owned(),
                    tree: tree.to_owned(),
                })));
            }
        }
        if git.is_in(work, &tip).await? {
            return Ok(Merged::Done(None));
        }
    }
    bail!("Git made the merge, but `{destination}` does not have it any more")
}

/// The folder that has what the branch is merged into.
async fn checked_out_in(git: &Git<'_>, branch: &BranchPlace) -> Result<Option<PathBuf>> {
    let mut worktrees = git.worktrees().await?.into_iter();
    let found = worktrees.find(|worktree| worktree.git_branch.as_ref() == Some(&branch.into));
    Ok(found.map(|worktree| worktree.folder))
}

/// Waits while this very merge is under way: the git of a program that has died
/// goes on, for as long as the user's hooks take. Says where if it is not over.
async fn wait_for_the_same_merge(
    git: &Git<'_>,
    branch: &BranchPlace,
    work: &str,
) -> Result<Option<PathBuf>> {
    let Some(folder) = checked_out_in(git, branch).await? else {
        return Ok(None);
    };
    let there = Git::with_users_rules(&folder);
    let deadline = Instant::now() + UNFINISHED_LIMIT;
    while is_under_way(&there, branch, work).await? {
        if Instant::now() >= deadline {
            return Ok(Some(folder));
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "the standalone hub has no GPUI executor"
        )]
        smol::Timer::after(LOOK_AGAIN).await;
    }
    Ok(None)
}

/// Git writes `MERGE_HEAD` only after the first of its hooks. Until then, all that
/// shows is that exactly what this merge results in is staged.
async fn is_under_way(there: &Git<'_>, branch: &BranchPlace, work: &str) -> Result<bool> {
    if there.commit_of("MERGE_HEAD").await?.as_deref() == Some(work) {
        return Ok(true);
    }
    let into = there.tip(&branch.into).await?;
    if there.is_in(work, &into).await? {
        return Ok(false);
    }
    let Joined::Tree(tree) = there.join(&into, work).await? else {
        return Ok(false);
    };
    let is_staged = async |tree: &str| {
        let same = ["diff-index", "--cached", "--quiet", tree];
        there.is_so(same).await
    };
    Ok(!is_staged(&into).await? && is_staged(&tree).await?)
}

async fn merge_in(folder: &Path, work: &str, message: &str) -> Result<()> {
    let git = Git::with_users_rules(folder);
    let output = git
        .output([
            "merge",
            "--quiet",
            "--no-ff",
            "--no-edit",
            "--no-autostash",
            "-m",
            message,
            work,
        ])
        .await?;
    if !output.status.success() {
        // A hook or the signature said no after everything was joined.
        if git.is_merging().await? {
            git.run(["merge", "--abort"]).await?;
        }
        bail!("git did not merge it: {}", complaint(&output));
    }
    Ok(())
}

/// Merges in a folder that is only there for this, as hooks need one. It is not on
/// the git branch, so the user can check that out whatever happens here.
async fn merge_aside(
    git: &Git<'_>,
    branch: &BranchPlace,
    into: &str,
    work: &str,
    message: &str,
) -> Result<Merged> {
    let beside = branch
        .folder
        .parent()
        .context("the folder of the branch has nothing around it")?;
    let folder = names_like("merge")
        .map(|name| beside.join(format!(".{name}")))
        .find(|folder| !folder.exists())
        .context("there is no free name for a folder to merge in")?;
    let arguments = ["worktree", "add", "--quiet", "--detach"].map(AsRef::as_ref);
    git.run(
        arguments
            .into_iter()
            .chain([folder.as_os_str(), into.as_ref()]),
    )
    .await?;
    let merged = async {
        merge_in(&folder, work, message).await?;
        let commit = Git::with_our_rules(&folder).head().await?;
        if checked_out_in(git, branch).await?.is_some() {
            return Ok(Merged::Moved);
        }
        // Hooks can take long enough for somebody else to advance the destination.
        let updated = git
            .run(["update-ref", &reference(&branch.into), &commit, into])
            .await;
        if updated.is_err() && git.tip(&branch.into).await? != into {
            return Ok(Merged::Moved);
        }
        updated?;
        merged_in(git, &branch.into, into, work).await
    }
    .await;
    // Hooks may leave files there. That is no reason to call it not merged.
    remove_folder(git, &folder).await.log_err();
    merged
}

async fn ensure_not_in_the_way(folder: &Path, into: &str, tree: &str) -> Result<()> {
    let git = Git::with_users_rules(folder);
    if git.is_merging().await? {
        bail!(
            "another merge is not finished in {}: finish or abort it first",
            folder.display()
        );
    }
    let between = |filter: &str| {
        let diff = ["diff", "--name-only", "--no-renames", "-z"].map(str::to_owned);
        diff.into_iter().chain([
            format!("--diff-filter={filter}"),
            into.to_owned(),
            tree.to_owned(),
        ])
    };
    let changed = git.files(between("ad")).await?;
    let added = git.files(between("A")).await?;
    let removed = git.files(between("D")).await?;
    let is_only_renamed = |file: &Path| {
        let name = file.to_string_lossy().to_lowercase();
        removed
            .iter()
            .any(|removed| removed.to_string_lossy().to_lowercase() == name)
    };
    // Git merges nothing while something is staged. A new file would also replace
    // one that git ignores, without a word.
    let mut in_the_way = git
        .files(["diff", "--cached", "--name-only", "--no-renames", "-z"])
        .await?;
    let edited = git.files(["diff", "--name-only", "-z"]).await?;
    in_the_way.extend(
        edited
            .into_iter()
            .filter(|file| changed.contains(file) || removed.contains(file)),
    );
    in_the_way.extend(added.into_iter().filter(|file| {
        let is_there = folder.join(file).symlink_metadata().is_ok();
        is_there && !is_only_renamed(file)
    }));
    in_the_way.sort();
    in_the_way.dedup();
    if !in_the_way.is_empty() {
        bail!(refusal(folder, &in_the_way));
    }
    Ok(())
}

fn refusal(folder: &Path, files: &[PathBuf]) -> String {
    format!(
        "nothing was merged, as these files in {} are not committed: {}. Commit them or put them \
         away first",
        folder.display(),
        listed(files)
    )
}
