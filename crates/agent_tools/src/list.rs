//! `list`: who runs in which project, for the user. An agent asks with its tools instead,
//! which show it only its own project.

use agent_hub_client::{ClientKind, HubClient, HubLocation, ListRunning, RunningIn};
use anyhow::{Context as _, Result, bail};
use futures::executor::block_on;

use crate::tools::words;

pub fn run(arguments: &[String]) -> Result<()> {
    let as_json = match arguments {
        [] => false,
        [only] if only == "--json" => true,
        _ => bail!("usage: intendo-agents list [--json]"),
    };
    let projects = running()?;
    match as_json {
        true => println!("{}", serde_json::to_string_pretty(&projects)?),
        false => println!("{}", in_words(&projects)),
    }
    Ok(())
}

fn running() -> Result<Vec<RunningIn>> {
    let herdr_socket = hc_client::default_socket_path().context("Herdr has no socket path")?;
    let socket = HubLocation::for_herdr(herdr_socket)?.socket();
    // Not as the agent of this terminal: the hub would take it for one that can be asked.
    let caller = ClientKind::Assistant {
        name: "intendo-agents list".into(),
        directory: std::env::current_dir().context("finding the current folder")?,
    };
    // Looking starts nothing, so the hub is not started for it.
    let (hub, _events) =
        HubClient::connect(&socket, &caller).context("Intendo is not running, so nobody is")?;
    block_on(hub.call(ListRunning {}))
}

fn in_words(projects: &[RunningIn]) -> String {
    if projects.is_empty() {
        return "Nobody is running.".to_owned();
    }
    let projects = projects.iter().map(|project| {
        let agents = project.agents.iter();
        let agents = agents.map(|agent| format!("  {}", words::running(agent, false)));
        let agents = agents.collect::<Vec<_>>().join("\n");
        format!("{}\n{agents}", project.root.display())
    });
    projects.collect::<Vec<_>>().join("\n\n")
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{Agent, AgentStatus};

    use super::*;

    #[test]
    fn each_project_is_followed_by_who_runs_in_it() {
        let agent = |address: &str, name: &str, purpose: Option<&str>| Agent {
            address: address.into(),
            name: name.into(),
            cli: Some("codex".into()),
            purpose: purpose.map(str::to_owned),
            status: AgentStatus::Idle,
            ..Agent::default()
        };
        let projects = [
            RunningIn {
                root: "/projects/app".into(),
                agents: vec![
                    agent("t5", "bug fixer", Some("Fixes what others find")),
                    agent("t6", "t6", None),
                ],
            },
            RunningIn {
                root: "/projects/shop".into(),
                agents: vec![agent("t7", "t7", None)],
            },
        ];
        let expected = "/projects/app\n  bug fixer (t5, codex, idle): Fixes what others find\n  \
                        t6 (t6, codex, idle)\n\n/projects/shop\n  t7 (t7, codex, idle)";
        assert_eq!(in_words(&projects), expected);
        assert_eq!(in_words(&[]), "Nobody is running.");
    }
}
