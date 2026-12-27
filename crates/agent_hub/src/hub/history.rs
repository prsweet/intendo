//! Only a line or a literal needs Git. Its processes must never hold up the hub.
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_files::Memory;
use agent_hub_client::{History, HistoryAnswer, LiteralChange, LiteralHistory};
use anyhow::{Context as _, Result, bail};

use super::{Answer, ClientId, Hub, Input};
use crate::core::{Caller, history::Evidence};
use crate::facts::Facts;
use crate::git;

pub(crate) struct Lookup {
    client: ClientId,
    call: u64,
    project: String,
    request: History,
    evidence: Evidence,
    facts: String,
}

impl Hub {
    pub(super) fn lookup_history(
        &mut self,
        client: ClientId,
        call: u64,
        caller: &Caller,
        request: History,
    ) -> Result<Answer> {
        self.core.check_history(&request)?;
        let (project, directory, root) = self.core.history_place(caller)?;
        let facts = super::files::project(&root)?.memory(Memory::Project)?;
        let known = Facts::new(&facts, self.taken_out(&project));
        if let Some(reply) = from_plans(&self.core, &project, &request, known) {
            return Ok(Answer::Now(serde_json::to_value(reply)?));
        }
        let inputs = self.inputs.clone();
        smol::spawn(async move {
            let evidence = read(&directory, &request).await;
            let lookup = Lookup {
                client,
                call,
                project,
                request,
                evidence,
                facts,
            };
            if inputs.send(Input::History(Box::new(lookup))).is_err() {
                log::debug!("the hub ended while reading history");
            }
        })
        .detach();
        Ok(Answer::Later)
    }

    pub(super) fn answer_history(&self, lookup: Lookup) {
        let result = self.core.history(
            &lookup.project,
            &lookup.request,
            lookup.evidence,
            Facts::new(&lookup.facts, self.taken_out(&lookup.project)),
        );
        self.reply(
            lookup.client,
            lookup.call,
            serde_json::to_value(result).map_err(Into::into),
        );
    }
}

fn from_plans(
    core: &crate::core::Core,
    project: &str,
    request: &History,
    facts: Facts,
) -> Option<HistoryAnswer> {
    if matches!(request, History::Line { .. }) {
        return None;
    }
    let reply = core.history(project, request, Evidence::None, facts);
    if let History::Search { query } = request
        && (reply.entries.is_empty() || !query.chars().any(char::is_alphanumeric))
    {
        return None;
    }
    Some(reply)
}

async fn read(directory: &Path, request: &History) -> Evidence {
    let result = smol::future::race(
        async {
            let root = checkout(directory).await;
            match request {
                History::Line { file, line } => blame(&root, file, *line).await,
                History::Search { query } => literal(&root, query.trim()).await,
                _ => Ok(Evidence::None),
            }
        },
        async {
            #[expect(
                clippy::disallowed_methods,
                reason = "the standalone hub has no GPUI executor"
            )]
            smol::Timer::after(Duration::from_secs(8)).await;
            bail!("Git took too long. Try a more recent job by id.")
        },
    )
    .await;
    result.unwrap_or_else(|error| Evidence::Missing(format!("{error:#}")))
}

// A terminal can be in a subfolder of a linked worktree. Its HEAD can differ
// from the project's, but the path in the request is always relative to its root.
async fn checkout(directory: &Path) -> PathBuf {
    for parent in directory.ancestors() {
        if smol::fs::metadata(parent.join(".git")).await.is_ok() {
            return parent.to_owned();
        }
    }
    directory.to_owned()
}

async fn blame(root: &Path, file: &str, line: usize) -> Result<Evidence> {
    let out = git::command(root)
        .args([
            "blame",
            "--porcelain",
            "-L",
            &format!("{line},{line}"),
            "HEAD",
            "--",
            file,
        ])
        .output()
        .await
        .context("running git blame")?;
    if !out.status.success() {
        bail!(
            "Check the file and line against the committed HEAD. {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let reply = String::from_utf8_lossy(&out.stdout);
    let mut lines = reply.lines();
    let commit = lines
        .next()
        .and_then(|s| s.split_whitespace().next())
        .context("missing blame commit")?
        .to_owned();
    let subject = lines
        .find_map(|s| s.strip_prefix("summary "))
        .unwrap_or_default()
        .to_owned();
    let text = lines
        .find_map(|s| s.strip_prefix('\t'))
        .unwrap_or_default()
        .to_owned();
    Ok(Evidence::Line {
        commit,
        subject,
        text,
    })
}

async fn literal(root: &Path, query: &str) -> Result<Evidence> {
    let head = git::head(root).await?;
    let out = git::command(root)
        .args([
            "log",
            "--no-ext-diff",
            "--no-textconv",
            "--no-merges",
            "-5",
            "--format=%H %P",
            "-S",
            query,
            &head,
            "--",
        ])
        .output()
        .await
        .context("finding literal changes")?;
    if !out.status.success() {
        bail!(
            "Could not search revisions. {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let present = git::contains(root, &head, query).await?;
    let mut changes = Vec::new();
    for item in String::from_utf8_lossy(&out.stdout).lines() {
        let mut pair = item.split_whitespace();
        let commit = pair.next().context("missing commit in git log")?;
        let before = match pair.next() {
            Some(parent) => git::contains(root, parent, query).await?,
            None => false,
        };
        let after = git::contains(root, commit, query).await?;
        if before || after {
            changes.push(LiteralChange {
                commit: commit.to_owned(),
                before,
                after,
            });
        }
    }
    if !present && changes.is_empty() {
        return Ok(Evidence::None);
    }
    Ok(Evidence::Literal(LiteralHistory {
        head,
        present,
        changes,
    }))
}
