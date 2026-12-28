//! Making the folders of branches and steps.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use agent_hub_client::{Base, BranchPlace};
use anyhow::{Context as _, Result, bail};
use smol::lock::{Mutex, Semaphore};

use crate::builds::Builds;
use crate::git::{Git, Joined, listed};
use crate::remove::{self, delete_leftovers};
use crate::turns::Turns;
use crate::{StepPlace, include, work};

const LONGEST_NAME: usize = 40;
/// Among the folders of the branches. None of those begins with a dot.
pub const ASIDE: &str = ".builds";

pub async fn start_branch(
    root: &Path,
    worktrees: &Path,
    id: &str,
    from: &Base,
    builds_on: &[BranchPlace],
    turns: &Turns,
) -> Result<BranchPlace> {
    /// Or the first step of the first branch would wait for the folders of all others.
    static ONE_BY_ONE: Mutex<()> = Mutex::new(());
    let git = Git::with_our_rules(root);
    let mut fetched = None;
    loop {
        let project = turns.among_others().await;
        let turn = ONE_BY_ONE.lock().await;
        let worktrees = ready_for_folders(worktrees).await?;
        let settings = turns.with_settings().await;
        let (name, existing) = branch_name(&git, &worktrees, id).await?;
        let folder = worktrees.join(&name).join("branch");
        let git_branch = format!("intendo/{name}");
        let (started_from, into) = if let Some(place) = existing {
            drop(settings);
            place
        } else {
            // During the fetch another start may take the name or finish this very branch.
            if builds_on.is_empty() && matches!(from, Base::PullRequest(_)) && fetched.is_none() {
                drop(settings);
                drop(turn);
                drop(project);
                fetched = Some(start_of(&git, from, builds_on).await?);
                continue;
            }
            let (start, into) = match fetched {
                Some(place) => place,
                None => start_of(&git, from, builds_on).await?,
            };
            let start_setting = format!("branch.{git_branch}.intendoStart");
            let into_setting = format!("branch.{git_branch}.intendoInto");
            git.run(["config", &start_setting, &start]).await?;
            git.run(["config", &into_setting, &into]).await?;
            git.run(["branch", "--no-track", &git_branch, &start])
                .await?;
            drop(settings);
            let aside = worktrees.join(ASIDE).join(&name);
            make_folder(root, root, aside, &folder, CheckOut::Branch(&git_branch)).await?;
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
}

async fn branch_name(
    git: &Git<'_>,
    worktrees: &Path,
    id: &str,
) -> Result<(String, Option<(String, String)>)> {
    for name in names_like(id) {
        let around = worktrees.join(&name);
        let git_branch = format!("intendo/{name}");
        if around.join("branch").exists() {
            // The project may be on another git branch when this is called again.
            let start = git
                .setting(&format!("branch.{git_branch}.intendoStart"))
                .await?;
            let into = git
                .setting(&format!("branch.{git_branch}.intendoInto"))
                .await?;
            if let Some(place) = start.zip(into) {
                return Ok((name, Some(place)));
            }
        } else if !around.exists() && !is_taken(git, &git_branch).await? {
            return Ok((name, None));
        }
    }
    bail!("there is no free name for `{id}`")
}

/// Makes the folder around the folders of the branches, and says where it really is, as
/// git names its worktrees by that.
pub async fn ready_for_folders(worktrees: &Path) -> Result<PathBuf> {
    smol::fs::create_dir_all(worktrees)
        .await
        .with_context(|| format!("making {}", worktrees.display()))?;
    delete_leftovers(worktrees);
    Ok(smol::fs::canonicalize(worktrees).await?)
}

pub async fn start_step(
    root: &Path,
    branch: &BranchPlace,
    id: &str,
    goes_on_in: Option<&StepPlace>,
    turns: &Turns,
) -> Result<StepPlace> {
    let git = Git::with_our_rules(root);
    let beside = branch
        .folder
        .parent()
        .context("the folder of the branch has nothing around it")?;
    let settings = turns.with_settings().await;
    for name in names_like(id) {
        let mut folder = beside.join(&name);
        if folder == branch.folder {
            bail!(
                "a step can't be called `{id}`, as that is the folder of the branch itself: give \
                 it another id"
            );
        }
        let mut git_branch = format!("{}-{name}", branch.git_branch);
        // Two ids can become the same name, and the hub may have been stopped
        // before it knew about the folder.
        let made_for = format!("branch.{git_branch}.intendoStep");
        if folder.exists() {
            if git.setting(&made_for).await?.as_deref() != Some(id) {
                continue;
            }
            drop(settings);
        } else if is_taken(&git, &git_branch).await? {
            continue;
        } else {
            let start = git.tip(&branch.git_branch).await?;
            git.run(["config", &made_for, id]).await?;
            git.run(["branch", "--no-track", &git_branch, &start])
                .await?;
            drop(settings);
            let step = StepPlace { folder, git_branch };
            let has_moved = match goes_on_in {
                Some(before) => move_in(&git, before, &step).await.unwrap_or_else(|error| {
                    log::info!("`{id}` gets a folder of its own: {error:#}");
                    false
                }),
                None => false,
            };
            StepPlace { folder, git_branch } = step;
            if !has_moved {
                let aside = beside.with_file_name(ASIDE);
                let aside = aside.join(git_branch.replace('/', "-"));
                make_folder(root, root, aside, &folder, CheckOut::Branch(&git_branch)).await?;
            }
        }
        include::copy(root, &folder).await?;
        return Ok(StepPlace { folder, git_branch });
    }
    bail!("there is no free name for `{id}`")
}

/// Turns the folder of an accepted step into that of the next one, if there is nothing
/// unusual about it.
async fn move_in(git: &Git<'_>, before: &StepPlace, step: &StepPlace) -> Result<bool> {
    let is_accepted = work::accepted_key(&before.git_branch);
    if !before.folder.exists() || !git.is_so(["config", "--get", &is_accepted]).await? {
        return Ok(false);
    }
    let there = Git::with_our_rules(&before.folder);
    let on = there.output(["symbolic-ref", "--short", "HEAD"]).await?;
    // Its agent went to another git branch, and what is there has to be kept.
    if String::from_utf8_lossy(&on.stdout).trim() != before.git_branch {
        return Ok(false);
    }
    remove::keep_aside(git, &before.folder, &before.git_branch).await?;
    there
        .run(["checkout", "--quiet", "--force", &step.git_branch])
        .await?;
    let places = [before.folder.as_os_str(), step.folder.as_os_str()];
    let arguments = ["worktree", "move"].map(AsRef::as_ref);
    let moved = git.run(arguments.into_iter().chain(places)).await;
    if let Err(error) = moved {
        // The new git branch can't be checked out twice.
        there
            .run(["checkout", "--quiet", "--force", &before.git_branch])
            .await?;
        return Err(error);
    }
    Ok(true)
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
            Ok((fetch(git, *number).await?, into))
        }
    }
}

async fn fetch(git: &Git<'_>, number: u64) -> Result<String> {
    // FETCH_HEAD belongs to the whole repository, including other fetches by the user.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let target = format!("refs/intendo/fetch/{}-{id}", std::process::id());
    let reference = format!("refs/pull/{number}/head:{target}");
    git.run([
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-recurse-submodules",
        "--no-write-fetch-head",
        "--refmap=",
        "origin",
        &reference,
    ])
    .await
    .with_context(|| format!("getting pull request {number} from `origin`"))?;
    let commit = git.run(["rev-parse", "--verify", &target]).await?;
    git.run(["update-ref", "-d", &target, &commit]).await?;
    Ok(commit)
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

pub enum CheckOut<'a> {
    Branch(&'a str),
    /// For a folder that nobody commits in.
    Commit(&'a str),
}

/// `builds`: the folder whose builds it begins with. `aside`: where a copy of them waits
/// for the folder.
pub async fn make_folder(
    root: &Path,
    builds: &Path,
    aside: PathBuf,
    folder: &Path,
    check_out: CheckOut<'_>,
) -> Result<()> {
    /// The disk does not get faster when more are made at once.
    static MAKING: Semaphore = Semaphore::new(2);
    let _turn = MAKING.acquire().await;
    let builds = Builds::copy(builds, aside).await;
    let mut arguments = vec!["worktree", "add", "--quiet"];
    let what = match check_out {
        CheckOut::Branch(git_branch) => git_branch,
        CheckOut::Commit(commit) => {
            arguments.push("--detach");
            commit
        }
    };
    let place = [folder.as_os_str(), what.as_ref()];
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
