//! `.worktreeinclude`: what git ignores but every folder needs, such as `.env`.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

use crate::git::Git;

const FILE: &str = ".worktreeinclude";

pub async fn copy(root: &Path, folder: &Path) -> Result<()> {
    if !root.join(FILE).exists() {
        return Ok(());
    }
    let files = wanted(root).await?;
    let to = Git::with_our_rules(folder);
    // What is committed in the branch is right as it is there.
    let committed = to.files(["ls-files", "-z"]).await?;
    let committed = committed.into_iter().collect::<HashSet<_>>();
    let files = files
        .into_iter()
        .filter(|file| !committed.contains(file))
        .collect::<HashSet<_>>();
    let (root, target) = (root.to_path_buf(), folder.to_path_buf());
    let files = smol::unblock(move || {
        for file in &files {
            copy_file(&root.join(file), &target.join(file))
                .with_context(|| format!("copying {} for a new folder", file.display()))?;
        }
        anyhow::Ok(files)
    })
    .await?;
    // The branch may ignore other files than the project does now. Those would be
    // committed with the work, and `.env` is a secret.
    for file in to.unsaved().await? {
        if files.contains(&file) {
            smol::fs::remove_file(folder.join(&file)).await?;
        }
    }
    Ok(())
}

/// The files that are named and that git ignores.
async fn wanted(root: &Path) -> Result<Vec<PathBuf>> {
    let git = Git::with_our_rules(root);
    let ignored_by = |rules: String| {
        ["ls-files", "--others", "--ignored", "-z"]
            .map(str::to_owned)
            .into_iter()
            .chain([rules])
    };
    let named = git
        .files(ignored_by(format!("--exclude-from={FILE}")))
        .await?;
    let ignored = git.files(ignored_by("--exclude-standard".into())).await?;
    let ignored = ignored.into_iter().collect::<HashSet<_>>();
    Ok(named
        .into_iter()
        .filter(|file| ignored.contains(file))
        .collect())
}

pub fn copy_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Left by a run that was stopped, and maybe not whole.
    match std::fs::remove_file(to) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    #[cfg(unix)]
    if from.is_symlink() {
        return std::os::unix::fs::symlink(std::fs::read_link(from)?, to);
    }
    // This clones where the disk can do that.
    std::fs::copy(from, to)?;
    Ok(())
}
