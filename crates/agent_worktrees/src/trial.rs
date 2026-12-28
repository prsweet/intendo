//! What merging a branch would result in, in a folder that is only there to be tried.

use std::path::{Path, PathBuf};

use agent_hub_client::BranchPlace;
use anyhow::{Context as _, Result};

use crate::git::Git;
use crate::merge::{Planned, planned};
use crate::remove::throw_away;
use crate::start::{ASIDE, CheckOut, make_folder};
use crate::{Joint, Outcome, include};

/// Beside the folders of the branch and its steps. None of those begins with a dot.
const FOLDER: &str = ".trial";

pub async fn outcome(root: &Path, branch: &BranchPlace) -> Result<Outcome> {
    let git = Git::with_our_rules(root);
    Ok(match planned(&git, branch).await? {
        Planned::NothingLeft => Outcome::NothingNew,
        Planned::Conflict(files) => Outcome::Conflict(files),
        Planned::Join { into, work, tree } => {
            let is_the_branch = tree == git.tree(&work).await?;
            let message = format!("Try `{}`", branch.git_branch);
            let commit = git.commit_tree(&tree, &[&into, &work], &message).await?;
            Outcome::Joined(Joint {
                onto: into,
                commit,
                tree,
                work,
                is_the_branch,
            })
        }
    })
}

pub async fn start(root: &Path, branch: &BranchPlace, joint: &Joint) -> Result<PathBuf> {
    // Left by a hub that was stopped.
    end(root, branch).await?;
    let (around, folder) = places(branch)?;
    let aside = around.with_file_name(ASIDE);
    let aside = aside.join(format!("{}{FOLDER}", branch.git_branch.replace('/', "-")));
    make_folder(root, root, aside, &folder, CheckOut::Commit(&joint.commit)).await?;
    include::copy(root, &folder).await?;
    Ok(folder)
}

/// Whatever was left in it is of no use to anybody.
pub async fn end(root: &Path, branch: &BranchPlace) -> Result<()> {
    let (_, folder) = places(branch)?;
    throw_away(&Git::with_our_rules(root), &folder).await
}

fn places(branch: &BranchPlace) -> Result<(&Path, PathBuf)> {
    let around = branch
        .folder
        .parent()
        .context("the folder of the branch has nothing around it")?;
    Ok((around, around.join(FOLDER)))
}
