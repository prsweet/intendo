//! What commits changed, for somebody to read.

use anyhow::Result;

use crate::Changed;
use crate::git::Git;

pub async fn changes_since(
    git: &Git<'_>,
    earlier: &str,
    commit: &str,
    room: usize,
) -> Result<Vec<Changed>> {
    changes(git, &[earlier, commit], room).await
}

/// Of a commit that joins others, only what none of them had. `room`: how long all
/// patches together may be. Those that don't fit are left out.
pub async fn changes_of(git: &Git<'_>, commit: &str, room: usize) -> Result<Vec<Changed>> {
    changes(git, &[commit], room).await
}

async fn changes(git: &Git<'_>, commits: &[&str], mut room: usize) -> Result<Vec<Changed>> {
    let look = [
        "-c",
        "core.quotePath=false",
        "diff-tree",
        "--no-commit-id",
        "-r",
        "-p",
        "--cc",
        "--find-renames",
        "--irreversible-delete",
        "--unified=3",
        "--no-prefix",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
    ];
    let printed = git.run(look.iter().chain(commits)).await?;
    // Every line of a file has a sign in front of it.
    let files = printed.split("\ndiff --");
    let files = files.map(|file| file.trim_start_matches("diff --"));
    Ok(files
        .filter_map(|file| {
            let (named, rest) = file.split_once('\n').unwrap_or((file, ""));
            let patch = patch(rest);
            let has_room = patch.len() <= room;
            if has_room {
                room -= patch.len();
            }
            Some(Changed {
                file: name(named, rest)?,
                patch: has_room.then_some(patch),
            })
        })
        .collect())
}

/// From a line such as `git src/main.rs src/main.rs` or `cc src/main.rs`.
fn name(named: &str, rest: &str) -> Option<String> {
    let mut rest = rest.lines().take_while(|line| !line.starts_with("@@"));
    if let Some(renamed) = rest.find_map(|line| line.strip_prefix("rename to ")) {
        return Some(renamed.to_owned());
    }
    let (kind, names) = named.split_once(' ')?;
    let once = match kind {
        "git" => names.get(..names.len() / 2)?,
        _ => names,
    };
    Some(once.to_owned())
}

/// Without what only says again which file it is.
fn patch(rest: &str) -> String {
    let mut is_header = true;
    let lines = rest.lines().filter(|line| {
        is_header &= !line.starts_with("@@");
        let repeats = ["index ", "similarity index ", "rename to ", "--- ", "+++ "];
        !(is_header && repeats.iter().any(|start| line.starts_with(start)))
    });
    lines.collect::<Vec<_>>().join("\n")
}
