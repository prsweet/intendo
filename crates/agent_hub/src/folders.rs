//! Does the jobs of the core in the folders of a project.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_files::Home;
use agent_worktrees::{BroughtIn, Merged, Repository};
use anyhow::{Context as _, Result};

use crate::checks;
use crate::core::{Done, Job, Merge};

#[derive(Clone)]
pub struct Repositories {
    /// Where the folders of branches go is set there, and what a new one needs.
    home: Home,
    /// One [`Repository`] for each project, shared, so that they wait for each other.
    known: Arc<smol::lock::Mutex<HashMap<PathBuf, Repository>>>,
}

impl Repositories {
    pub fn new(home: Home) -> Self {
        Self {
            home,
            known: Default::default(),
        }
    }

    pub async fn run(
        &self,
        root: &Path,
        job: Job,
        stopped: smol::channel::Receiver<()>,
    ) -> Result<Done> {
        // A check can take long and only needs its folder.
        if let Job::Check { folder, command } = &job {
            let checked = checks::run(folder, command, Some(stopped)).await;
            // What a check leaves behind is not part of the work.
            let cleared = self.open(root).await?.discard_uncommitted(folder).await;
            checked?;
            cleared?;
            return Ok(Done::Passed);
        }
        let repository = self.open(root).await?;
        Ok(match job {
            Job::StartBranch {
                name,
                from,
                builds_on,
            } => {
                let worktrees = {
                    let (home, root) = (self.home.clone(), root.to_owned());
                    smol::unblock(move || home.project(&root)?.worktrees()).await?
                };
                let place = repository
                    .start_branch(&worktrees, &name, &from, &builds_on)
                    .await?;
                self.set_up(root, &place.folder).await?;
                Done::BranchStarted(place)
            }
            Job::StartStep {
                branch,
                id,
                bring_in,
            } => {
                let place = repository.start_step(&branch, &id).await?;
                let conflicts = match bring_in {
                    Some(git_branch) => {
                        match repository.bring_in(&place.folder, &git_branch).await? {
                            BroughtIn::Conflict(files) => files,
                            BroughtIn::NothingNew | BroughtIn::Joined => Vec::new(),
                        }
                    }
                    None => Vec::new(),
                };
                self.set_up(root, &place.folder).await?;
                Done::StepStarted { place, conflicts }
            }
            Job::Commit { folder, message } => {
                repository.commit(&folder, &message).await?;
                Done::Committed
            }
            Job::BringIn { folder, git_branch } => {
                Done::BroughtIn(repository.bring_in(&folder, &git_branch).await?)
            }
            Job::Check { .. } => Done::Passed,
            Job::Accept {
                branch,
                step,
                message,
            } => match repository
                .bring_in(&step.folder, &branch.git_branch)
                .await?
            {
                BroughtIn::NothingNew => {
                    Done::Accepted(repository.accept(&branch, &step, &message).await?)
                }
                moved => Done::Moved(moved),
            },
            Job::Merge { branch, message } => {
                Done::Merged(match repository.merge(&branch, &message).await? {
                    Merged::Done(commit) => Merge::Done(commit),
                    Merged::Conflict(files) => Merge::Conflict(files),
                })
            }
            Job::Push { branch, from } => Done::Pushed(repository.push(&branch, &from).await?),
            Job::RemoveStep { branch, step } => {
                repository.remove_step(&branch, &step).await?;
                Done::Removed
            }
            Job::RemoveBranch { branch } => {
                repository.remove_branch(&branch).await?;
                Done::Removed
            }
            Job::RemoveAbandoned { folder_name, name } => {
                let (home, root) = (self.home.clone(), root.to_owned());
                let worktrees = smol::unblock(move || home.project(&root)?.worktrees()).await?;
                // Git knows its worktrees by their real paths. One that is not
                // there has no real path, and nothing to remove.
                let folder = worktrees.join(folder_name).join(name);
                if let Ok(folder) = smol::fs::canonicalize(folder).await {
                    repository.remove_if_saved(&folder).await?;
                }
                Done::Removed
            }
        })
    }

    async fn open(&self, root: &Path) -> Result<Repository> {
        let mut known = self.known.lock().await;
        if let Some(repository) = known.get(root) {
            return Ok(repository.clone());
        }
        let repository = Repository::open(root.to_owned()).await?;
        known.insert(root.to_owned(), repository.clone());
        Ok(repository)
    }

    /// Runs the command that the project needs in every new folder.
    async fn set_up(&self, root: &Path, folder: &Path) -> Result<()> {
        let (home, root) = (self.home.clone(), root.to_owned());
        let command = smol::unblock(move || home.project(&root)?.setup()).await?;
        if let Some(command) = command {
            checks::run(folder, &command, None)
                .await
                .context("preparing the new folder")?;
        }
        Ok(())
    }
}
