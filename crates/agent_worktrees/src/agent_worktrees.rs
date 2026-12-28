//! The folders that branches and their steps are worked on in: git worktrees, each
//! with a git branch of its own.
//!
//! ```text
//! <worktrees>/pr-1/branch    intendo/pr-1          what was accepted so far
//! <worktrees>/pr-1/tests     intendo/pr-1-tests    what one employee does
//! <worktrees>/pr-1/try_copy                        what one employee tries out
//! ```
//!
//! Work that is not committed is never deleted here, but for what is done in a copy. The
//! project's own folder changes only in [`Repository::merge`].

mod builds;
mod changes;
mod copies;
mod git;
mod include;
mod merge;
mod push;
mod remove;
mod start;
#[cfg(test)]
mod tests;
mod trial;
mod turns;
mod work;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_hub_client::{Base, BranchId, BranchPlace, PlanId, Pushed};
use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::git::{Git, complaint};
pub use crate::remove::is_being_removed;
use crate::turns::Turns;

/// The first git that can join two commits without a folder.
const OLDEST_GIT: (u32, u32) = (2, 38);

/// The git repository of a project. Much can be asked of it at once: see [`Turns`].
#[derive(Clone, Debug)]
pub struct Repository {
    root: PathBuf,
    turns: Arc<Turns>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchOwner {
    pub plan: PlanId,
    pub branch: BranchId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Abandoned {
    Branch(BranchOwner),
    Steps {
        branch: BranchPlace,
        saved: Vec<PathBuf>,
    },
    TryOut {
        folder_name: String,
        step: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepPlace {
    pub folder: PathBuf,
    pub git_branch: String,
}

/// Somebody else's work, to be tried out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkCopy {
    pub folder: PathBuf,
    /// What is in it. No git branch is checked out there.
    pub commit: String,
    /// The commit to tell by what is new in it.
    pub started_from: String,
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
pub enum Acceptance {
    Committed(String),
    Unchanged(String),
    AlreadyRemoved,
    Moved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeCommit {
    pub commit: String,
    pub tree: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Merged {
    /// With the commit that did it, unless it was merged before.
    Done(Option<MergeCommit>),
    /// Nothing was changed. Both sides changed the same lines in these files.
    Conflict(Vec<PathBuf>),
    /// Nothing was changed. One of the branches has news since it was tried.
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

/// What a commit changed in one file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changed {
    pub file: String,
    /// As git prints it. `None` if that was too long.
    pub patch: Option<String>,
}

/// A branch joined with what it is merged into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Joint {
    /// The last commit of what it is merged into.
    pub onto: String,
    /// Both together. No git branch has it.
    pub commit: String,
    pub tree: String,
    /// The last commit of the branch.
    pub work: String,
    /// Whether that is no more than what is in the branch by itself.
    pub is_the_branch: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Missing {
    Folder(PathBuf),
    Git,
    RecentGit(String),
    Repository,
    FirstCommit,
    Identity,
    ReadableRepository(String),
}

impl std::error::Error for Missing {}

impl fmt::Display for Missing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (major, minor) = OLDEST_GIT;
        match self {
            Self::Folder(path) => write!(
                formatter, "The folder {} is missing, so open the project at its current location.",
                path.display()
            ),
            Self::Git if cfg!(target_os = "macos") => formatter.write_str(
                "Git could not start, so run `xcode-select --install` to install Apple's command line tools."
            ),
            Self::Git => write!(
                formatter, "Git could not start, so install Git {major}.{minor} or newer with your package manager and check `git --version`."
            ),
            Self::RecentGit(version) => {
                let update = if cfg!(target_os = "macos") {
                    "update it with Software Update or run `brew upgrade git` if you use Homebrew"
                } else {
                    "update it with your package manager and check `git --version`"
                };
                write!(formatter, "Branches need Git {major}.{minor} or newer and you have {version}, so {update}.")
            }
            Self::Repository => formatter.write_str(
                "This folder needs a Git repository for branches, so run `git init` here and make the first commit."
            ),
            Self::FirstCommit => formatter.write_str(
                "Branches need a first commit, so stage the files you want to include and run `git commit -m \"First commit\"`."
            ),
            Self::Identity => formatter.write_str(
                "Git needs your name and email for commits, so run `git config user.name \"Your Name\"` \
                 and `git config user.email \"you@example.com\"` here with your own details."
            ),
            Self::ReadableRepository(reason) => write!(
                formatter, "Git cannot read this project ({reason}), so run `git status` here to see why."
            ),
        }
    }
}

/// Reads the same prerequisites as opening a branch, without repairing anything.
pub async fn check_branches(root: &Path) -> Result<(), Missing> {
    if !root.is_dir() {
        return Err(Missing::Folder(root.to_owned()));
    }
    let git = Git::with_our_rules(root);
    let version = git.run(["version"]).await.map_err(|_| Missing::Git)?;
    if git_version(&version).is_some_and(|version| version < OLDEST_GIT) {
        return Err(Missing::RecentGit(version));
    }
    if !root.join(".git").exists() {
        return Err(Missing::Repository);
    }
    let readable = git
        .output(["rev-parse", "--git-dir"])
        .await
        .map_err(|_| Missing::Git)?;
    if !readable.status.success() {
        let reason = complaint(&readable);
        return Err(Missing::ReadableRepository(
            reason.lines().next().unwrap_or("unknown error").to_owned(),
        ));
    }
    if git
        .commit_of("HEAD")
        .await
        .map_err(|_| Missing::Git)?
        .is_none()
    {
        return Err(Missing::FirstCommit);
    }
    let identity = git
        .output(["var", "GIT_COMMITTER_IDENT"])
        .await
        .map_err(|_| Missing::Git)?;
    if !identity.status.success() {
        return Err(Missing::Identity);
    }
    Ok(())
}

impl Repository {
    /// If the project was moved, its worktrees are told so. Open it again then.
    pub async fn open(root: PathBuf) -> Result<Self> {
        check_branches(&root).await?;
        let git = Git::with_our_rules(&root);
        // It also complains about worktrees of the user's that are gone, which is
        // not for us to say.
        git.output(["worktree", "repair"]).await?;
        Ok(Self {
            root,
            turns: Arc::default(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Makes the folder of a branch below `worktrees`. It starts from the branches
    /// that it builds on, joined with what those are merged into, or from `from` if
    /// there are none.
    ///
    /// A previous start may have made a folder for this owner before it could report it.
    pub async fn start_branch(
        &self,
        worktrees: &Path,
        owner: &BranchOwner,
        from: &Base,
        builds_on: &[BranchPlace],
    ) -> Result<BranchPlace> {
        start::start_branch(&self.root, worktrees, owner, from, builds_on, &self.turns).await
    }

    /// Makes the folder of a step beside that of its branch, from the newest state
    /// of the branch, with what `.worktreeinclude` names. If the step has its folder
    /// already, that is the answer.
    ///
    /// `goes_on_in`: an accepted step whose folder it can have, as nobody is there any
    /// more. Nothing is copied then, and what was built there is still right. That step has
    /// to be removed afterwards as always.
    pub async fn start_step(
        &self,
        branch: &BranchPlace,
        id: &str,
        goes_on_in: Option<&StepPlace>,
    ) -> Result<StepPlace> {
        let _turn = self.turns.in_branch(&branch.folder).await;
        start::start_step(&self.root, branch, id, goes_on_in, &self.turns).await
    }

    /// Puts a copy of what is committed in `work`, the folder of a step or of the branch
    /// itself, into a folder beside it. If there is one for `id` already, it gets what is
    /// new, and loses what was done in it.
    pub async fn copy_work(&self, branch: &BranchPlace, id: &str, work: &Path) -> Result<WorkCopy> {
        let _turn = self.turns.in_branch(&branch.folder).await;
        copies::copy(&self.root, branch, id, work).await
    }

    /// Puts a copy of the project as it is in its folder now, committed or not, into a
    /// folder of its own below `worktrees`. Nothing changes in the project, nor in its
    /// git. What git ignores is only there if `.worktreeinclude` names it.
    ///
    /// `name` has to be another one than that of every branch.
    pub async fn copy_project(&self, worktrees: &Path, name: &str, id: &str) -> Result<WorkCopy> {
        let _turn = self.turns.alone().await;
        copies::copy_project(&self.root, worktrees, name, id).await
    }

    /// Throws a copy away with everything in it.
    pub async fn remove_copy(&self, folder: &Path) -> Result<()> {
        let _turn = self.turns.alone().await;
        copies::remove(&self.root, folder).await
    }

    /// Commits everything in `folder`, also if files are left to sort out, and says
    /// whether there was anything.
    pub async fn commit(&self, folder: &Path, message: &str) -> Result<bool> {
        let _turn = self.turns.in_branch(folder).await;
        work::commit(folder, message).await
    }

    /// Commits what the user changed by hand in the folder of a branch, and says whether
    /// there was anything. Everything that uses what is in the branch asks for this first,
    /// as git would leave it out without a word.
    ///
    /// A new file is only part of it once it is added to git: programs that were run there
    /// leave files behind as well.
    pub async fn keep_edits(&self, branch: &BranchPlace) -> Result<bool> {
        let _turn = self.turns.in_branch(&branch.folder).await;
        work::keep_edits(&branch.folder).await
    }

    pub async fn committed_tree(&self, folder: &Path) -> Result<String> {
        let _turn = self.turns.in_branch(folder).await;
        Git::with_our_rules(folder).tree("HEAD").await
    }

    /// Removes what is not committed in the folder of a step. Only for right after
    /// its work was committed, when what is there since is what a check left.
    pub async fn discard_uncommitted(&self, folder: &Path) -> Result<()> {
        let _turn = self.turns.in_branch(folder).await;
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
        let _turn = self.turns.in_branch(folder).await;
        work::bring_in(folder, git_branch).await
    }

    /// Puts the work of a step into its branch as one commit if it still has the files
    /// that passed. It must have everything in the branch: see [`Repository::bring_in`].
    pub async fn accept(
        &self,
        branch: &BranchPlace,
        step: &StepPlace,
        message: &str,
        checked_tree: Option<&str>,
    ) -> Result<Acceptance> {
        let _turn = self.turns.in_branch(&branch.folder).await;
        work::accept(&self.root, branch, step, message, checked_tree, &self.turns).await
    }

    /// The commit to tell by what is new in a branch. It moves along when the branch has
    /// taken in what the project got since, which is nothing that the branch did.
    pub async fn starting_point(&self, branch: &BranchPlace) -> Result<String> {
        let _turn = self.turns.in_branch(&branch.folder).await;
        work::starting_point(&self.root, branch).await
    }

    /// What was changed by a commit in a branch. `room`: how long all patches together
    /// may be.
    pub async fn changes_of(&self, commit: &str, room: usize) -> Result<Vec<Changed>> {
        let _turn = self.turns.among_others().await;
        changes::changes_of(&git::Git::with_our_rules(&self.root), commit, room).await
    }

    /// What is different in `commit` from an earlier one, in the same way.
    pub async fn changes_since(
        &self,
        earlier: &str,
        commit: &str,
        room: usize,
    ) -> Result<Vec<Changed>> {
        let _turn = self.turns.among_others().await;
        let git = Git::with_our_rules(&self.root);
        changes::changes_since(&git, earlier, commit, room).await
    }

    /// What [`Repository::merge`] would result in. Fails if that would fail.
    pub async fn outcome(&self, branch: &BranchPlace) -> Result<Outcome> {
        let _turn = self.turns.in_branch(&branch.folder).await;
        trial::outcome(&self.root, branch).await
    }

    /// Makes a folder with what a merge would result in, to run checks there. Only
    /// one for each branch: one from an earlier time is thrown away.
    pub async fn start_trial(&self, branch: &BranchPlace, joint: &Joint) -> Result<PathBuf> {
        let _turn = self.turns.alone().await;
        trial::start(&self.root, branch, joint).await
    }

    /// Throws the folder of a trial away with everything in it.
    pub async fn end_trial(&self, branch: &BranchPlace) -> Result<()> {
        let _turn = self.turns.alone().await;
        trial::end(&self.root, branch).await
    }

    /// Merges a branch into the one it came from, wherever that is checked out.
    /// Fails without changing anything if files there are in the way.
    ///
    /// `checked`: the destination and branch commits that passed together.
    pub async fn merge(
        &self,
        branch: &BranchPlace,
        message: &str,
        checked: Option<(&str, &str)>,
    ) -> Result<Merged> {
        let _turn = self.turns.alone().await;
        merge::merge(&self.root, branch, message, checked).await
    }

    /// Sends a branch to `origin`: to the pull request that it started from, or as a
    /// git branch of its own.
    pub async fn push(&self, branch: &BranchPlace, from: &Base) -> Result<Pushed> {
        let _turn = self.turns.in_branch(&branch.folder).await;
        push::push(branch, from, &self.turns).await
    }

    /// Removes the folder of a step. What is not in the branch is committed and stays
    /// in the git branch of the step. If there is nothing of that kind, the git
    /// branch goes too.
    pub async fn remove_step(&self, branch: &BranchPlace, step: &StepPlace) -> Result<()> {
        let _turn = self.turns.alone().await;
        remove::remove_step(&self.root, branch, step).await
    }

    pub async fn remove_abandoned(&self, worktrees: &Path, abandoned: &Abandoned) -> Result<()> {
        let _turn = self.turns.alone().await;
        remove::remove_abandoned(&self.root, worktrees, abandoned).await
    }

    /// Removes a folder of a step or a branch in which everything is committed. Says
    /// no, and changes nothing, if there is no such folder or it holds more than that.
    /// Its git branch stays, unless all of it is in what the project has checked out. A
    /// copy goes with whatever is in it.
    pub async fn remove_if_saved(&self, folder: &Path) -> Result<bool> {
        let _turn = self.turns.alone().await;
        remove::remove_if_saved(&self.root, folder).await
    }

    /// Removes the folder of a branch. Its git branch goes too if all of it is in
    /// the one that it came from, or if nothing was added to what it started from.
    pub async fn remove_branch(&self, branch: &BranchPlace) -> Result<()> {
        let _turn = self.turns.alone().await;
        remove::remove_branch(&self.root, branch).await
    }
}

/// From a line such as `git version 2.54.0 (Apple Git-157)`.
fn git_version(line: &str) -> Option<(u32, u32)> {
    let mut numbers = line.split_whitespace().nth(2)?.split('.');
    Some((numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?))
}
