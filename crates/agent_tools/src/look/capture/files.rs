use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use agent_hub_client::ScreenChanges;
use anyhow::{Context as _, Result, bail};
use smol::process::Command;

type Snapshot = BTreeMap<PathBuf, (u64, i64, i64, i64, i64)>;

#[derive(Default)]
pub(super) struct Files {
    previous: Option<Snapshot>,
    changed: BTreeSet<PathBuf>,
    unknown: bool,
}

impl Files {
    pub(super) fn after_look(&mut self, folder: &Path) {
        self.previous = snapshot(folder);
        self.unknown |= self.previous.is_none();
    }

    // Files written while handling input can be the program's own. Only changes
    // between looks count, and reading old output cannot clear them.
    pub(super) fn changes(&mut self, folder: &Path) -> ScreenChanges {
        if let Some(previous) = &self.previous {
            if let Some(now) = snapshot(folder) {
                for path in previous.keys().chain(now.keys()) {
                    if previous.get(path) != now.get(path) {
                        self.changed.insert(path.clone());
                    }
                }
            } else {
                self.unknown = true;
            }
        }
        ScreenChanges {
            paths: self
                .changed
                .iter()
                .take(ScreenChanges::LIMIT)
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            total: self.changed.len(),
            unknown: self.unknown,
        }
    }
}

fn snapshot(folder: &Path) -> Option<Snapshot> {
    fingerprint(folder)
        .inspect_err(|error| log::warn!("checking for changes since the last look: {error:#}"))
        .ok()
}

fn fingerprint(folder: &Path) -> Result<Snapshot> {
    let output = smol::block_on(
        Command::new("git")
            .current_dir(folder)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .args(["-c", "core.fsmonitor=false"])
            .args([
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ])
            .output(),
    )
    .context("listing files with git")?;
    if !output.status.success() {
        bail!("git ls-files exited with {}", output.status);
    }
    let mut files = Snapshot::new();
    for file in output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|file| !file.is_empty())
    {
        let relative = Path::new(OsStr::from_bytes(file));
        let path = folder.join(relative);
        match fs::symlink_metadata(&path) {
            Ok(info) => {
                files.insert(
                    relative.to_owned(),
                    (
                        info.len(),
                        info.mtime(),
                        info.mtime_nsec(),
                        info.ctime(),
                        info.ctime_nsec(),
                    ),
                );
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
        }
    }
    Ok(files)
}
