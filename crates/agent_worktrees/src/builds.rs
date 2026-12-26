//! What builds left in the project, such as `target`. A new folder begins with a copy
//! of it, so that nobody has to build everything again. Such a copy costs nothing: the
//! disk keeps only what changes in it. Where the disk can't do that, there is none.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

use crate::git::Git;

/// Only where the tool notices by itself what is out of date.
const FOLDERS: [&str; 3] = ["target", "node_modules", ".build"];

/// Copies that wait for the folder that they are for.
pub struct Builds {
    aside: PathBuf,
    /// Relative to the project and to `aside`.
    folders: Vec<PathBuf>,
}

impl Builds {
    /// Has to be done before the files of the new folder are written. A build tool goes
    /// by which is newer, and would take an old build for one of the new files.
    pub async fn copy(root: &Path, aside: PathBuf) -> Self {
        let mut folders = Vec::new();
        for folder in found(root).await {
            let (from, to) = (root.join(&folder), aside.join(&folder));
            let copied = smol::unblock(move || {
                // Left by a hub that was stopped.
                if to.exists() {
                    std::fs::remove_dir_all(&to)?;
                }
                if let Some(parent) = to.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                clone_folder(&from, &to)
            })
            .await;
            match copied {
                Ok(()) => folders.push(folder),
                Err(error) => log::info!("{} is not copied: {error:#}", folder.display()),
            }
        }
        Self { aside, folders }
    }

    pub async fn move_into(self, folder: &Path) {
        for build in &self.folders {
            if let Err(error) = move_build(&self.aside, folder, build).await {
                log::warn!("moving {} into a new folder: {error:#}", build.display());
            }
        }
        if self.aside.exists()
            && let Err(error) = smol::fs::remove_dir_all(&self.aside).await
        {
            log::warn!("removing {}: {error}", self.aside.display());
        }
    }
}

async fn found(root: &Path) -> Vec<PathBuf> {
    let ignored = [
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "-z",
    ];
    let ignored = Git::with_our_rules(root).files(ignored).await;
    let ignored = ignored.unwrap_or_else(|error| {
        log::warn!("looking for builds in {}: {error:#}", root.display());
        Vec::new()
    });
    ignored
        .into_iter()
        // Git ends a folder with a slash, and nothing can be made under such a name.
        .map(|path| path.components().collect::<PathBuf>())
        .filter(|path| {
            let name = path.file_name().and_then(|name| name.to_str());
            let folder = std::fs::symlink_metadata(root.join(path));
            // A link would have the new folder build into the project's own.
            name.is_some_and(|name| FOLDERS.contains(&name))
                && folder.is_ok_and(|folder| folder.is_dir())
        })
        .collect()
}

async fn move_build(aside: &Path, folder: &Path, build: &Path) -> Result<()> {
    let to = folder.join(build);
    // The branch may have none of what it was built from, or it is committed there.
    if to.exists() || !to.parent().is_some_and(Path::is_dir) {
        return Ok(());
    }
    smol::fs::rename(aside.join(build), &to).await?;
    // The branch may ignore less than the project does now. This would be committed.
    let git = Git::with_our_rules(folder);
    let build = build.to_str().context("its path is not text")?;
    if !git.is_so(["check-ignore", "--quiet", "--", build]).await? {
        smol::fs::remove_dir_all(&to).await?;
    }
    Ok(())
}

/// How much of a folder is cloned in one go. The whole disk waits for as long as that
/// takes, so Apple advises against cloning large folders.
#[cfg(target_os = "macos")]
const AT_ONCE: usize = 500;

#[cfg(target_os = "macos")]
fn clone_folder(from: &Path, to: &Path) -> Result<()> {
    /// Two at the same time would leave no gap for anybody else.
    static CLONING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = CLONING.lock();
    clone_in_parts(from, to)
}

#[cfg(target_os = "macos")]
fn clone_in_parts(from: &Path, to: &Path) -> Result<()> {
    if !from.symlink_metadata()?.is_dir() || !has_more_than(AT_ONCE, from)? {
        return clone(from, to);
    }
    let mut inside = std::fs::read_dir(from)?
        .map(|entry| Ok(entry?.file_name()))
        .collect::<std::io::Result<Vec<_>>>()?;
    // Somebody may be building there. What a tool keeps its books in begins with a dot,
    // and has to be older than the rest, or it claims more than there is.
    inside.sort();
    std::fs::create_dir(to)?;
    for name in inside {
        let from = from.join(&name);
        let cloned = clone_in_parts(&from, &to.join(&name));
        // It may be gone by now.
        if cloned.is_err() && from.symlink_metadata().is_ok() {
            return cloned;
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn has_more_than(limit: usize, folder: &Path) -> std::io::Result<bool> {
    let mut folders = vec![folder.to_owned()];
    let mut count = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            count += 1;
            if count > limit {
                return Ok(true);
            }
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    Ok(false)
}

#[cfg(target_os = "macos")]
fn clone(from: &Path, to: &Path) -> Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt as _;

    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    /// From `sys/clonefile.h`: a link stays a link.
    const CLONE_NOFOLLOW: u32 = 1;
    // SAFETY: both are strings that end with a zero and live until it returns.
    let result = unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), CLONE_NOFOLLOW) };
    if result != 0 {
        return Err(std::io::Error::last_os_error()).context("the disk does not clone it");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn clone_folder(from: &Path, to: &Path) -> Result<()> {
    let mut copy = util::command::new_command("cp");
    copy.args(["--archive", "--reflink=always", "--"]);
    copy.args([from, to]);
    let output = smol::block_on(copy.output())?;
    if !output.status.success() {
        if to.exists() {
            std::fs::remove_dir_all(to)?;
        }
        anyhow::bail!("the disk does not clone it");
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn clone_folder(_from: &Path, _to: &Path) -> Result<()> {
    anyhow::bail!("this system has no such copies")
}
