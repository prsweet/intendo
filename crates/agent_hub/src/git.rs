//! Looking something up in a repository, without waiting for the user's git or holding it up.

use std::path::Path;

use anyhow::{Context as _, Result, bail};
use util::command::{Command, Stdio, new_command};

pub(crate) fn command(folder: &Path) -> Command {
    let mut command = new_command("git");
    command
        .current_dir(folder)
        .args(["--no-optional-locks", "--literal-pathspecs"])
        .args(["-c", "core.fsmonitor=false"])
        .args(["-c", "core.quotepath=false"])
        .args(["-c", "color.ui=false"])
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    command
}

/// What it prints.
pub(crate) async fn run(folder: &Path, arguments: &[&str]) -> Result<String> {
    let output = command(folder)
        .args(arguments)
        .output()
        .await
        .with_context(|| format!("running git in {}", folder.display()))?;
    if !output.status.success() {
        bail!(
            "git {} failed in {}: {}",
            arguments.join(" "),
            folder.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(crate) async fn head(folder: &Path) -> Result<String> {
    Ok(run(folder, &["rev-parse", "HEAD"]).await?.trim().to_owned())
}

/// Whether a file of this commit has it, word for word.
pub(crate) async fn contains(folder: &Path, commit: &str, text: &str) -> Result<bool> {
    let output = command(folder)
        .args(["grep", "-I", "-q", "-F", "-e", text, commit, "--"])
        .output()
        .await
        .context("looking for literal text")?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => bail!(
            "Could not search {commit}. {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
}
