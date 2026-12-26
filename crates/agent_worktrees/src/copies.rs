//! Copies of work, or of the project itself, for somebody who tries them out. Whatever
//! they do there is thrown away.

use std::path::{Path, PathBuf};

use agent_hub_client::BranchPlace;
use anyhow::{Context as _, Result, ensure};

use crate::git::Git;
use crate::remove::{remove_if_empty, throw_away};
use crate::start::{ASIDE, CheckOut, make_folder, ready_for_folders};
use crate::{WorkCopy, include};

/// No folder of a step ends like this, as those have no underscore in their names.
const ENDING: &str = "_copy";

/// `id`: of small letters, digits, dashes and underscores.
pub fn name_of(id: &str) -> String {
    format!("{id}{ENDING}")
}

pub fn is_copy(folder: &Path) -> bool {
    let name = folder.file_name().and_then(|name| name.to_str());
    name.is_some_and(|name| name.ends_with(ENDING))
}

pub async fn copy(root: &Path, branch: &BranchPlace, id: &str, work: &Path) -> Result<WorkCopy> {
    let git = Git::with_our_rules(root);
    let around = branch
        .folder
        .parent()
        .context("the folder of the branch has nothing around it")?;
    let folder = around.join(name_of(id));
    // Only what is committed counts.
    let commit = Git::with_our_rules(work).head().await?;
    let base = match work == branch.folder {
        true => branch.started_from.clone(),
        false => git.tip(&branch.git_branch).await?,
    };
    let started_from = git
        .shared(&base, &commit)
        .await?
        .context("the work has nothing in common with its branch")?;

    let worktrees = git.worktrees().await?;
    if folder.exists() && worktrees.iter().any(|worktree| worktree.folder == folder) {
        renew(&folder, &commit).await?;
    } else {
        let builds = format!("{}-{id}", branch.git_branch.replace('/', "-"));
        make(root, work, &builds, &folder, &commit).await?;
    }
    Ok(WorkCopy {
        folder,
        commit,
        started_from,
    })
}

pub async fn copy_project(root: &Path, worktrees: &Path, name: &str, id: &str) -> Result<WorkCopy> {
    let folder = ready_for_folders(worktrees).await?.join(name);
    let folder = folder.join(name_of(id));
    let git = Git::with_our_rules(root);
    let commit = git.head().await?;
    make(root, root, name, &folder, &commit).await?;
    let unsaved = git.unsaved().await?;
    let (from, to) = (root.to_path_buf(), folder.clone());
    smol::unblock(move || bring_unsaved(&from, &to, &unsaved)).await?;
    Ok(WorkCopy {
        folder,
        started_from: commit.clone(),
        commit,
    })
}

/// Anew, whatever an earlier hub left there. `builds`: what a copy of those is called
/// while it waits for the folder.
async fn make(root: &Path, work: &Path, builds: &str, folder: &Path, commit: &str) -> Result<()> {
    throw_away(&Git::with_our_rules(root), folder).await?;
    let around = folder.parent().context("a copy has nothing around it")?;
    let aside = around.with_file_name(ASIDE).join(builds);
    make_folder(root, work, aside, folder, CheckOut::Commit(commit)).await?;
    include::copy(root, folder).await
}

/// Makes `files`, which are not committed as they are in the project, the same in its
/// copy. They stay uncommitted there.
fn bring_unsaved(root: &Path, folder: &Path, files: &[PathBuf]) -> Result<()> {
    let is_file = |path: &Path| path.symlink_metadata().is_ok_and(|it| !it.is_dir());
    // What is gone first, as something else can have its name now. A folder among them is
    // a repository of its own, which no folder of ours has.
    let (here, gone) = files
        .iter()
        .map(|file| (root.join(file), folder.join(file)))
        .partition::<Vec<_>, _>(|(from, _)| is_file(from));
    for (_, to) in gone.iter().filter(|(_, to)| is_file(to)) {
        std::fs::remove_file(to).with_context(|| format!("removing {}", to.display()))?;
    }
    for (from, to) in &here {
        if to.is_dir() && !to.is_symlink() {
            std::fs::remove_dir_all(to)?;
        }
        include::copy_file(from, to).with_context(|| format!("copying {}", from.display()))?;
    }
    Ok(())
}

/// In place, as an agent is in there. What git ignores stays, such as what was built.
async fn renew(folder: &Path, commit: &str) -> Result<()> {
    let git = Git::with_our_rules(folder);
    // Ends a merge that was left in the middle, which git would not leave.
    git.run(["reset", "--quiet", "--hard"]).await?;
    git.run(["checkout", "--quiet", "--force", "--detach", commit])
        .await?;
    // Twice, as it leaves out other repositories otherwise.
    git.run(["clean", "--quiet", "--force", "--force", "-d"])
        .await?;
    Ok(())
}

pub async fn remove(root: &Path, folder: &Path) -> Result<()> {
    ensure!(is_copy(folder), "{} is no copy", folder.display());
    throw_away(&Git::with_our_rules(root), folder).await?;
    // A copy of the project has nothing beside it.
    remove_if_empty(folder.parent()).await
}

/// Those of a branch that nobody has removed.
pub async fn remove_all(root: &Path, branch: &BranchPlace) -> Result<()> {
    let Some(inside) = branch.folder.parent().map(std::fs::read_dir) else {
        return Ok(());
    };
    // There is nothing to remove if there is no such folder.
    let copies = inside.into_iter().flatten().filter_map(|entry| {
        let path: PathBuf = entry.ok()?.path();
        is_copy(&path).then_some(path)
    });
    for copy in copies.collect::<Vec<_>>() {
        remove(root, &copy).await?;
    }
    Ok(())
}
