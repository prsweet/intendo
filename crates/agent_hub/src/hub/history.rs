//! Git and a search through old answers must never hold up the hub.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_files::{Fact, Memory};
use agent_hub_client::{History, LiteralChange, LiteralHistory, ProjectRecap, Request, RequestId};
use anyhow::{Context as _, Result, bail};

use super::{Answer, ClientId, Hub, Input};
use crate::core::{
    Caller,
    history::{Evidence, answer_files, append_answers},
};
use crate::facts::Facts;
use crate::git;
use crate::store::UnreadableAnswer;

pub(crate) struct Lookup {
    client: ClientId,
    call: u64,
    project: String,
    request: History,
    evidence: Evidence,
    answers: Result<Vec<Request>>,
    newer: BTreeSet<RequestId>,
    facts: String,
}

pub(crate) struct RecapLookup {
    client: ClientId,
    call: u64,
    project: String,
    since_ms: u64,
    result: Result<(Vec<Fact>, u64)>,
}

impl Hub {
    pub(super) fn lookup_recap(
        &mut self,
        client: ClientId,
        call: u64,
        caller: &Caller,
        request: ProjectRecap,
    ) -> Result<Answer> {
        let ProjectRecap {
            directory,
            since_ms,
        } = request;
        let (_, project) = self.core.place_of(caller, Some(&directory))?;
        let count = self
            .store
            .count_answers_since(project.id().to_owned(), since_ms);
        let inputs = self.inputs.clone();
        smol::spawn(async move {
            let root = project.root().to_owned();
            let result = smol::unblock(move || {
                let memory = super::files::project(&root)?
                    .memory_since(since_ms)
                    .context("reading project memory history")?;
                Ok((memory, count()?))
            })
            .await;
            let lookup = RecapLookup {
                client,
                call,
                project: project.id().to_owned(),
                since_ms,
                result,
            };
            if inputs.send(Input::Recap(lookup)).is_err() {
                log::debug!("the hub ended while reading the project recap");
            }
        })
        .detach();
        Ok(Answer::Later)
    }

    pub(super) fn answer_recap(&self, lookup: RecapLookup) {
        let reply = lookup.result.and_then(|(memory, answers)| {
            let recap = self
                .core
                .recap(&lookup.project, lookup.since_ms, memory, answers);
            Ok(serde_json::to_value(recap)?)
        });
        self.reply(lookup.client, lookup.call, reply);
    }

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
        if matches!(&request, History::Detail { id } if !id.starts_with("answer-")) {
            let reply = self.core.history(&project, &request, Evidence::None, known);
            return Ok(Answer::Now(serde_json::to_value(reply)?));
        }
        let needs_git = match &request {
            History::Line { .. } => true,
            History::Search { query } => {
                !query.chars().any(char::is_alphanumeric)
                    || self
                        .core
                        .history(&project, &request, Evidence::None, known)
                        .entries
                        .is_empty()
            }
            _ => false,
        };
        let search = self.store.read_answers(project.clone(), request.clone());
        let inputs = self.inputs.clone();
        smol::spawn(async move {
            let (evidence, answers) = smol::future::zip(
                async {
                    if needs_git {
                        read(&directory, &request).await
                    } else {
                        Evidence::None
                    }
                },
                smol::unblock(search),
            )
            .await;
            let newer = match &answers {
                Ok(answers) => newer_commits(&directory, answers).await,
                Err(_) => BTreeSet::new(),
            };
            let lookup = Lookup {
                client,
                call,
                project,
                request,
                evidence,
                answers,
                newer,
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
        let mut result = self.core.history(
            &lookup.project,
            &lookup.request,
            lookup.evidence,
            Facts::new(&lookup.facts, self.taken_out(&lookup.project)),
        );
        match lookup.answers {
            Ok(answers) => append_answers(&mut result, &lookup.request, &answers, &lookup.newer),
            Err(error) => {
                log::error!("reading past answers: {error:#}");
                if let Some(answer) = error.downcast_ref::<UnreadableAnswer>() {
                    result.text.push_str(&format!("\n{answer}"));
                } else {
                    result.text.push_str("\nCould not read past answers.");
                }
            }
        }
        self.reply(
            lookup.client,
            lookup.call,
            serde_json::to_value(result).map_err(Into::into),
        );
    }
}

async fn newer_commits(directory: &Path, answers: &[Request]) -> BTreeSet<RequestId> {
    let mut newer = BTreeSet::new();
    if !answers
        .iter()
        .any(|answer| answer_files(answer).next().is_some())
    {
        return newer;
    }
    let check = async {
        let root = checkout(directory).await;
        for answer in answers {
            let Some(at_ms) = answer.finished_ms else {
                continue;
            };
            let mut files = answer_files(answer).peekable();
            if files.peek().is_none() {
                continue;
            }
            let mut arguments = vec!["log", "-1", "--format=%ct", "HEAD", "--"];
            arguments.extend(files);
            match git::run(&root, &arguments).await {
                Ok(time)
                    if time
                        .trim()
                        .parse::<u64>()
                        .is_ok_and(|seconds| seconds > at_ms / 1000) =>
                {
                    newer.insert(answer.id);
                }
                Ok(_) => {}
                Err(error) => log::debug!("checking files cited in an answer: {error:#}"),
            }
        }
    };
    smol::future::race(check, async {
        #[expect(
            clippy::disallowed_methods,
            reason = "the standalone hub has no GPUI executor"
        )]
        smol::Timer::after(Duration::from_secs(8)).await;
        log::warn!("Git took too long checking files cited in answers");
    })
    .await;
    newer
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

#[cfg(test)]
mod tests {
    use super::*;
    use agent_hub_client::{HistoryAnswer, Outcome, Party, Sure};

    #[test]
    fn only_the_number_shows_the_whole_answer_and_a_newer_commit_is_flagged() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let run = |args: &[&str]| smol::block_on(git::run(root, args)).unwrap();
        run(&["init", "-q"]);
        std::fs::write(root.join("cited"), "new").unwrap();
        run(&["add", "cited"]);
        run(&[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.org",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "Change the file",
        ]);
        let party = |name: &str| Party {
            name: name.into(),
            address: None,
        };
        let answer = Request {
            id: RequestId(14),
            project: "one".into(),
            from: party("asker"),
            to: party("worker"),
            task: "Which file?".into(),
            asked_ms: 0,
            finished_ms: Some(1),
            outcome: Outcome::Answered {
                text: format!("Here\n{} END", "word ".repeat(80)),
                places: vec!["other".into(), "cited:12".into()],
                sure: Some(Sure::Proven),
            },
        };
        let mut later = answer.clone();
        later.id = RequestId(15);
        later.finished_ms = Some(4_000_000_000_000);
        let answers = [answer, later];
        let newer = smol::block_on(newer_commits(root, &answers));
        assert_eq!(newer, BTreeSet::from([RequestId(14)]));
        let mut result = HistoryAnswer {
            text: "Plans first".into(),
            entries: vec![],
            origin: None,
            literal: None,
        };
        append_answers(&mut result, &History::Recent {}, &answers, &newer);
        assert_eq!(result.text.lines().count(), 3);
        assert!(
            result
                .text
                .starts_with("Plans first\nanswer-14 · worker → asker · ")
        );
        assert!(
            result
                .text
                .contains("newer commit to a cited file · Here word")
        );
        assert!(!result.text.contains("END"));
        result.text.clear();
        let detail = History::Detail {
            id: "answer-14".into(),
        };
        append_answers(&mut result, &detail, &answers[..1], &newer);
        assert!(
            result
                .text
                .contains("END\nPlaces: other, cited:12\nSure: proven")
        );
    }
}
