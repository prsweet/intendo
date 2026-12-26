//! Making the folders of branches and steps.

use std::path::{Path, PathBuf};

use agent_hub_client::{Base, BranchPlace};
use anyhow::{Context as _, Result, bail};

use crate::builds::Builds;
use crate::git::{Git, Joined, listed};
use crate::{StepPlace, include};

const LONGEST_NAME: usize = 40;
/// Among the folders of the branches. None of those begins with a dot.
pub const ASIDE: &str = ".builds";

pub async fn start_branch(
    root: &Path,
    worktrees: &Path,
    id: &str,
    from: &Base,
    builds_on: &[BranchPlace],
) -> Result<BranchPlace> {
    let git = Git::with_our_rules(root);
    smol::fs::create_dir_all(worktrees)
        .await
        .with_context(|| format!("making {}", worktrees.display()))?;
    // Git names its worktrees by their real path.
    let worktrees = smol::fs::canonicalize(worktrees).await?;
    for name in names_like(id) {
        let around = worktrees.join(&name);
        let folder = around.join("branch");
        let git_branch = format!("intendo/{name}");
        // The project may be on another git branch when this is called again.
        let start_setting = format!("branch.{git_branch}.intendoStart");
        let into_setting = format!("branch.{git_branch}.intendoInto");
        let (started_from, into) = if folder.exists() {
            let start = git.setting(&start_setting).await?;
            let Some(place) = start.zip(git.setting(&into_setting).await?) else {
                continue;
            };
            place
        } else if around.exists() || is_taken(&git, &git_branch).await? {
            continue;
        } else {
            let (start, into) = start_of(&git, from, builds_on).await?;
            git.run(["config", &start_setting, &start]).await?;
            git.run(["config", &into_setting, &into]).await?;
            let aside = worktrees.join(ASIDE).join(&name);
            make_folder(root, aside, &folder, Some(&git_branch), &start).await?;
            (start, into)
        };
        include::copy(root, &folder).await?;
        return Ok(BranchPlace {
            folder,
            git_branch,
            started_from,
            into,
            pushed: None,
        });
    }
    bail!("there is no free name for `{id}`")
}

pub async fn start_step(root: &Path, branch: &BranchPlace, id: &str) -> Result<StepPlace> {
    let git = Git::with_our_rules(root);
    let beside = branch
        .folder
        .parent()
        .context("the folder of the branch has nothing around it")?;
    for name in names_like(id) {
        let folder = beside.join(&name);
        if folder == branch.folder {
            bail!(
                "a step can't be called `{id}`, as that is the folder of the branch itself: give \
                 it another id"
            );
        }
        let git_branch = format!("{}-{name}", branch.git_branch);
        // Two ids can become the same name, and the hub may have been stopped
        // before it knew about the folder.
        let made_for = format!("branch.{git_branch}.intendoStep");
        if folder.exists() {
            if git.setting(&made_for).await?.as_deref() != Some(id) {
                continue;
            }
        } else if is_taken(&git, &git_branch).await? {
            continue;
        } else {
            let start = git.tip(&branch.git_branch).await?;
            git.run(["config", &made_for, id]).await?;
            let aside = beside.with_file_name(ASIDE);
            let aside = aside.join(git_branch.replace('/', "-"));
            make_folder(root, aside, &folder, Some(&git_branch), &start).await?;
        }
        include::copy(root, &folder).await?;
        return Ok(StepPlace { folder, git_branch });
    }
    bail!("there is no free name for `{id}`")
}

/// The commit to start from, and the git branch to merge into.
async fn start_of(
    git: &Git<'_>,
    from: &Base,
    builds_on: &[BranchPlace],
) -> Result<(String, String)> {
    let Some((first, others)) = builds_on.split_first() else {
        return base(git, from).await;
    };
    // One that it builds on as well may be merged already, and then its work is
    // only there.
    let others = others.iter().map(|other| &other.git_branch);
    let others = others.chain([&first.into]);
    let start = join_all(git, &first.git_branch, others).await?;
    Ok((start, first.into.clone()))
}

async fn base(git: &Git<'_>, from: &Base) -> Result<(String, String)> {
    match from {
        Base::Project => Ok((git.head().await?, checked_out(git).await?)),
        Base::Commit(name) => {
            if let Some(tip) = git.find_tip(name).await? {
                return Ok((tip, name.clone()));
            }
            let commit = git
                .commit_of(name)
                .await?
                .with_context(|| format!("there is no branch, tag or commit called `{name}`"))?;
            Ok((commit, checked_out(git).await?))
        }
        Base::PullRequest(number) => {
            let into = checked_out(git).await?;
            let reference = format!("refs/pull/{number}/head");
            git.run([
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-recurse-submodules",
                "origin",
                &reference,
            ])
            .await
            .with_context(|| format!("getting pull request {number} from `origin`"))?;
            Ok((
                git.run(["rev-parse", "--verify", "FETCH_HEAD"]).await?,
                into,
            ))
        }
    }
}

async fn checked_out(git: &Git<'_>) -> Result<String> {
    let name = git
        .output(["symbolic-ref", "--quiet", "--short", "HEAD"])
        .await?;
    if !name.status.success() {
        bail!(
            "the project has a commit checked out instead of a git branch, so there is nothing to \
             merge into later: check out a git branch first"
        );
    }
    Ok(String::from_utf8_lossy(&name.stdout).trim().to_owned())
}

async fn join_all(
    git: &Git<'_>,
    first: &str,
    others: impl Iterator<Item = &String>,
) -> Result<String> {
    let mut start = git.tip(first).await?;
    for other in others {
        let tip = git.tip(other).await?;
        if git.is_in(&tip, &start).await? {
            continue;
        }
        if git.is_in(&start, &tip).await? {
            start = tip;
            continue;
        }
        let tree = match git.join(&start, &tip).await? {
            Joined::Tree(tree) => tree,
            Joined::Conflict(files) => bail!(
                "it builds on `{first}` and has to have what is in `{other}`, but both changed the \
                 same lines in {}: bring those two together first",
                listed(&files)
            ),
        };
        let message = format!("Join `{other}`");
        start = git.commit_tree(&tree, &[&start, &tip], &message).await?;
    }
    Ok(start)
}

/// `aside`: where a copy of what was built waits for the folder. `git_branch`: the
/// new one that is checked out there, or none for a folder that nobody commits in.
pub async fn make_folder(
    root: &Path,
    aside: PathBuf,
    folder: &Path,
    git_branch: Option<&str>,
    start: &str,
) -> Result<()> {
    let builds = Builds::copy(root, aside).await;
    let mut arguments = vec!["worktree", "add", "--quiet"];
    match git_branch {
        Some(git_branch) => arguments.extend(["-b", git_branch]),
        None => arguments.push("--detach"),
    }
    let place = [folder.as_os_str(), start.as_ref()];
    Git::with_our_rules(root)
        .run(arguments.into_iter().map(AsRef::as_ref).chain(place))
        .await
        .with_context(|| format!("making {}", folder.display()))?;
    builds.move_into(folder).await;
    Ok(())
}

/// Also if only capital letters differ, as that is the same on some disks.
async fn is_taken(git: &Git<'_>, git_branch: &str) -> Result<bool> {
    let all = git
        .run(["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"])
        .await?;
    Ok(all
        .lines()
        .any(|other| other.eq_ignore_ascii_case(git_branch)))
}

/// `id` as the name of a folder and a git branch, and then others like it.
pub fn names_like(id: &str) -> impl Iterator<Item = String> {
    let mut name = id
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    name.truncate(LONGEST_NAME);
    let name = match name.trim_end_matches('-') {
        "" => "work".to_owned(),
        name => name.to_owned(),
    };
    let numbered = name.clone();
    std::iter::once(name).chain((2..1000).map(move |number| format!("{numbered}-{number}")))
}
