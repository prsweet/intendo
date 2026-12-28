//! What happens to the work of a step until it is in its branch.

use std::path::Path;

use agent_hub_client::BranchPlace;
use anyhow::{Result, bail};

use crate::git::{Git, NEVER_SOURCE, complaint, reference};
use crate::turns::Turns;
use crate::{Acceptance, BroughtIn, StepPlace};

pub async fn commit(folder: &Path, message: &str) -> Result<bool> {
    let git = Git::with_our_rules(folder);
    git.stage_work().await?;
    let is_same = git.is_so(["diff", "--cached", "--quiet"]).await?;
    if is_same && !git.is_merging().await? {
        return Ok(false);
    }
    git.run([
        "commit",
        "--quiet",
        "--cleanup=verbatim",
        "--message",
        message,
    ])
    .await?;
    Ok(true)
}

/// In the history of the user's project.
const EDITED: &str = "Changes made by hand";

pub async fn keep_edits(folder: &Path) -> Result<bool> {
    // The branch may be gone already, when something is done for the second time.
    if !folder.exists() {
        return Ok(false);
    }
    let git = Git::with_our_rules(folder);
    if git.is_merging().await? {
        return Ok(false);
    }
    git.run(["add", "--update"]).await?;
    if git.is_so(["diff", "--cached", "--quiet"]).await? {
        return Ok(false);
    }
    git.run(["commit", "--quiet", "--message", EDITED]).await?;
    Ok(true)
}

/// For a folder whose work is committed: what is there beyond that came later.
/// What git ignores and what is never source stays, as the next check can use it.
pub async fn discard_uncommitted(folder: &Path) -> Result<()> {
    let git = Git::with_our_rules(folder);
    // A merge that is being sorted out is the writer's work, committed or not.
    if git.is_merging().await? {
        return Ok(());
    }
    git.run(["reset", "--quiet", "--hard", "HEAD"]).await?;
    let mut clean = vec!["clean", "--quiet", "--force", "-d"];
    clean.extend(NEVER_SOURCE.iter().flat_map(|pattern| ["-e", pattern]));
    git.run(clean).await?;
    Ok(())
}

pub async fn bring_in(folder: &Path, git_branch: &str) -> Result<BroughtIn> {
    let git = Git::with_our_rules(folder);
    let conflict = ["diff", "--name-only", "--diff-filter=U", "-z"];
    let left = git.files(conflict).await?;
    if !left.is_empty() {
        return Ok(BroughtIn::Conflict(left));
    }
    let new = git.tip(git_branch).await?;
    if git.is_in(&new, "HEAD").await? {
        return Ok(BroughtIn::NothingNew);
    }
    let output = git
        .output([
            "merge",
            "--quiet",
            "--ff",
            "--no-edit",
            &reference(git_branch),
        ])
        .await?;
    if output.status.success() {
        return Ok(BroughtIn::Joined);
    }
    let left = git.files(conflict).await?;
    if left.is_empty() {
        bail!("`{git_branch}` can't be brought in: {}", complaint(&output));
    }
    Ok(BroughtIn::Conflict(left))
}

pub async fn accept(
    root: &Path,
    branch: &BranchPlace,
    step: &StepPlace,
    message: &str,
    checked_tree: Option<&str>,
    turns: &Turns,
) -> Result<Acceptance> {
    let git = Git::with_our_rules(root);
    // Both only go once the work is in the branch, so this is a second time.
    if !step.folder.exists() && git.find_tip(&step.git_branch).await?.is_none() {
        return Ok(Acceptance::AlreadyRemoved);
    }
    let in_step = Git::with_our_rules(&step.folder);
    // Only what is committed counts.
    let work = in_step.head().await?;
    let tip = git.tip(&branch.git_branch).await?;
    let tree = git.tree(&work).await?;
    if checked_tree.is_some_and(|checked| checked != tree) {
        return Ok(Acceptance::Moved);
    }
    // If the step sorted out a conflict with where the branch is merged into, git
    // has to know, or the same conflict comes back when it is.
    let brought_in = newly_joined(&git, branch, &work, &tip).await?;
    let has_news = tree != git.tree(&tip).await? || brought_in.is_some();
    let accepted = if !has_news {
        tip
    } else {
        if !git.is_in(&tip, &work).await? {
            bail!(
                "`{}` does not have everything yet that is in `{}`",
                step.git_branch,
                branch.git_branch
            );
        }
        let parents = [Some(tip.as_str()), brought_in.as_deref()];
        let parents = parents.into_iter().flatten().collect::<Vec<_>>();
        let accepted = git.commit_tree(&tree, &parents, message).await?;
        Git::with_our_rules(&branch.folder)
            .run(["merge", "--quiet", "--ff-only", &accepted])
            .await?;
        if git.tip(&branch.git_branch).await? != accepted {
            bail!(
                "{} is not on `{}` any more, so the work could not go there",
                branch.folder.display(),
                branch.git_branch
            );
        }
        accepted
    };
    // The files are the same, so the folder of the step stays as it is. From here
    // on git itself knows that nothing of the step is missing in the branch.
    let of_step = reference(&step.git_branch);
    if git.find_tip(&step.git_branch).await?.as_ref() == Some(&work) {
        git.run(["update-ref", &of_step, &accepted, &work]).await?;
        // Its removal has to know this: see `remove_step`.
        let key = accepted_key(&step.git_branch);
        let _settings = turns.with_settings().await;
        git.run(["config", &key, "true"]).await?;
    }
    Ok(if has_news {
        Acceptance::Committed(accepted)
    } else {
        Acceptance::Unchanged(accepted)
    })
}

pub async fn starting_point(root: &Path, branch: &BranchPlace) -> Result<String> {
    let git = Git::with_our_rules(root);
    let before = branch.started_from.clone();
    let Some(into) = git.find_tip(&branch.into).await? else {
        return Ok(before);
    };
    let tip = git.tip(&branch.git_branch).await?;
    let shared = git.shared(&into, &tip).await?;
    Ok(match shared {
        // Not so for a branch that builds on another one: what it shares with the project
        // is older than that.
        Some(shared) if git.is_in(&before, &shared).await? => shared,
        _ => before,
    })
}

/// Set on the git branch of a step whose work is in its branch. Git drops it
/// together with the git branch.
pub fn accepted_key(git_branch: &str) -> String {
    format!("branch.{git_branch}.intendoAccepted")
}

/// What `work` has of the git branch that everything is merged into and that
/// `tip` has not.
async fn newly_joined(
    git: &Git<'_>,
    branch: &BranchPlace,
    work: &str,
    tip: &str,
) -> Result<Option<String>> {
    let Some(into) = git.find_tip(&branch.into).await? else {
        return Ok(None);
    };
    Ok(match git.shared(&into, work).await? {
        Some(shared) if !git.is_in(&shared, tip).await? => Some(shared),
        _ => None,
    })
}
