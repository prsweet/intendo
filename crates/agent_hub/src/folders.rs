//! Does the jobs of the core in the folders of a project.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_files::Home;
use agent_hub_client::BranchPlace;
use agent_worktrees::{BroughtIn, Changed, Joint, Merged, Outcome, Repository};
use anyhow::{Context as _, Result};

use crate::checks::Checks;
use crate::core::{Done, Job, Merge, SHOWN_AT_MOST, SHOWN_IN_THE_CHAT, StepCheck, Trial};

#[derive(Clone)]
pub struct Repositories {
    /// Where the folders of branches go is set there, and what a new one needs.
    home: Home,
    /// One [`Repository`] for each project, shared, so that they wait for each other.
    known: Arc<smol::lock::Mutex<HashMap<PathBuf, Repository>>>,
    /// Of all projects together.
    checks: Checks,
}

impl Repositories {
    pub fn new(home: Home) -> Self {
        Self {
            home,
            known: Default::default(),
            checks: Checks::new(),
        }
    }

    pub async fn run(
        &self,
        root: &Path,
        job: Job,
        stopped: smol::channel::Receiver<()>,
    ) -> Result<Done> {
        let repository = self.open(root).await?;
        Ok(match job {
            Job::StartBranch {
                name,
                from,
                builds_on,
            } => {
                let worktrees = self.worktrees(root).await?;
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
                goes_on_in,
            } => {
                repository.keep_edits(&branch).await?;
                let place = repository.start_step(&branch, &id, goes_on_in.as_ref());
                let place = place.await?;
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
            Job::Copy {
                branch,
                id,
                work,
                before,
            } => {
                let copy = repository.copy_work(&branch, &id, &work).await?;
                let changes = async |earlier: &str| {
                    let changes = repository.changes_since(earlier, &copy.commit, SHOWN_AT_MOST);
                    changes.await
                };
                let changed = changes(&copy.started_from).await?;
                let since = match &before {
                    Some(before) => changes(before).await?,
                    None => {
                        self.set_up(root, &copy.folder).await?;
                        Vec::new()
                    }
                };
                Done::Copied {
                    copy,
                    changed,
                    since,
                }
            }
            Job::CopyProject { folder_name, id } => {
                let worktrees = self.worktrees(root).await?;
                let copy = repository.copy_project(&worktrees, &folder_name, &id);
                let copy = copy.await?;
                self.set_up(root, &copy.folder).await?;
                Done::Copied {
                    copy,
                    changed: Vec::new(),
                    since: Vec::new(),
                }
            }
            Job::Commit { folder, message } => {
                repository.commit(&folder, &message).await?;
                Done::Committed
            }
            Job::BringIn { folder, git_branch } => {
                Done::BroughtIn(repository.bring_in(&folder, &git_branch).await?)
            }
            Job::Check { folder, command } => {
                let checked = self.checks.run(&folder, &command, Some(stopped)).await;
                // What a check leaves behind is not part of the work.
                let cleared = repository.discard_uncommitted(&folder).await;
                checked?;
                cleared?;
                Done::Passed
            }
            Job::Accept {
                branch,
                step,
                message,
                has_screen,
            } => {
                repository.keep_edits(&branch).await?;
                let brought_in = repository.bring_in(&step.folder, &branch.git_branch);
                match brought_in.await? {
                    BroughtIn::NothingNew => {
                        let commit = repository.accept(&branch, &step, &message).await?;
                        let started_from = repository.starting_point(&branch).await?;
                        // The work is in the branch, so it can only be looked up there now.
                        let or_nothing = |changed: Result<Vec<Changed>>| {
                            changed.unwrap_or_else(|error| {
                                log::error!("reading what `{message}` changed: {error:#}");
                                Vec::new()
                            })
                        };
                        let (mut changed, mut in_branch) = (Vec::new(), Vec::new());
                        if let Some(commit) = &commit {
                            changed =
                                or_nothing(repository.changes_of(commit, SHOWN_AT_MOST).await);
                            let all =
                                repository.changes_since(&started_from, commit, SHOWN_IN_THE_CHAT);
                            in_branch = or_nothing(all.await);
                        }
                        let unchanged = if has_screen && commit.is_none() {
                            crate::overlaps::head(&step.folder)
                                .await
                                .inspect_err(|error| {
                                    log::warn!("reading the screen's revision: {error:#}")
                                })
                                .ok()
                        } else {
                            None
                        };
                        Done::Accepted {
                            commit,
                            unchanged,
                            changed,
                            in_branch,
                            started_from,
                        }
                    }
                    moved => Done::Moved(moved),
                }
            }
            Job::TryMerge {
                branch,
                mut checks,
                passed,
            } => {
                repository.keep_edits(&branch).await?;
                Done::Tried(match repository.outcome(&branch).await? {
                    Outcome::NothingNew => Trial::NothingNew,
                    Outcome::Conflict(files) => Trial::Conflict(files),
                    Outcome::Joined(joint) => {
                        let passed = passed
                            .filter(|(_, commit)| joint.is_the_branch && *commit == joint.work);
                        checks.retain(|check| {
                            let passed = passed.as_ref().map(|(command, _)| command);
                            passed != Some(&check.command)
                        });
                        self.try_joint(&repository, &branch, joint, &checks, stopped)
                            .await?
                    }
                })
            }
            Job::Merge {
                branch,
                message,
                checked,
            } => {
                repository.keep_edits(&branch).await?;
                let checked = checked
                    .as_ref()
                    .map(|(onto, work)| (onto.as_str(), work.as_str()));
                let merged = repository.merge(&branch, &message, checked).await?;
                Done::Merged(match merged {
                    Merged::Done(commit) => Merge::Done(commit),
                    Merged::Conflict(files) => Merge::Conflict(files),
                    Merged::Moved => Merge::Moved,
                })
            }
            Job::Push { branch, from } => {
                repository.keep_edits(&branch).await?;
                Done::Pushed(repository.push(&branch, &from).await?)
            }
            Job::RemoveStep { branch, step } => {
                repository.remove_step(&branch, &step).await?;
                Done::Removed
            }
            Job::RemoveCopy { folder } => {
                repository.remove_copy(&folder).await?;
                Done::Removed
            }
            Job::RemoveBranch { branch } => {
                repository.remove_branch(&branch).await?;
                Done::Removed
            }
            Job::RemoveAbandoned { folder_name, name } => {
                let worktrees = self.worktrees(root).await?;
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

    /// Where the folders of a project's branches are.
    async fn worktrees(&self, root: &Path) -> Result<PathBuf> {
        let (home, root) = (self.home.clone(), root.to_owned());
        smol::unblock(move || home.project(&root)?.worktrees()).await
    }

    /// Runs checks on a branch as it would be in the project. Nothing else has to wait
    /// for them.
    async fn try_joint(
        &self,
        repository: &Repository,
        branch: &BranchPlace,
        joint: Joint,
        checks: &[StepCheck],
        stopped: smol::channel::Receiver<()>,
    ) -> Result<Trial> {
        if checks.is_empty() {
            return Ok(Trial::Passed {
                onto: joint.onto,
                work: joint.work,
            });
        }
        let folder = repository.start_trial(branch, &joint).await?;
        let tried = async {
            self.set_up(repository.root(), &folder).await?;
            for check in checks {
                let stopped = Some(stopped.clone());
                let ran = self.checks.run(&folder, &check.command, stopped).await;
                if let Err(error) = ran {
                    return Ok(Trial::Failed {
                        check: check.clone(),
                        printed: format!("{error:#}"),
                    });
                }
            }
            Ok(Trial::Passed {
                onto: joint.onto,
                work: joint.work,
            })
        };
        let tried = tried.await;
        repository.end_trial(branch).await?;
        tried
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
            self.checks
                .run(folder, &command, None)
                .await
                .context("preparing the new folder")?;
        }
        Ok(())
    }
}
