use std::collections::VecDeque;
use std::ffi::OsStr;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use futures::io::{AsyncBufReadExt as _, BufReader};
use smol::channel::Receiver;
use smol::lock::Semaphore;
use util::command::new_std_command;
use util::process::Child;

const LIMIT: Duration = Duration::from_secs(15 * 60);
const LINES: usize = 200;
const STOP_TRIES: usize = 100;
/// One check often keeps all cores busy. With many at once none ends in time, and the
/// user can't work beside them.
const AT_ONCE: usize = 2;

/// What a shell knows without looking for a program.
const BUILT_IN: &[&str] = &[
    ".", ":", "!", "[", "[[", "{", "case", "cd", "command", "echo", "eval", "exec", "exit",
    "export", "false", "for", "if", "printf", "pwd", "read", "set", "source", "test", "trap",
    "true", "ulimit", "umask", "unset", "until", "wait", "while",
];

/// The first word of `command` if a shell in `root` with this `PATH` would find
/// nothing to run under it. What can't be told without a shell is let through.
pub fn missing_program(root: &Path, command: &str, path: &OsStr) -> Option<String> {
    let word = command
        .split_whitespace()
        .find(|word| !is_assignment(word))?
        .trim_end_matches([';', '&', '|', ')']);
    if word.is_empty() || word.starts_with(['(', '$', '"', '\'', '`']) || BUILT_IN.contains(&word) {
        return None;
    }
    let is_found = match word.contains('/') {
        // A script of the project may only be written by the step.
        true => !Path::new(word).is_absolute() || root.join(word).exists(),
        false => std::env::split_paths(path).any(|folder| folder.join(word).is_file()),
    };
    (!is_found).then(|| word.to_owned())
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|it| it.is_alphanumeric() || it == '_')
    })
}

/// Runs checks, a few at a time. The others wait for their turn.
#[derive(Clone)]
pub struct Checks {
    places: Arc<Semaphore>,
}

impl Checks {
    pub fn new() -> Self {
        Self {
            places: Arc::new(Semaphore::new(AT_ONCE)),
        }
    }

    /// `stopped` ends the check once its sender is dropped, also while it waits.
    pub async fn run(
        &self,
        directory: &Path,
        command: &str,
        stopped: Option<Receiver<()>>,
    ) -> Result<()> {
        let place = async { Ok(self.places.acquire().await) };
        let _place = smol::future::race(place, until_stopped(stopped.clone())).await?;
        run_with_limit(directory, command, LIMIT, stopped).await
    }
}

async fn until_stopped<T>(stopped: Option<Receiver<()>>) -> Result<T> {
    match stopped {
        // Nothing is ever sent: it ends when the sender is dropped.
        Some(stopped) => match stopped.recv().await {
            Ok(()) | Err(_) => bail!("the check was stopped"),
        },
        None => smol::future::pending().await,
    }
}

async fn run_with_limit(
    directory: &Path,
    command: &str,
    limit: Duration,
    stopped: Option<Receiver<()>>,
) -> Result<()> {
    let mut shell = new_std_command("/bin/sh");
    // Merge before reading so the tail retains the order of diagnostics.
    shell
        .current_dir(directory)
        .arg("-c")
        .arg(format!("exec 2>&1\n{command}"));
    let mut child = Child::spawn(shell, Stdio::null(), Stdio::piped(), Stdio::null())
        .context("starting the check")?;
    let mut output = BufReader::new(child.stdout.take().context("reading check output")?);
    let mut lines = VecDeque::new();
    let mut fine = 0;
    let result = smol::future::race(
        async {
            loop {
                let mut line = Vec::new();
                if output.read_until(b'\n', &mut line).await? == 0 {
                    break;
                }
                let line = String::from_utf8_lossy(&line).into_owned();
                if is_fine(&line) {
                    fine += 1;
                    continue;
                }
                if lines.len() == LINES {
                    lines.pop_front();
                }
                lines.push_back(line);
            }
            child.status().await.context("waiting for the check")
        },
        smol::future::race(
            async {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "the standalone hub has no GPUI executor"
                )]
                smol::Timer::after(limit).await;
                bail!("the check timed out after {} seconds", limit.as_secs())
            },
            until_stopped(stopped),
        ),
    )
    .await;
    let reason = match result {
        Ok(status) if status.success() => return Ok(()),
        Ok(status) => status.to_string(),
        Err(error) => {
            stop(&mut child).await?;
            format!("{error:#}")
        }
    };
    let mut tail = lines.into_iter().collect::<String>();
    if fine > 0 {
        tail.push_str(&format!("({fine} lines about what passed are left out)"));
    }
    bail!("{command} failed ({reason})\n{tail}")
}

/// Ends the check and everything that it started.
async fn stop(check: &mut Child) -> Result<()> {
    check.kill().context("stopping the check")?;
    check
        .status()
        .await
        .context("waiting for the check to stop")?;
    // macOS misses a program that is only just being started when its group is stopped. It
    // would go on alone, with a whole core if it wants, so the group is stopped until it is empty.
    let group = check.id() as libc::pid_t;
    for _ in 0..STOP_TRIES {
        // SAFETY: this only sends a signal.
        if unsafe { libc::killpg(group, libc::SIGKILL) } != 0 {
            return Ok(());
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "the standalone hub has no GPUI executor"
        )]
        smol::Timer::after(Duration::from_millis(5)).await;
    }
    log::warn!("something that the check in group {group} started can't be stopped");
    Ok(())
}

/// Hundreds of tests can pass beside the one that fails, and whoever repairs it reads and
/// pays for each line with every request that follows.
///
/// Only what a test runner is known to print counts: what failed can end with "ok" as well.
fn is_fine(line: &str) -> bool {
    let line = line.trim();
    let mut words = line.split_whitespace();
    let (Some(first), Some(second)) = (words.next(), words.next()) else {
        return false;
    };
    match first {
        "✓" | "✔" | "√" => true,
        // cargo nextest gives the time, jest the file.
        "PASS" => second.starts_with('[') || second.contains('/'),
        // The Test Anything Protocol.
        "ok" => second.parse::<u32>().is_ok(),
        _ if first.contains("::") => second == "PASSED",
        _ => first.starts_with("test") && line.ends_with(" ... ok"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_has_to_start_with_something_that_can_run() {
        let root = tempfile::tempdir().unwrap();
        let path = OsStr::new("/bin:/usr/bin");
        let missing = |command| missing_program(root.path(), command, path);
        for command in [
            "true",
            "ls -l",
            "A=1 B=2 ls",
            "cd sub && ls",
            "./scripts/check.sh",
            "scripts/check.sh;",
            "/bin/sh -c 'exit 0'",
            "(ls)",
            "$TOOL test",
        ] {
            assert_eq!(missing(command), None, "{command}");
        }
        assert_eq!(missing("Run the tests for it"), Some("Run".into()));
        assert_eq!(missing("A=1 nosuchprogram x"), Some("nosuchprogram".into()));
        assert_eq!(missing("/no/such/tool"), Some("/no/such/tool".into()));
    }

    #[test]
    fn checks_run_in_the_step_folder_and_keep_the_last_200_lines() {
        let directory = tempfile::tempdir().unwrap();
        smol::block_on(async {
            let checks = Checks::new();
            let run = async |command| checks.run(directory.path(), command, None).await;
            run("touch marker").await.unwrap();
            assert!(directory.path().join("marker").exists());
            let error = run("i=0; while [ $i -lt 201 ]; do echo line-$i; i=$((i+1)); done; echo last >&2; exit 2").await.unwrap_err().to_string();
            let lines = error.lines().skip(1).collect::<Vec<_>>();
            assert_eq!(lines.len(), 200);
            assert_eq!(lines[0], "line-2");
            assert_eq!(lines[199], "last");
        });
    }

    #[test]
    fn what_passed_does_not_crowd_out_what_failed() {
        let directory = tempfile::tempdir().unwrap();
        let command = "echo 'assertion failed: 1 == 2'; i=0; while [ $i -lt 300 ]; do \
                       echo \"test t$i ... ok\"; i=$((i+1)); done; exit 1";
        let checks = Checks::new();
        let error = smol::block_on(checks.run(directory.path(), command, None)).unwrap_err();
        let error = error.to_string();
        let printed = error.lines().skip(1).collect::<Vec<_>>();
        assert_eq!(
            printed,
            [
                "assertion failed: 1 == 2",
                "(300 lines about what passed are left out)"
            ]
        );
        for fine in [
            "test shop::adds ... ok",
            "test_adds (shop.Shop.test_adds) ... ok",
            "ok 1 - adds",
            "  ✓ adds (2 ms)",
            "PASS [   0.010s] shop adds",
            "PASS src/shop.test.js",
            "shop.py::test_adds PASSED [ 10%]",
        ] {
            assert!(is_fine(fine), "{fine}");
        }
        for told in [
            "not ok 2 - adds",
            "adds ... not ok",
            "test adds ... FAILED",
            "test result: ok. 3 passed; 1 failed",
            "the books are not ok",
            "not ok 1 - response should be ok",
            "AssertionError: expected status ok",
            "ok was expected",
            "PASS is not set",
            "",
        ] {
            assert!(!is_fine(told), "{told}");
        }
    }

    #[test]
    fn a_check_waits_for_its_turn_and_can_be_stopped_while_it_does() {
        let directory = tempfile::tempdir().unwrap();
        let checks = Checks::new();
        smol::block_on(async {
            let places = [checks.places.acquire().await, checks.places.acquire().await];
            let (stop, stopped) = smol::channel::bounded(1);
            drop(stop);
            let waits = checks.run(directory.path(), "touch marker", Some(stopped));
            assert!(waits.await.unwrap_err().to_string().contains("was stopped"));
            assert!(!directory.path().join("marker").exists());

            drop(places);
            let runs = checks.run(directory.path(), "touch marker", None);
            runs.await.unwrap();
            assert!(directory.path().join("marker").exists());
        });
    }

    #[test]
    fn a_timeout_stops_the_group_even_when_a_child_holds_the_pipe() {
        let directory = tempfile::tempdir().unwrap();
        let error = smol::block_on(run_with_limit(
            directory.path(),
            "(while :; do :; done) & wait",
            Duration::ZERO,
            None,
        ))
        .unwrap_err();
        assert!(error.to_string().contains("timed out"));
    }

    #[test]
    fn a_program_that_is_only_just_being_started_is_stopped_too() {
        smol::block_on(async {
            for run in 0..40 {
                let mut shell = new_std_command("/bin/sh");
                shell.arg("-c").arg("sleep 20 & sleep 20 & wait");
                let mut check =
                    Child::spawn(shell, Stdio::null(), Stdio::null(), Stdio::null()).unwrap();
                // The moment in which it is started differs from one Mac to the next.
                std::thread::sleep(Duration::from_micros(run * 100));
                stop(&mut check).await.unwrap();
                let group = check.id() as libc::pid_t;
                assert_ne!(unsafe { libc::killpg(group, 0) }, 0, "run {run}");
            }
        });
    }
}
