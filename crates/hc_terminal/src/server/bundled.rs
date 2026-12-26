//! The release of Herdr that ships inside the app. It runs from a copy in the data
//! folder: an update of the app must not pull the program from under running agents.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

pub(super) const MACOS_BUNDLE_DIR: &str = "Herdr Core.app";
pub(super) const MACOS_BUNDLE_EXE: &str = "Contents/MacOS/herdr-core";
const NOTICE_FILES: &[&str] = &["LICENSE", "THIRD-PARTY-NOTICES"];
const PROGRAM: &str = if cfg!(windows) {
    "herdr-core.exe"
} else {
    "herdr-core"
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BundledKind {
    MacOsBundle,
    Binary,
}

impl BundledKind {
    fn executable_in(self, directory: &Path) -> PathBuf {
        match self {
            BundledKind::MacOsBundle => directory.join(MACOS_BUNDLE_DIR).join(MACOS_BUNDLE_EXE),
            BundledKind::Binary => directory.join(PROGRAM),
        }
    }
}

/// A herdr-core release shipped inside the application bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundledHerdr {
    pub version: String,
    pub source: PathBuf,
    pub notices_dir: Option<PathBuf>,
    pub kind: BundledKind,
}

impl BundledHerdr {
    /// Returns `None` in development builds that do not ship herdr-core.
    pub fn discover() -> Option<Self> {
        let current_exe = std::env::current_exe().ok()?;
        discover_from(&current_exe)
    }
}

fn is_valid_version(version: &str) -> bool {
    !version.is_empty()
        && version != "."
        && version != ".."
        && version.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | '+')
        })
}

pub fn discover_from(current_exe: &Path) -> Option<BundledHerdr> {
    let exe_dir = current_exe.parent()?;
    if cfg!(target_os = "macos")
        && let Some(contents_dir) = exe_dir.parent()
    {
        let source = contents_dir.join("Helpers").join(MACOS_BUNDLE_DIR);
        let notices_dir = contents_dir.join("Resources/herdr");
        if source.join(MACOS_BUNDLE_EXE).is_file() {
            let version = std::fs::read_to_string(notices_dir.join("VERSION")).ok()?;
            let version = version.trim();
            if is_valid_version(version) {
                return Some(BundledHerdr {
                    version: version.to_owned(),
                    source,
                    notices_dir: Some(notices_dir),
                    kind: BundledKind::MacOsBundle,
                });
            }
        }
    }
    let herdr_dir = exe_dir.join("herdr");
    let binary = herdr_dir.join(PROGRAM);
    if binary.is_file() {
        let version = std::fs::read_to_string(herdr_dir.join("VERSION")).ok()?;
        let version = version.trim();
        if is_valid_version(version) {
            return Some(BundledHerdr {
                version: version.to_owned(),
                source: binary,
                notices_dir: Some(herdr_dir),
                kind: BundledKind::Binary,
            });
        }
    }
    None
}

/// Copies the bundled release into `data_dir/herdr/<version>/`, unless it is there.
/// Returns its program.
pub async fn stage(bundled: &BundledHerdr, data_dir: &Path) -> Result<PathBuf> {
    anyhow::ensure!(
        is_valid_version(&bundled.version),
        "invalid bundled agent engine version {:?}",
        bundled.version
    );
    let herdr_dir = data_dir.join("herdr");
    let destination = herdr_dir.join(&bundled.version);
    let program = bundled.kind.executable_in(&destination);
    if program.is_file() {
        return Ok(program);
    }

    std::fs::create_dir_all(&herdr_dir)
        .with_context(|| format!("creating agent engine directory at {}", herdr_dir.display()))?;
    // The folder appears with everything in it, or not at all.
    let staging = tempfile::Builder::new()
        .prefix(".staging-")
        .tempdir_in(&herdr_dir)
        .with_context(|| format!("creating a staging directory in {}", herdr_dir.display()))?;
    copy_bundled_contents(bundled, staging.path()).await?;
    let staged = bundled.kind.executable_in(staging.path());
    anyhow::ensure!(
        staged.is_file(),
        "staged agent engine is missing executable at {}",
        staged.display()
    );

    if destination.exists() && !program.is_file() {
        remove_incomplete_destination(&destination)?;
    }
    match std::fs::rename(staging.path(), &destination) {
        Err(error) if !program.is_file() => Err(error)
            .with_context(|| format!("moving staged agent engine into {}", destination.display())),
        // Another window may have been faster, with the same files.
        _ => Ok(program),
    }
}

fn remove_incomplete_destination(path: &Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path)
        .with_context(|| format!("inspecting incomplete agent engine at {}", path.display()))?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        std::fs::remove_dir_all(path)
            .with_context(|| format!("removing incomplete agent engine at {}", path.display()))?;
    } else {
        std::fs::remove_file(path)
            .with_context(|| format!("removing incomplete agent engine at {}", path.display()))?;
    }
    Ok(())
}

async fn copy_bundled_contents(bundled: &BundledHerdr, staging_dir: &Path) -> Result<()> {
    match bundled.kind {
        BundledKind::MacOsBundle => {
            copy_macos_bundle(&bundled.source, &staging_dir.join(MACOS_BUNDLE_DIR)).await?
        }
        BundledKind::Binary => {
            let destination = bundled.kind.executable_in(staging_dir);
            copy_executable(&bundled.source, &destination)?;
        }
    }

    if let Some(notices_dir) = &bundled.notices_dir {
        for notice in NOTICE_FILES {
            let source = notices_dir.join(notice);
            if source.is_file() {
                std::fs::copy(&source, staging_dir.join(notice))
                    .with_context(|| format!("copying notice {}", source.display()))?;
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
async fn copy_macos_bundle(source: &Path, destination: &Path) -> Result<()> {
    let output = util::command::new_command("/usr/bin/ditto")
        .arg(source)
        .arg(destination)
        .output()
        .await
        .with_context(|| format!("copying app bundle from {}", source.display()))?;
    anyhow::ensure!(
        output.status.success(),
        "copying app bundle failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

#[cfg(not(target_os = "macos"))]
async fn copy_macos_bundle(_source: &Path, _destination: &Path) -> Result<()> {
    anyhow::bail!("macOS agent engine bundles can only be staged on macOS")
}

fn copy_executable(source: &Path, destination: &Path) -> Result<()> {
    use std::io::Write as _;

    let mut input = std::fs::File::open(source)
        .with_context(|| format!("opening bundled agent engine at {}", source.display()))?;
    let mut output = std::fs::File::create(destination)
        .with_context(|| format!("creating staged agent engine at {}", destination.display()))?;
    std::io::copy(&mut input, &mut output)
        .with_context(|| format!("copying bundled agent engine to {}", destination.display()))?;
    output
        .flush()
        .and_then(|()| output.sync_all())
        .with_context(|| format!("flushing staged agent engine at {}", destination.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(destination, std::fs::Permissions::from_mode(0o755))
            .with_context(|| format!("marking {} executable", destination.display()))?;
    }
    Ok(())
}
