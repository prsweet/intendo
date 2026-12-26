//! Sending a branch to `origin`. The user's hooks run: some send large files that
//! are not in git itself.

use agent_hub_client::{Base, BranchPlace, Pushed};
use anyhow::{Context as _, Result, bail};

use crate::git::{Git, complaint, reference};
use crate::turns::Turns;

pub async fn push(branch: &BranchPlace, from: &Base, turns: &Turns) -> Result<Pushed> {
    let git = Git::with_users_rules(&branch.folder);
    if git.setting("remote.origin.url").await?.is_none() {
        bail!("the project has no `origin` to push to");
    }
    let commit = git.tip(&branch.git_branch).await?;
    let target = target(&git, branch, from, &commit).await?;
    let what = format!("{}:{}", reference(&branch.git_branch), reference(&target));
    let output = git.output(["push", "origin", &what]).await?;
    if !output.status.success() {
        bail!("`origin` did not take it: {}", complaint(&output));
    }
    // Git could do this too, but at a time when somebody else changes the settings.
    let setting = |name: &str| format!("branch.{}.{name}", branch.git_branch);
    let settings = turns.with_settings().await;
    git.run(["config", &setting("remote"), "origin"]).await?;
    git.run(["config", &setting("merge"), &reference(&target)])
        .await?;
    drop(settings);
    let link = link(&String::from_utf8_lossy(&output.stderr));
    let before = branch.pushed.as_ref();
    Ok(Pushed {
        commit,
        // It is only printed the first time.
        link: link.or_else(|| before.and_then(|pushed| pushed.link.clone())),
    })
}

/// The git branch on `origin` to push to.
async fn target(git: &Git<'_>, branch: &BranchPlace, from: &Base, commit: &str) -> Result<String> {
    let upstream = format!("branch.{}.merge", branch.git_branch);
    if let Some(upstream) = git.setting(&upstream).await? {
        let upstream = upstream.strip_prefix("refs/heads/");
        return Ok(upstream.unwrap_or(&branch.git_branch).to_owned());
    }
    let printed = git
        .run(["ls-remote", "origin", "refs/heads/*", "refs/pull/*/head"])
        .await
        .context("asking `origin` for its git branches")?;
    let known = printed
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .collect::<Vec<_>>();
    if let Base::PullRequest(number) = from {
        let pull_request = format!("refs/pull/{number}/head");
        let last = known.iter().find(|(_, name)| *name == pull_request);
        let same = known.iter().filter_map(|(commit, name)| {
            let name = name.strip_prefix("refs/heads/")?;
            last.is_some_and(|(last, _)| last == commit).then_some(name)
        });
        // It comes from a fork if there is none. If there are two, git can't say
        // which.
        if let [name] = same.collect::<Vec<_>>()[..] {
            return Ok(name.to_owned());
        }
    }
    let is_free = |name: &String| {
        let reference = reference(name);
        let there = known.iter().find(|(_, name)| *name == reference);
        // The same commit: the hub was stopped right after it pushed.
        there.is_none_or(|(there, _)| *there == commit)
    };
    std::iter::once(branch.git_branch.clone())
        .chain((2..1000).map(|number| format!("{}-{number}", branch.git_branch)))
        .find(is_free)
        .with_context(|| format!("`origin` has no free name for `{}`", branch.git_branch))
}

/// Where to open or see a pull request, among what a server says.
fn link(printed: &str) -> Option<String> {
    printed
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("remote:"))
        .flat_map(str::split_whitespace)
        .find(|word| {
            (word.starts_with("https://") || word.starts_with("http://"))
                && ["/pull", "/merge_requests/", "/compare/"]
                    .iter()
                    .any(|part| word.contains(part))
        })
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_link_to_a_pull_request_is_taken() {
        let github = "remote: \nremote: Create a pull request for 'intendo/pr-1' on GitHub by \
                      visiting:        \nremote:      https://github.com/o/r/pull/new/intendo/pr-1 \
                             \nremote: \nTo https://github.com/o/r.git\n";
        assert_eq!(
            link(github).as_deref(),
            Some("https://github.com/o/r/pull/new/intendo/pr-1")
        );
        let gitlab = "remote: View merge request for x:\n\
                      remote:   https://gitlab.com/o/r/-/merge_requests/3\n";
        assert_eq!(
            link(gitlab).as_deref(),
            Some("https://gitlab.com/o/r/-/merge_requests/3")
        );
        let warning = "remote: GitHub found 3 vulnerabilities. To find out more, visit:\n\
                       remote:      https://github.com/o/r/security/dependabot\n\
                       To https://github.com/o/pull.git\n";
        assert_eq!(link(warning), None);
    }
}
