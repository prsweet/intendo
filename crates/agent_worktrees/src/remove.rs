//! Removing folders and git branches, without losing work.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use agent_hub_client::BranchPlace;
use anyhow::{Context as _, Result, bail};

use crate::git::{Git, Joined, reference};
use crate::{Abandoned, StepPlace, copies, start, trial, work};

/// Where a removed folder waits until it is deleted, which can take long: builds have
/// many files. Among the folders of the branches. None of those begins with a dot.
const REMOVED: &str = ".removed";

/// A process can still report its folder after move_aside. The parent of
/// .removed is configurable, and an unrelated project can itself be called .removed.
pub fn is_being_removed(directory: &Path) -> bool {
    directory.ancestors().any(|folder| {
        if !folder
            .parent()
            .is_some_and(|parent| parent.ends_with(REMOVED))
        {
            return false;
        }
        let Some(name) = folder.file_name().and_then(|name| name.to_str()) else {
            return false;
        };
        name.split_once('-').is_some_and(|(process, number)| {
            process.parse::<u32>().is_ok() && number.parse::<u64>().is_ok()
        })
    })
}

pub async fn remove_step(root: &Path, branch: &BranchPlace, step: &StepPlace) -> Result<()> {
    let git = Git::with_our_rules(root);
    keep_aside(&git, &step.folder, &step.git_branch).await?;
    let went_elsewhere = clear_folder(&git, &step.folder, &step.git_branch).await?;
    remove_git_branch(&git, &step.git_branch, &branch.git_branch).await?;
    for git_branch in [Some(step.git_branch.clone()), went_elsewhere]
        .into_iter()
        .flatten()
    {
        set_aside(&git, &step.folder, &git_branch).await?;
    }
    Ok(())
}

/// Takes the commits of a step that are nowhere else out of the git branches, so
/// that none is left behind. Nothing to do if the git branch is gone already.
async fn set_aside(git: &Git<'_>, folder: &Path, git_branch: &str) -> Result<()> {
    let Some(tip) = git.find_tip(git_branch).await? else {
        return Ok(());
    };
    keep(git, folder, &tip).await?;
    git.run(["branch", "--quiet", "-D", git_branch]).await?;
    Ok(())
}

/// Keeps `commit` under a ref that is no git branch, named after the folders of
/// the branch and the step.
async fn keep(git: &Git<'_>, folder: &Path, commit: &str) -> Result<()> {
    let name = |folder: Option<&Path>| {
        folder
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .context("the folder of the step has no name")
    };
    let wanted = format!(
        "refs/intendo/kept/{}/{}",
        name(folder.parent())?,
        name(Some(folder))?
    );
    let mut reference = wanted.clone();
    // What is there from an earlier step of the same name stays.
    let mut number = 2;
    while git.commit_of(&reference).await?.is_some() {
        reference = format!("{wanted}-{number}");
        number += 1;
    }
    git.run(["update-ref", &reference, commit]).await?;
    Ok(())
}

pub async fn remove_branch(root: &Path, branch: &BranchPlace) -> Result<()> {
    let git = Git::with_our_rules(root);
    trial::end(root, branch).await?;
    copies::remove_all(root, branch).await?;
    clear_folder(&git, &branch.folder, &branch.git_branch).await?;
    // Nobody added anything to a pull request that was only read.
    let is_as_it_started = match git.find_tip(&branch.git_branch).await? {
        Some(tip) => git.is_in(&tip, &branch.started_from).await?,
        None => false,
    };
    if is_as_it_started {
        delete_git_branch(&git, &branch.git_branch).await?;
    } else {
        remove_git_branch(&git, &branch.git_branch, &branch.into).await?;
    }
    start::forget_owner(&git, &branch.git_branch).await?;
    remove_if_empty(branch.folder.parent()).await
}

pub async fn remove_if_empty(folder: Option<&Path>) -> Result<()> {
    if let Some(folder) = folder
        && let Ok(mut inside) = std::fs::read_dir(folder)
        && inside.next().is_none()
    {
        smol::fs::remove_dir(folder)
            .await
            .with_context(|| format!("removing {}", folder.display()))?;
    }
    Ok(())
}

/// What is in the folder of an accepted step and not committed is no part of its
/// work, yet may be an edit of the user's. It is kept like other commits that are
/// nowhere else.
pub async fn keep_aside(git: &Git<'_>, folder: &Path, git_branch: &str) -> Result<()> {
    let key = work::accepted_key(git_branch);
    if !folder.exists() || !git.is_so(["config", "--get", &key]).await? {
        return Ok(());
    }
    let in_step = Git::with_our_rules(folder);
    if in_step.unsaved().await?.is_empty() {
        return Ok(());
    }
    in_step.stage_work().await?;
    let tree = in_step.run(["write-tree"]).await?;
    let head = in_step.head().await?;
    let message = "Left in the folder of a finished step";
    let left = git.commit_tree(tree.trim(), &[&head], message).await?;
    keep(git, folder, &left).await?;
    // It is all kept, so the folder can be left as committed.
    work::discard_uncommitted(folder).await
}

pub async fn remove_abandoned(root: &Path, worktrees: &Path, abandoned: &Abandoned) -> Result<()> {
    let git = Git::with_our_rules(root);
    match abandoned {
        Abandoned::Branch(owner) => {
            let worktrees = start::ready_for_folders(worktrees).await?;
            if let Some(branch) = start::owned_branch(&git, &worktrees, owner).await?
                && remove_if_saved(root, &branch.folder).await?
            {
                start::forget_owner(&git, &branch.git_branch).await?;
                remove_if_empty(branch.folder.parent()).await?;
            }
        }
        Abandoned::Steps { branch, saved } => {
            let around = branch
                .folder
                .parent()
                .context("the branch has no parent folder")?;
            for tree in git.worktrees().await?.iter().skip(1) {
                let folder = &tree.folder;
                if folder.parent() != Some(around)
                    || folder == &branch.folder
                    || saved.contains(folder)
                {
                    continue;
                }
                if let Some(name) = &tree.git_branch {
                    if !name.starts_with(&format!("{}-", branch.git_branch))
                        || git
                            .setting(&format!("branch.{name}.intendoStep"))
                            .await?
                            .is_none()
                    {
                        continue;
                    }
                } else if !copies::is_copy(folder) {
                    continue;
                }
                remove_if_saved(root, folder).await?;
            }
        }
        Abandoned::TryOut { folder_name, step } => {
            let worktrees = start::ready_for_folders(worktrees).await?;
            let folder = worktrees.join(folder_name).join(copies::name_of(step));
            remove_if_saved(root, &folder).await?;
            remove_if_empty(folder.parent()).await?;
        }
    }
    Ok(())
}

pub async fn remove_if_saved(root: &Path, folder: &Path) -> Result<bool> {
    let git = Git::with_our_rules(root);
    let worktrees = git.worktrees().await?;
    // The first one is the project itself, which is never ours to remove.
    let Some(worktree) = worktrees
        .iter()
        .skip(1)
        .find(|worktree| worktree.folder == folder)
    else {
        return Ok(false);
    };
    if copies::is_copy(folder) {
        copies::remove(root, folder).await?;
        return Ok(true);
    }
    if !folder.exists() || !Git::with_our_rules(folder).unsaved().await?.is_empty() {
        return Ok(false);
    }
    // What is committed without a git branch would be lost with the folder.
    let Some(git_branch) = &worktree.git_branch else {
        return Ok(false);
    };
    remove_folder(&git, folder).await?;
    let project = git.head().await?;
    if let Some(tip) = git.find_tip(git_branch).await?
        && git.is_in(&tip, &project).await?
    {
        git.run(["branch", "--quiet", "-D", git_branch]).await?;
    }
    // Only a step has this.
    if git
        .setting(&format!("branch.{git_branch}.intendoStep"))
        .await?
        .is_some()
    {
        set_aside(&git, folder, git_branch).await?;
    }
    Ok(true)
}

/// Commits what is left in the folder of a git branch, then removes the folder.
/// Returns the git branch that was made if the agent had left its own.
async fn clear_folder(git: &Git<'_>, folder: &Path, git_branch: &str) -> Result<Option<String>> {
    if folder.exists() {
        work::commit(folder, "Unfinished work").await?;
        let made = keep_head(git, folder, git_branch).await?;
        remove_folder(git, folder).await?;
        return Ok(made);
    }
    forget_folder(git, folder).await?;
    Ok(None)
}

/// An agent can leave the git branch that its folder was made for. What it did
/// then has to be in one all the same.
async fn keep_head(git: &Git<'_>, folder: &Path, git_branch: &str) -> Result<Option<String>> {
    let head = Git::with_our_rules(folder).head().await?;
    if let Some(tip) = git.find_tip(git_branch).await? {
        if git.is_in(&head, &tip).await? {
            return Ok(None);
        }
        if !git.is_in(&tip, &head).await? {
            let holding = ["for-each-ref", "--contains", &head, "refs/heads"];
            if git.run(holding).await?.is_empty() {
                // It is not there yet, or it would hold this commit.
                let made = format!("{git_branch}-{head}");
                git.run(["branch", &made, &head]).await?;
                return Ok(Some(made));
            }
            return Ok(None);
        }
    }
    git.run(["update-ref", &reference(git_branch), &head])
        .await?;
    Ok(None)
}

/// Removes a worktree. Fails if anything in it is not committed.
pub async fn remove_folder(git: &Git<'_>, folder: &Path) -> Result<()> {
    Git::with_our_rules(folder).ensure_saved().await?;
    ensure_no_commits_are_only_in(folder).await?;
    throw_away(git, folder).await
}

/// Removes a worktree with everything in it, if it is there.
pub async fn throw_away(git: &Git<'_>, folder: &Path) -> Result<()> {
    let aside = match folder.exists() {
        true => move_aside(folder).await,
        false => None,
    };
    if let Err(error) = forget_folder(git, folder).await {
        // The user may have told git to keep it.
        if let Some(aside) = aside {
            smol::fs::rename(aside, folder).await?;
        }
        return Err(error);
    }
    match aside {
        Some(aside) => delete_later(aside),
        // Nothing to do if git has removed it.
        None if folder.exists() => smol::fs::remove_dir_all(folder)
            .await
            .with_context(|| format!("removing {}", folder.display()))?,
        None => {}
    }
    Ok(())
}

/// Out of the way of whatever is made under this name next.
async fn move_aside(folder: &Path) -> Option<PathBuf> {
    static MOVED: AtomicU64 = AtomicU64::new(0);
    let removed = folder.parent()?.with_file_name(REMOVED);
    let number = MOVED.fetch_add(1, Ordering::Relaxed);
    let aside = removed.join(format!("{}{number}", ours()));
    let moved = async {
        smol::fs::create_dir_all(&removed).await?;
        smol::fs::rename(folder, &aside).await
    };
    moved
        .await
        .inspect_err(|error| log::info!("{} is not moved aside: {error}", folder.display()))
        .ok()?;
    Some(aside)
}

/// How the names of the folders begin that this hub has removed.
fn ours() -> String {
    format!("{}-", std::process::id())
}

fn delete_later(aside: PathBuf) {
    /// One after the other, as everybody else needs the disk too.
    static DELETING: Mutex<()> = Mutex::new(());
    smol::unblock(move || {
        let _turn = DELETING.lock();
        let deleted = std::fs::remove_dir_all(&aside);
        if let Err(error) = deleted
            && error.kind() != ErrorKind::NotFound
        {
            log::warn!("deleting {}: {error}", aside.display());
        }
        // The last one closes the door behind it.
        if let Some(removed) = aside.parent()
            && let Err(error) = std::fs::remove_dir(removed)
        {
            log::debug!("{} is still needed: {error}", removed.display());
        }
    })
    .detach();
}

/// What a hub that was stopped had not deleted yet.
pub fn delete_leftovers(worktrees: &Path) {
    let Ok(left) = std::fs::read_dir(worktrees.join(REMOVED)) else {
        return;
    };
    let ours = ours();
    for folder in left.flatten() {
        if !folder.file_name().to_string_lossy().starts_with(&ours) {
            delete_later(folder.path());
        }
    }
}

/// Takes a worktree off git's list.
async fn forget_folder(git: &Git<'_>, folder: &Path) -> Result<()> {
    let worktrees = git.worktrees().await?;
    if !worktrees.iter().any(|worktree| worktree.folder == folder) {
        return Ok(());
    }
    // What is not committed was looked at. All that git may still find is what is
    // never source.
    let arguments = ["worktree", "remove", "--force"].map(AsRef::as_ref);
    git.run(arguments.into_iter().chain([folder.as_os_str()]))
        .await?;
    Ok(())
}

/// Looks into the other repositories in a folder, such as submodules, which go with it.
async fn ensure_no_commits_are_only_in(folder: &Path) -> Result<()> {
    let mut found = Git::with_our_rules(folder).repositories_inside().await?;
    while let Some(folder) = found.pop() {
        let git = Git::with_our_rules(&folder);
        let only_here = git
            .run([
                "rev-list",
                "--max-count=1",
                "HEAD",
                "--branches",
                "--not",
                "--remotes",
                "--tags",
            ])
            .await?;
        if !only_here.is_empty() {
            bail!(
                "{} is a repository of its own with commits that are nowhere else: push them first",
                folder.display()
            );
        }
        found.extend(git.repositories_inside().await?);
    }
    Ok(())
}

/// Removes a git branch if everything in it is in `other` too.
async fn remove_git_branch(git: &Git<'_>, git_branch: &str, other: &str) -> Result<()> {
    let (Some(work), Some(other)) = (git.find_tip(git_branch).await?, git.find_tip(other).await?)
    else {
        return Ok(());
    };
    let has_everything = git.is_in(&work, &other).await?
        || match git.join(&other, &work).await? {
            Joined::Tree(tree) => tree == git.tree(&other).await?,
            Joined::Conflict(_) => false,
        };
    if has_everything {
        delete_git_branch(git, git_branch).await?;
    }
    Ok(())
}

async fn delete_git_branch(git: &Git<'_>, git_branch: &str) -> Result<()> {
    // Git would compare it with something else before it deletes it gently.
    git.run(["branch", "--quiet", "-D", git_branch]).await?;
    Ok(())
}
