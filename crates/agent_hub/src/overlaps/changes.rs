//! What git says about the changes in a folder and between two of them.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context as _, Result, bail};
use util::command::{Stdio, new_command};

use super::Checkout;

/// What lies between two commits. It never changes, so git is asked only once.
#[derive(Default)]
pub(super) struct History {
    /// The commit at which two others parted.
    parted: Remembered<String>,
    /// The files that differ between two commits.
    changed: Remembered<BTreeSet<PathBuf>>,
}

impl History {
    pub(super) fn changed_in_both(
        &mut self,
        left: &Checkout,
        right: &Checkout,
    ) -> Result<Vec<PathBuf>> {
        let commits = (left.seen.commit.clone(), right.seen.commit.clone());
        let parted = self.parted.get(commits, |(left_commit, right_commit)| {
            let arguments = ["merge-base", left_commit, right_commit];
            let parted = smol::block_on(git(left.folder, &arguments))?;
            Ok(parted.trim().to_owned())
        })?;
        let mut changed_since = |checkout: &Checkout| -> Result<BTreeSet<PathBuf>> {
            let commits = (parted.clone(), checkout.seen.commit.clone());
            let committed = self.changed.get(commits, |(from, to)| {
                let arguments = ["diff", "--name-only", "--no-renames", "-z", from, to];
                let changed = smol::block_on(git(checkout.folder, &arguments))?;
                let paths = changed.split('\0').filter(|path| !path.is_empty());
                Ok(paths.map(PathBuf::from).collect())
            })?;
            let uncommitted = checkout.seen.uncommitted.keys();
            Ok(uncommitted.chain(committed).cloned().collect())
        };
        let (left_files, right_files) = (changed_since(left)?, changed_since(right)?);
        Ok(left_files
            .intersection(&right_files)
            // The same content on both sides does not collide.
            .filter(|path| {
                let content = |checkout: &Checkout| std::fs::read(checkout.folder.join(path)).ok();
                content(left) != content(right)
            })
            .cloned()
            .collect())
    }

    pub(super) fn forget_unused(&mut self) {
        self.parted.forget_unused();
        self.changed.forget_unused();
    }
}

/// What git said about two commits.
pub(super) struct Remembered<T> {
    answers: HashMap<(String, String), T>,
    /// Those that were needed since the unused ones were forgotten.
    used: HashSet<(String, String)>,
}

impl<T> Default for Remembered<T> {
    fn default() -> Self {
        Self {
            answers: HashMap::new(),
            used: HashSet::new(),
        }
    }
}

impl<T> Remembered<T> {
    pub(super) fn get(
        &mut self,
        commits: (String, String),
        ask: impl FnOnce(&(String, String)) -> Result<T>,
    ) -> Result<&T> {
        self.used.insert(commits.clone());
        Ok(match self.answers.entry(commits) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(unknown) => {
                let answer = ask(unknown.key())?;
                unknown.insert(answer)
            }
        })
    }

    pub(super) fn forget_unused(&mut self) {
        let used = std::mem::take(&mut self.used);
        self.answers.retain(|commits, _| used.contains(commits));
    }
}

/// Tells one version of a file from another. `None` for a file that is gone.
pub(super) type Stamp = Option<(u64, SystemTime)>;

pub(super) fn checkout_of(directory: &Path) -> Result<PathBuf> {
    let root = smol::block_on(git(directory, &["rev-parse", "--show-toplevel"]))?;
    Ok(PathBuf::from(root.trim_end()))
}

pub(super) async fn uncommitted_files(checkout: &Path) -> Result<BTreeMap<PathBuf, Stamp>> {
    let arguments = ["status", "--porcelain", "-z", "--no-renames", "-uall"];
    let status = git(checkout, &arguments).await?;
    Ok(status
        .split('\0')
        .filter_map(|entry| entry.get(3..))
        .map(|path| {
            let stamp = std::fs::metadata(checkout.join(path))
                .and_then(|metadata| Ok((metadata.len(), metadata.modified()?)))
                .ok();
            (PathBuf::from(path), stamp)
        })
        .collect())
}

pub(super) async fn git(directory: &Path, arguments: &[&str]) -> Result<String> {
    let mut command = new_command("git");
    command
        .current_dir(directory)
        // Looking must neither wait for the user's git nor hold it up.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(["-c", "core.fsmonitor=false", "-c", "core.quotepath=false"])
        .args(arguments.iter().map(OsStr::new))
        .stdin(Stdio::null());
    let output = command
        .output()
        .await
        .with_context(|| format!("running git in {}", directory.display()))?;
    if !output.status.success() {
        bail!(
            "git {} failed in {}: {}",
            arguments.join(" "),
            directory.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
