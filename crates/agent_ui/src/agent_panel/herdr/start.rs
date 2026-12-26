//! Starting an agent. The hub starts it in Herdr and gives it its task, so it
//! goes on when this window closes. Here it only gets a tile.

use std::collections::BTreeMap;

use agent_hub_client::{AgentChoice, AgentProgram, NewAgent, Role, StartAgent};
use hc_terminal::Placement;
use task::ShellKind;

use super::*;

/// What an agent of the user's own runs on if they choose nothing else.
pub(super) fn default_choice(project: &ProjectState) -> Option<AgentChoice> {
    let mut clis = project.clis.iter();
    let cli = clis.find(|cli| cli.roles.contains(&Role::Solo))?;
    Some(AgentChoice::New(NewAgent {
        name: cli.id.clone(),
        cli: cli.id.clone(),
        model: None,
        effort: None,
        instructions: String::new(),
        why: String::new(),
    }))
}

/// A CLI that was only picked for once is not kept as an agent.
pub(super) fn program_of(choice: AgentChoice) -> AgentProgram {
    match choice {
        AgentChoice::Saved { .. } => AgentProgram::Agent(choice),
        AgentChoice::New(agent) => AgentProgram::Cli {
            id: agent.cli,
            model: agent.model,
            effort: agent.effort,
        },
    }
}

impl AgentPanel {
    /// Starts an agent and shows it. Fails if it could not be started.
    pub(super) fn launch(
        &mut self,
        mut start: StartAgent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let terminal_id = TerminalId::new();
        let title = start.name.clone().map(SharedString::from);
        start.labels.insert(
            hc_terminal::KEY_LABEL.to_owned(),
            terminal_id.to_key_string(),
        );
        let placement = start.machine.clone().map(|machine| Placement {
            machine,
            directory: start
                .directory
                .as_ref()
                .map(|directory| directory.to_string_lossy().into_owned()),
        });
        let environment = match &start.machine {
            // This machine's environment means nothing over there.
            Some(_) => Task::ready(BTreeMap::new()),
            None => self.program_environment(start.directory.as_deref(), cx),
        };
        let working_directory = start.directory.clone().filter(|_| start.machine.is_none());
        cx.spawn_in(window, async move |this, cx| {
            start.environment = environment.await;
            cx.update(|_, cx| agent_hub_store::call(start, cx))?.await?;
            this.update_in(cx, |this, window, cx| {
                if let Some(placement) = placement {
                    hc_terminal::place(terminal_id.to_key_string(), placement, cx);
                }
                this.show_started(terminal_id, title, working_directory, window, cx)
            })
        })
    }

    /// Adds a machine in a tile, where ssh can ask for a password and `hc` for
    /// leave to install itself.
    pub(super) fn add_machine(
        &mut self,
        target: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let (line, title) = match add_machine_line(target) {
            Ok(line) => (line, format!("Add {}", target.trim())),
            Err(error) => return Task::ready(Err(error)),
        };
        let terminal_id = TerminalId::new();
        let working_directory = self.terminal_working_directory(None, cx);
        let environment = self.program_environment(working_directory.as_deref(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let environment = environment.await;
            let command = hc_terminal::CommandLine {
                line,
                working_directory: working_directory.clone(),
                environment,
                labels: BTreeMap::new(),
            };
            cx.update(|_, cx| hc_terminal::run(terminal_id.to_key_string(), command, cx))?
                .await?;
            this.update_in(cx, |this, window, cx| {
                this.show_started(
                    terminal_id,
                    Some(title.into()),
                    working_directory,
                    window,
                    cx,
                )
            })
        })
    }

    /// Opens the tile of a program that was started under the key of `terminal_id`.
    fn show_started(
        &mut self,
        terminal_id: TerminalId,
        title: Option<SharedString>,
        working_directory: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_last_created_entry_kind_from_user_action(AgentPanelEntryKind::Terminal, cx);
        self.spawn_terminal(
            terminal_id,
            working_directory,
            title,
            None,
            None,
            true,
            true,
            false,
            AgentThreadSource::AgentPanel,
            window,
            cx,
        );
    }

    /// What a terminal in `directory` would have, direnv included.
    pub(super) fn program_environment(
        &self,
        directory: Option<&std::path::Path>,
        cx: &mut Context<Self>,
    ) -> Task<BTreeMap<String, String>> {
        let environment = self.project.read(cx).environment().clone();
        let environment = environment.update(cx, |environment, cx| match directory {
            Some(directory) => environment.directory_environment(directory.into(), cx),
            None => environment.default_environment(cx),
        });
        let settings = TerminalSettings::get_global(cx).env.clone();
        cx.background_spawn(async move {
            let mut environment = environment.await.unwrap_or_default();
            environment.extend(settings);
            // An editor started from Herdr would pass on whose child it is.
            environment.retain(|name, _| !name.starts_with("HC_") && name != "SHLVL");
            environment.into_iter().collect()
        })
    }
}

fn add_machine_line(target: &str) -> Result<String> {
    let target = target.trim();
    anyhow::ensure!(
        !target.is_empty() && !target.starts_with('-'),
        "Write how ssh reaches it, such as user@host"
    );
    let target = ShellKind::Posix
        .try_quote(target)
        .context("This address can't be used")?;
    Ok(with_shell_after(&format!("hc machine add {target}")))
}

/// A shell stays, so that what went wrong can be read and tried again.
pub(super) fn with_shell_after(command: &str) -> String {
    format!("{command}; {SHELL}")
}

/// The user's own.
pub(super) const SHELL: &str = "exec \"${SHELL:-/bin/sh}\"";

#[cfg(test)]
mod tests {
    use super::{super::test_project::*, *};

    #[test]
    fn an_agent_runs_on_what_was_picked() {
        let mut project = project_with_branches(&[]);
        assert_eq!(default_choice(&project), None);
        project.clis = vec![
            installed("reader", &[Role::Reader]),
            installed("claude", &[Role::Solo]),
        ];
        let Some(AgentChoice::New(picked)) = default_choice(&project) else {
            panic!("the first one that is suited");
        };
        let picked = AgentChoice::New(NewAgent {
            model: Some("opus".into()),
            effort: Some("high".into()),
            ..picked
        });
        let on_opus = AgentProgram::Cli {
            id: "claude".into(),
            model: Some("opus".into()),
            effort: Some("high".into()),
        };
        assert_eq!(program_of(picked), on_opus);

        let saved = AgentChoice::Saved {
            name: "reviewer".into(),
            model: Some("opus".into()),
            effort: None,
            why: None,
        };
        assert_eq!(program_of(saved.clone()), AgentProgram::Agent(saved));
    }

    #[test]
    fn a_machine_address_is_never_taken_for_an_option() {
        for (target, start) in [
            (" user@host ", "hc machine add user@host; "),
            ("a;b", "hc machine add 'a;b'; "),
        ] {
            let line = add_machine_line(target).unwrap();
            assert!(line.starts_with(start), "{line}");
        }
        for wrong in ["", "--via=sh"] {
            assert!(add_machine_line(wrong).is_err());
        }
    }
}
