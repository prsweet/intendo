//! What a command line agent offers, from the CLI itself: its models, and how much
//! of the user's limits is left. None of the questions uses any tokens.

use std::ffi::OsStr;

use agent_hub_client::{Account, Model};
use anyhow::{Context as _, Result, bail};
use smol::future::FutureExt as _;
use smol::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use util::command::{Stdio, new_command};

use crate::{AgentCli, CLI_TIMEOUT, cli_output};

/// What is known about a CLI once it was asked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offer {
    pub models: Vec<Model>,
    /// `None` if it can't say.
    pub account: Option<Account>,
}

/// One start of a CLI that answers and ends.
pub(crate) struct Question {
    pub(crate) arguments: &'static [&'static str],
    /// What it is told on its input, for one that speaks in lines.
    pub(crate) input: Option<Input>,
    /// Adds what it printed to what is known.
    pub(crate) read: fn(&str, &mut Offer) -> Result<()>,
}

pub(crate) struct Input {
    pub(crate) text: &'static str,
    /// Whether this line is the last one that is waited for. It does not end by
    /// itself.
    pub(crate) is_last: fn(&str) -> bool,
}

/// Asks the CLI, which can take several seconds. What it could not say is left out,
/// and it is an error only if it said nothing.
pub async fn offer(cli: &AgentCli, search_path: &OsStr) -> Result<Offer> {
    let questions = cli.recipe.questions();
    if questions.is_empty() {
        bail!("{} has nothing to ask it by", cli.name);
    }
    let mut offer = Offer::default();
    let mut problems = Vec::new();
    for question in questions {
        let answered = async {
            let output = ask(cli, question, search_path).await?;
            (question.read)(&output, &mut offer)
        };
        if let Err(error) = answered.await {
            problems.push(format!("{error:#}"));
        }
    }
    if offer == Offer::default() {
        bail!("asking {}: {}", cli.name, problems.join("; "));
    }
    for problem in problems {
        log::info!("asking {}: {problem}", cli.name);
    }
    Ok(offer)
}

async fn ask(cli: &AgentCli, question: &Question, search_path: &OsStr) -> Result<String> {
    let words = question.arguments.join(" ");
    converse(cli, question, search_path)
        .await
        .with_context(|| format!("`{} {words}`", cli.program))
}

async fn converse(cli: &AgentCli, question: &Question, search_path: &OsStr) -> Result<String> {
    let mut command = new_command(cli.program);
    command
        .env("PATH", search_path)
        .args(question.arguments)
        // Not in a project, whose settings it would read.
        .current_dir(std::env::temp_dir());
    let Some(input) = &question.input else {
        let output = cli_output(&mut command, CLI_TIMEOUT).await?;
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr);
            bail!("it failed: {}", said.trim());
        }
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    };
    exchange(command, input)
        .or(crate::output::late(CLI_TIMEOUT))
        .await
}

async fn exchange(mut command: util::command::Command, input: &Input) -> Result<String> {
    let mut process = command
        .kill_on_drop(true)
        .stdout(Stdio::piped())
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    // Open until the end: some stop when nobody can say anything more.
    let mut writer = process.stdin.take().context("it takes no input")?;
    let reader = process.stdout.take().context("it prints nothing")?;
    writer.write_all(input.text.as_bytes()).await?;
    writer.flush().await?;
    let mut reader = BufReader::new(reader);
    let mut output = String::new();
    loop {
        // `read_line` wants an empty string every time.
        let mut line = String::new();
        let is_end = reader.read_line(&mut line).await? == 0;
        output.push_str(&line);
        if is_end || (input.is_last)(&line) {
            return Ok(output);
        }
    }
}

/// `count` of minutes as people say it.
pub(crate) fn span_in_words(minutes: u64) -> String {
    match minutes {
        10_080 => "week".into(),
        1_440 => "day".into(),
        minutes if minutes.is_multiple_of(1_440) => format!("{} days", minutes / 1_440),
        60 => "hour".into(),
        minutes if minutes.is_multiple_of(60) => format!("{} hours", minutes / 60),
        minutes => format!("{minutes} minutes"),
    }
}

/// How much is used, rounded so that a limit is only full when it is.
pub(crate) fn percent(used: f64) -> u8 {
    used.clamp(0., 100.) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn every_line_of_an_answer_is_read() {
        let echo = AgentCli {
            program: "cat",
            ..crate::known_agents()[0]
        };
        let question = Question {
            arguments: &[],
            input: Some(Input {
                text: "models\nlimits\nmore\n",
                is_last: |line| line == "limits\n",
            }),
            read: |_, _| Ok(()),
        };
        let path = std::env::var_os("PATH").unwrap_or_default();
        let answer = smol::block_on(ask(&echo, &question, &path)).unwrap();
        assert_eq!(answer, "models\nlimits\n");
    }

    /// With `cargo test -p agent_launch installed_clis -- --ignored --nocapture`.
    #[test]
    #[ignore = "asks the command line agents that are installed here"]
    fn the_installed_clis_say_what_they_offer() {
        let search_path = std::env::var_os("PATH").unwrap_or_default();
        for cli in crate::installed(&search_path) {
            if !cli.recipe.questions().is_empty() {
                let search_path = search_path.clone();
                let offer =
                    smol::block_on(smol::spawn(async move { offer(&cli, &search_path).await }));
                println!("{}: {offer:#?}", cli.name);
            }
        }
    }
}
