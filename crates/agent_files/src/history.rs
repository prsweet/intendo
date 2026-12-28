use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;

use anyhow::{Context as _, Result, bail};
use smol::block_on;
use util::command::new_command;

use crate::{Fact, MEMORY, ProjectFiles, notes};

impl ProjectFiles {
    /// Whether a new version of the project's memory was committed.
    pub fn save_memory_history(&self) -> Result<bool> {
        let present = match fs::symlink_metadata(self.folder.join(MEMORY)) {
            Ok(metadata) if metadata.is_file() => true,
            Ok(_) => bail!("{MEMORY} is not a regular file"),
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            Err(error) => return Err(error).context("looking for project memory"),
        };
        // A broken branch folder below here could walk up to a .git and commit into our history.
        let history = self.folder.join(".history");
        if history.is_symlink() {
            bail!("{} is a link", history.display());
        }
        if !history.join("HEAD").try_exists()? {
            if !present {
                return Ok(false);
            }
            self.history_git(&["init", "--quiet", "--template="])?;
        } else if self
            .history_git(&[
                "--no-optional-locks",
                "status",
                "--porcelain",
                "--untracked-files=all",
                "--ignored",
                "--",
                MEMORY,
            ])?
            .is_empty()
        {
            // Even an unchanged index written by git add can wake the watcher again.
            return Ok(false);
        }
        let mut arguments = vec!["diff", "--no-color", "--unified=0"];
        if present {
            self.history_git(&["add", "--force", "--", MEMORY])?;
            arguments.push("--cached");
        }
        arguments.extend(["--", MEMORY]);
        let diff = self.history_git(&arguments)?;
        if diff.is_empty() {
            return Ok(false);
        }
        let added = diff
            .lines()
            .skip_while(|line| !line.starts_with("@@"))
            .filter_map(|line| line.strip_prefix('+'))
            .map(|line| line.trim_start_matches("- ").trim())
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>();
        let message = if !present {
            "Remove project memory".to_owned()
        } else if added.is_empty() {
            "Update project memory".to_owned()
        } else {
            util::truncate_and_trailoff(&added.join(" · "), 100)
        };
        self.history_git(&[
            "commit",
            "--only",
            "--no-gpg-sign",
            "-m",
            &message,
            "--",
            MEMORY,
        ])?;
        Ok(true)
    }

    /// New shared lines still present at the last commit, newest first.
    pub fn memory_since(&self, since_ms: u64) -> Result<Vec<Fact>> {
        let history = self.folder.join(".history");
        if history.is_symlink() || !history.join("HEAD").try_exists()? {
            return Ok(Vec::new());
        }
        // An initial commit may still be in progress. Pin both reads to the same tip.
        let newest = self.history_git(&["rev-list", "-1", "--branches"])?;
        let newest = newest.trim();
        if newest.is_empty() {
            return Ok(Vec::new());
        }
        let cutoff = format!("--min-age={}", since_ms / 1_000);
        let before = self.history_git(&["rev-list", "-1", &cutoff, newest])?;
        let before = before.trim();
        let has_memory = |commit| -> Result<bool> {
            Ok(!self
                .history_git(&["ls-tree", "--name-only", commit, "--", MEMORY])?
                .is_empty())
        };
        if before == newest || !has_memory(newest)? {
            return Ok(Vec::new());
        }
        let mut known = BTreeSet::new();
        if !before.is_empty() && has_memory(before)? {
            let old = self.history_git(&["show", &format!("{before}:{MEMORY}")])?;
            known.extend(notes::told(&notes::lines(&old)).map(|line| Fact::on(line).to_string()));
        }

        // A hand edit can put the newest decision anywhere in the file.
        let range = if before.is_empty() {
            newest.to_owned()
        } else {
            format!("{before}..{newest}")
        };
        let blame = self.history_git(&["blame", "--line-porcelain", &range, "--", MEMORY])?;
        let mut text = String::new();
        let mut times = Vec::new();
        for line in blame.lines() {
            if let Some(time) = line.strip_prefix("committer-time ") {
                times.push(
                    time.parse::<u64>()
                        .context("reading the time of a memory change")?,
                );
            } else if let Some(content) = line.strip_prefix('\t') {
                text.push_str(content);
                text.push('\n');
            }
        }
        let lines = notes::lines(&text);
        if lines.len() != times.len() {
            bail!("git did not give a time for each line of project memory");
        }
        let mut changes = Vec::new();
        for ((line, visible), time) in lines.into_iter().zip(times).rev() {
            if visible {
                let fact = Fact::on(line);
                if !fact.text.is_empty() && known.insert(fact.to_string()) {
                    changes.push((time, fact));
                }
            }
        }
        changes.sort_by_key(|(time, _)| Reverse(*time));
        Ok(changes.into_iter().map(|(_, fact)| fact).collect())
    }

    fn history_git(&self, arguments: &[&str]) -> Result<String> {
        let mut command = new_command("git");
        command
            .current_dir(&self.folder)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .args(["--git-dir=.history", "--work-tree=."])
            .args(["-c", "user.name=Intendo"])
            .args(["-c", "user.email=memory@intendo.invalid"])
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(["-c", "core.fsmonitor=false"])
            .args(["-c", "status.showUntrackedFiles=no"])
            .args(arguments);
        let output = block_on(command.output()).context("running git")?;
        if !output.status.success() {
            let error = String::from_utf8_lossy(&output.stderr);
            bail!("git failed: {}", error.trim().replace(['\r', '\n'], " "));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}
