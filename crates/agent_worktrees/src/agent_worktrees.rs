//! The folders that branches and their steps are worked on in: git worktrees, each
//! with a git branch of its own.
//!
//! ```text
//! <worktrees>/pr-1/branch    intendo/pr-1          what was accepted so far
//! <worktrees>/pr-1/tests     intendo/pr-1-tests    what one employee does
//! ```
//!
//! Work that is not committed is never deleted here, and the project's own folder
//! changes only in [`Repository::merge`].

mod builds;
mod git;
mod include;
mod merge;
mod push;
mod remove;
mod start;
#[cfg(test)]
mod tests;
mod trial;
mod work;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_hub_client::{Base, BranchPlace, Pushed};
use anyhow::{Context as _, Result, bail};

use crate::git::{Git, complaint};

/// The first git that can join two commits without a folder.
const OLDEST_GIT: (u32, u32) = (2, 38);

/// The git repository of a project. What is asked of it is done one after the
/// other, as git's own locks would make some of it fail otherwise.
#[derive(Clone, Debug)]
pub struct Repository {
    root: PathBuf,
    busy: Arc<smol::lock::Mutex<()>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepPlace {
    pub folder: PathBuf,
    pub git_branch: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BroughtIn {
    NothingNew,
    Joined,
    /// These files, relative to the folder, now have both versions with git's
    /// marks around them.
    Conflict(Vec<PathBuf>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Merged {
    /// With the commit that did it, unless it was merged before.
    Done(Option<String>),
    /// Nothing was changed. Both sides changed the same lines in these files.
    Conflict(Vec<PathBuf>),
    /// Nothing was changed. What it is merged into has news since it was tried.
    Moved,
}

/// What merging a branch now would result in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// All of it is there already.
    NothingNew,
    Joined(Joint),
    /// Both sides changed the same lines in these files.
    Conflict(Vec<PathBuf>),
}

/// A branch joined with what it is merged into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Joint {
    /// The last commit of what it is merged into.
    pub onto: String,
    /// Both together. No git branch has it.
    pub commit: String,
    /// Whether that is no more than what is in the branch by itself.
    pub is_the_branch: bool,
}

impl Repository {
    /// Fails if there is no git here, nothing was ever committed or git does not
    /// know who the user is, with what they can do about it.
    ///
    /// If the project was moved, its worktrees are told so. Open it again then.
    pub async fn open(root: PathBuf) -> Result<Self> {
        if !root.is_dir() {
            bail!("there is no folder {}", root.display());
        }
        let git = Git::with_our_rules(&root);
        let version = git
            .run(["version"])
            .await
            .context("git does not run, and branches need it: install it first")?;
        if git_version(&version).is_some_and(|version| version < OLDEST_GIT) {
            let (major, minor) = OLDEST_GIT;
            bail!("branches need git {major}.{minor} or newer, and this is {version}: update it");
        }
        if !root.join(".git").exists() {
            bail!(
                "{} is not a git repository, and branches need one: run `git init` there and \
                 commit once",
                root.display()
            );
        }
        let is_readable = git.output(["rev-parse", "--git-dir"]).await?;
        if !is_readable.status.success() {
            bail!(
                "git can't use {}: {}",
                root.display(),
                complaint(&is_readable)
            );
        }
        if git.commit_of("HEAD").await?.is_none() {
            bail!(
                "nothing is committed in {} yet, so branches have nothing to start from: commit \
                 once first",
                root.display()
            );
        }
        git.run(["var", "GIT_COMMITTER_IDENT"]).await?;
        // It also complains about worktrees of the user's that are gone, which is
        // not for us to say.
        git.output(["worktree", "repair"]).await?;
        Ok(Self {
            root,
            busy: Arc::default(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Makes the folder of a branch below `worktrees`. It starts from the branches
    /// that it builds on, joined with what those are merged into, or from `from` if
    /// there are none.
    ///
    /// `id` has to be another one than that of every branch that still has its
    /// folder: if there is one for it already, that is the answer. If only a git
    /// branch of that name is there, it gets another name like it.
    pub async fn start_branch(
        &self,
        worktrees: &Path,
        id: &str,
        from: &Base,
        builds_on: &[BranchPlace],
    ) -> Result<BranchPlace> {
        let _turn = self.busy.lock().await;
        start::start_branch(&self.root, worktrees, id, from, builds_on).await
    }

    /// Makes the folder of a step beside that of its branch, from the newest state
    /// of the branch, with what `.worktreeinclude` names. If the step has its folder
    /// already, that is the answer.
    pub async fn start_step(&self, branch: &BranchPlace, id: &str) -> Result<StepPlace> {
        let _turn = self.busy.lock().await;
        start::start_step(&self.root, branch, id).await
    }

    /// Commits everything in `folder`, also if files are left to sort out, and says
    /// whether there was anything.
    pub async fn commit(&self, folder: &Path, message: &str) -> Result<bool> {
        let _turn = self.busy.lock().await;
        work::commit(folder, message).await
    }

    /// Removes what is not committed in the folder of a step. Only for right after
    /// its work was committed, when what is there since is what a check left.
    pub async fn discard_uncommitted(&self, folder: &Path) -> Result<()> {
        let _turn = self.busy.lock().await;
        // The project's own folder is the user's.
        let git = git::Git::with_our_rules(&self.root);
        let worktrees = git.worktrees().await?;
        anyhow::ensure!(
            worktrees.iter().skip(1).any(|it| it.folder == folder),
            "{} is not a folder of ours",
            folder.display()
        );
        work::discard_uncommitted(folder).await
    }

    /// Joins what is new in `git_branch` with what is committed in `folder`. Files
    /// that are not committed stay as they are, and git refuses to write over one.
    /// As long as files are left to sort out from the last
    /// time, those are the answer.
    pub async fn bring_in(&self, folder: &Path, git_branch: &str) -> Result<BroughtIn> {
        let _turn = self.busy.lock().await;
        work::bring_in(folder, git_branch).await
    }

    /// Puts the work of a step into its branch, as one commit, which it returns if there
    /// was anything new. The step has to have
    /// everything that is in the branch: see [`Repository::bring_in`].
    pub async fn accept(
        &self,
        branch: &BranchPlace,
        step: &StepPlace,
        message: &str,
    ) -> Result<Option<String>> {
        let _turn = self.busy.lock().await;
        work::accept(&self.root, branch, step, message).await
    }

    /// What [`Repository::merge`] would result in. Fails if that would fail.
    pub async fn outcome(&self, branch: &BranchPlace) -> Result<Outcome> {
        let _turn = self.busy.lock().await;
        trial::outcome(&self.root, branch).await
    }

    /// Makes a folder with what a merge would result in, to run checks there. Only
    /// one for each branch: one from an earlier time is thrown away.
    pub async fn start_trial(&self, branch: &BranchPlace, joint: &Joint) -> Result<PathBuf> {
        let _turn = self.busy.lock().await;
        trial::start(&self.root, branch, joint).await
    }

    /// Throws the folder of a trial away with everything in it.
    pub async fn end_trial(&self, branch: &BranchPlace) -> Result<()> {
        let _turn = self.busy.lock().await;
        trial::end(&self.root, branch).await
    }

    /// Merges a branch into the one it came from, wherever that is checked out.
    /// Fails without changing anything if files there are in the way.
    ///
    /// `onto`: only if this is still the last commit of what it is merged into.
    pub async fn merge(
        &self,
        branch: &BranchPlace,
        message: &str,
        onto: Option<&str>,
    ) -> Result<Merged> {
        let _turn = self.busy.lock().await;
        merge::merge(&self.root, branch, message, onto).await
    }

    /// Sends a branch to `origin`: to the pull request that it started from, or as a
    /// git branch of its own.
    pub async fn push(&self, branch: &BranchPlace, from: &Base) -> Result<Pushed> {
        let _turn = self.busy.lock().await;
        push::push(branch, from).await
    }

    /// Removes the folder of a step. What is not in the branch is committed and stays
    /// in the git branch of the step. If there is nothing of that kind, the git
    /// branch goes too.
    pub async fn remove_step(&self, branch: &BranchPlace, step: &StepPlace) -> Result<()> {
        let _turn = self.busy.lock().await;
        remove::remove_step(&self.root, branch, step).await
    }

    /// Removes a folder of a step or a branch in which everything is committed. Says
    /// no, and changes nothing, if there is no such folder or it holds more than that.
    /// Its git branch stays, unless all of it is in what the project has checked out.
    pub async fn remove_if_saved(&self, folder: &Path) -> Result<bool> {
        let _turn = self.busy.lock().await;
        remove::remove_if_saved(&self.root, folder).await
    }

    /// Removes the folder of a branch. Its git branch goes too if all of it is in
    /// the one that it came from.
    pub async fn remove_branch(&self, branch: &BranchPlace) -> Result<()> {
        let _turn = self.busy.lock().await;
        remove::remove_branch(&self.root, branch).await
    }
}

/// From a line such as `git version 2.54.0 (Apple Git-157)`.
fn git_version(line: &str) -> Option<(u32, u32)> {
    let mut numbers = line.split_whitespace().nth(2)?.split('.');
    Some((numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?))
}
