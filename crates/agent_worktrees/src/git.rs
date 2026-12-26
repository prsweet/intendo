//! Asking the `git` program.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Output;

use anyhow::{Context as _, Result, bail};
use util::command::new_command;

/// Git in one folder, which has to be the top of a worktree.
pub struct Git<'a> {
    folder: &'a Path,
    rules: Rules,
}

#[derive(Clone, Copy, PartialEq)]
enum Rules {
    /// No hooks and no signing: what happens in our own folders is checked
    /// otherwise, and nobody is there to type a password.
    Ours,
    /// As the user has set it up.
    Users,
}

/// Two commits joined, without touching any folder.
pub enum Joined {
    /// The id of the tree with both in it.
    Tree(String),
    /// Both changed the same lines in these files.
    Conflict(Vec<PathBuf>),
}

pub struct Worktree {
    pub folder: PathBuf,
    pub git_branch: Option<String>,
}

/// What builds, tools and the system leave behind, as patterns of `.gitignore`.
/// Untracked, it is neither committed nor counted as unsaved, whatever the
/// project ignores. So is a folder that has a [`CACHE_TAG`].
pub const NEVER_SOURCE: [&str; 8] = [
    "__pycache__/",
    "*.pyc",
    ".pytest_cache/",
    ".mypy_cache/",
    ".ruff_cache/",
    "node_modules/",
    ".DS_Store",
    "Thumbs.db",
];
const CACHE_TAG: &str = "CACHEDIR.TAG";

impl<'a> Git<'a> {
    pub fn with_our_rules(folder: &'a Path) -> Self {
        Self {
            folder,
            rules: Rules::Ours,
        }
    }

    pub fn with_users_rules(folder: &'a Path) -> Self {
        Self {
            folder,
            rules: Rules::Users,
        }
    }

    /// What git prints and whether it worked, for when both are of interest.
    ///
    /// It goes on when the hub is stopped, so that git is never stopped halfway.
    pub async fn output<A: AsRef<OsStr>>(
        &self,
        arguments: impl IntoIterator<Item = A>,
    ) -> Result<Output> {
        let mut command = new_command("git");
        if self.rules == Rules::Ours {
            command.args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "rerere.enabled=false",
            ]);
        }
        command
            .args(arguments)
            .current_dir(self.folder)
            .env("GIT_TERMINAL_PROMPT", "0");
        // A folder of ours that is broken must not count as a part of a repository
        // around it, such as one that the user keeps of their home folder.
        if let Some(parent) = self.folder.parent() {
            command.env("GIT_CEILING_DIRECTORIES", parent);
        }
        // Set if a git hook started us, about another repository.
        for variable in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
        ] {
            command.env_remove(variable);
        }
        #[cfg(test)]
        command
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null");
        command
            .output()
            .await
            .with_context(|| format!("running git in {}", self.folder.display()))
    }

    /// What git prints. Fails if git does.
    pub async fn run<A: AsRef<OsStr>>(
        &self,
        arguments: impl IntoIterator<Item = A>,
    ) -> Result<String> {
        let printed = self.run_for_bytes(arguments).await?;
        Ok(String::from_utf8_lossy(&printed).trim_end().to_owned())
    }

    /// The files that git prints with `-z`.
    pub async fn files<A: AsRef<OsStr>>(
        &self,
        arguments: impl IntoIterator<Item = A>,
    ) -> Result<Vec<PathBuf>> {
        Ok(parts(&self.run_for_bytes(arguments).await?)
            .map(path)
            .collect())
    }

    /// For questions that git answers with success or with 1.
    pub async fn is_so<A: AsRef<OsStr>>(
        &self,
        arguments: impl IntoIterator<Item = A>,
    ) -> Result<bool> {
        let output = self.output(arguments).await?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => bail!(self.failure(&output)),
        }
    }

    async fn run_for_bytes<A: AsRef<OsStr>>(
        &self,
        arguments: impl IntoIterator<Item = A>,
    ) -> Result<Vec<u8>> {
        let output = self.output(arguments).await?;
        if !output.status.success() {
            bail!(self.failure(&output));
        }
        Ok(output.stdout)
    }

    fn failure(&self, output: &Output) -> String {
        format!(
            "git failed in {}: {}",
            self.folder.display(),
            complaint(output)
        )
    }

    /// The commit that `name` stands for, whatever it is.
    pub async fn commit_of(&self, name: &str) -> Result<Option<String>> {
        let commit = format!("{name}^{{commit}}");
        let output = self
            .output([
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &commit,
            ])
            .await?;
        let id = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Ok((output.status.success() && !id.is_empty()).then_some(id))
    }

    pub async fn head(&self) -> Result<String> {
        self.run(["rev-parse", "--verify", "HEAD"]).await
    }

    /// The last commit of a git branch, if there is such a branch.
    pub async fn find_tip(&self, git_branch: &str) -> Result<Option<String>> {
        let reference = reference(git_branch);
        let is_there = self
            .is_so(["show-ref", "--verify", "--quiet", &reference])
            .await?;
        if !is_there {
            return Ok(None);
        }
        self.commit_of(&reference).await
    }

    pub async fn tip(&self, git_branch: &str) -> Result<String> {
        self.find_tip(git_branch)
            .await?
            .with_context(|| format!("there is no git branch `{git_branch}` any more"))
    }

    pub async fn tree(&self, commit: &str) -> Result<String> {
        self.run(["rev-parse", "--verify", &format!("{commit}^{{tree}}")])
            .await
    }

    pub async fn is_in(&self, commit: &str, other: &str) -> Result<bool> {
        self.is_so(["merge-base", "--is-ancestor", commit, other])
            .await
    }

    /// The newest commit that both have.
    pub async fn shared(&self, one: &str, other: &str) -> Result<Option<String>> {
        let output = self.output(["merge-base", one, other]).await?;
        let shared = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Ok((!shared.is_empty()).then_some(shared))
    }

    pub async fn join(&self, ours: &str, theirs: &str) -> Result<Joined> {
        let output = self
            .output([
                "merge-tree",
                "--write-tree",
                "--name-only",
                "--no-messages",
                "-z",
                ours,
                theirs,
            ])
            .await?;
        let mut printed = parts(&output.stdout);
        let tree = printed.next().unwrap_or_default();
        match output.status.code() {
            Some(0) => Ok(Joined::Tree(String::from_utf8_lossy(tree).into_owned())),
            Some(1) => Ok(Joined::Conflict(printed.map(path).collect())),
            _ => bail!(self.failure(&output)),
        }
    }

    pub async fn commit_tree(&self, tree: &str, parents: &[&str], message: &str) -> Result<String> {
        let mut arguments = vec!["commit-tree", tree, "-m", message];
        for parent in parents {
            arguments.extend(["-p", parent]);
        }
        self.run(arguments).await
    }

    pub async fn setting(&self, name: &str) -> Result<Option<String>> {
        let output = self.output(["config", "--get", name]).await?;
        match output.status.code() {
            Some(0) => Ok(Some(
                String::from_utf8_lossy(&output.stdout)
                    .trim_end()
                    .to_owned(),
            )),
            Some(1) => Ok(None),
            _ => bail!(self.failure(&output)),
        }
    }

    pub async fn is_merging(&self) -> Result<bool> {
        Ok(self.commit_of("MERGE_HEAD").await?.is_some())
    }

    /// What git neither tracks nor ignores, without what is never source.
    pub async fn untracked(&self) -> Result<Vec<PathBuf>> {
        let mut arguments = vec!["ls-files", "--others", "--exclude-standard", "-z"];
        arguments.extend(NEVER_SOURCE.iter().flat_map(|pattern| ["-x", pattern]));
        let mut untracked = Vec::new();
        for file in self.files(arguments).await? {
            if !self.is_in_a_cache(&file).await? {
                untracked.push(file);
            }
        }
        Ok(untracked)
    }

    /// Whether an untracked folder around `file` says that it is a cache.
    async fn is_in_a_cache(&self, file: &Path) -> Result<bool> {
        for folder in file.ancestors().skip(1) {
            if folder.as_os_str().is_empty() || !self.folder.join(folder).join(CACHE_TAG).is_file()
            {
                continue;
            }
            let tracked = [OsStr::new("ls-files"), OsStr::new("--"), folder.as_os_str()];
            if self.run(tracked).await?.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Stages all that has changed and all that is new.
    pub async fn stage_work(&self) -> Result<()> {
        self.run(["add", "--update"]).await?;
        // Few enough at a time for a command line.
        for files in self.untracked().await?.chunks(100) {
            let add = ["--literal-pathspecs", "add", "--"].map(OsStr::new);
            let files = files.iter().map(|file| file.as_os_str());
            self.run(add.into_iter().chain(files)).await?;
        }
        Ok(())
    }

    /// The files of the folder that are not committed as they are.
    pub async fn unsaved(&self) -> Result<Vec<PathBuf>> {
        let printed = self
            .run_for_bytes([
                "status",
                "--porcelain",
                "--no-renames",
                "--untracked-files=no",
                "--ignore-submodules=none",
                "-z",
            ])
            .await?;
        // Two letters and a space come before each file.
        let mut unsaved = parts(&printed)
            .filter_map(|line| line.get(3..))
            .map(path)
            .collect::<Vec<_>>();
        unsaved.extend(self.untracked().await?);
        Ok(unsaved)
    }

    /// The folders that are repositories of their own, such as submodules.
    pub async fn repositories_inside(&self) -> Result<Vec<PathBuf>> {
        let printed = self.run_for_bytes(["ls-files", "--stage", "-z"]).await?;
        Ok(parts(&printed)
            .filter(|line| line.starts_with(b"160000 "))
            .filter_map(|line| line.splitn(2, |byte| *byte == b'\t').nth(1))
            .map(|name| self.folder.join(path(name)))
            // The folder of a submodule that was never fetched is empty.
            .filter(|folder| folder.join(".git").exists())
            .collect())
    }

    pub async fn ensure_saved(&self) -> Result<()> {
        let unsaved = self.unsaved().await?;
        if !unsaved.is_empty() {
            bail!(
                "not everything in {} is committed: {}",
                self.folder.display(),
                listed(&unsaved)
            );
        }
        Ok(())
    }

    pub async fn worktrees(&self) -> Result<Vec<Worktree>> {
        let printed = self
            .run_for_bytes(["worktree", "list", "--porcelain", "-z"])
            .await?;
        let mut worktrees = Vec::<Worktree>::new();
        for line in parts(&printed) {
            if let Some(folder) = line.strip_prefix(b"worktree ") {
                worktrees.push(Worktree {
                    folder: path(folder),
                    git_branch: None,
                });
            } else if let Some(git_branch) = line.strip_prefix(b"branch refs/heads/")
                && let Some(worktree) = worktrees.last_mut()
            {
                worktree.git_branch = Some(String::from_utf8_lossy(git_branch).into_owned());
            }
        }
        Ok(worktrees)
    }
}

pub fn reference(git_branch: &str) -> String {
    format!("refs/heads/{git_branch}")
}

/// Why git failed, in its own words.
pub fn complaint(output: &Output) -> String {
    let errors = String::from_utf8_lossy(&output.stderr);
    let printed = String::from_utf8_lossy(&output.stdout);
    match errors.trim() {
        "" => printed.trim().to_owned(),
        errors => errors.to_owned(),
    }
}

/// Files for a sentence.
pub fn listed(files: &[PathBuf]) -> String {
    files
        .iter()
        .map(|file| file.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn parts(printed: &[u8]) -> impl Iterator<Item = &[u8]> {
    printed
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
}

#[cfg(unix)]
fn path(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt as _;
    PathBuf::from(OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}
