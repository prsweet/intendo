//! Agents that run, whoever started them: what to call them, stopping them,
//! labelling them, and giving them files on their own machine.

use gpui::DismissEvent;
use hc_terminal::{HcTerminals, TerminalRecord};
use ui::{AgentThreadStatus, Modal, ModalFooter, ModalHeader, Section};
use workspace::ModalView;

use super::*;

/// Whether an agent runs in this terminal, rather than a plain program or shell.
pub fn is_agent(record: &TerminalRecord) -> bool {
    record.status.is_some() || agent_cli(record).is_some()
}

fn agent_cli(record: &TerminalRecord) -> Option<&'static agent_launch::AgentCli> {
    let foreground = record.foreground.as_ref()?;
    // A CLI written in a script language runs as `node /path/to/codex`.
    [Some(&foreground.name), foreground.argv.get(1)]
        .into_iter()
        .flatten()
        .find_map(|command| agent_launch::agent_for_command(command))
}

/// What to call a program in `hc`: the name it was given, else what it is about.
pub fn running_agent_title(record: &TerminalRecord, cx: &App) -> SharedString {
    if let Some(terminal_id) =
        HcTerminals::key_of(record).and_then(|key| TerminalId::from_key_string(key).ok())
        && let Some(store) = TerminalThreadMetadataStore::try_global(cx)
        && let Some(metadata) = store.read(cx).entry(terminal_id)
    {
        return metadata.display_title();
    }
    let title = record
        .title
        .trim_start_matches(|character: char| !character.is_alphanumeric())
        .trim();
    record
        .name
        .as_deref()
        .filter(|name| !name.is_empty())
        .or(Some(title).filter(|title| !title.is_empty()))
        .or_else(|| agent_cli(record).map(|cli| cli.name))
        .or_else(|| {
            let foreground = record.foreground.as_ref()?;
            Some(foreground.name.as_str()).filter(|name| !name.is_empty())
        })
        .unwrap_or(&record.address)
        .to_owned()
        .into()
}

pub fn running_agent_status(record: &TerminalRecord) -> AgentThreadStatus {
    match record.status.as_deref() {
        Some("working") => AgentThreadStatus::Running,
        Some("blocked") => AgentThreadStatus::WaitingForConfirmation,
        Some("error") => AgentThreadStatus::Error,
        _ => AgentThreadStatus::default(),
    }
}

/// Reads `pr=12, area=login`.
fn parse_labels(text: &str) -> Result<Vec<(String, String)>> {
    text.split(',')
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(|label| {
            let (name, value) = label
                .split_once('=')
                .with_context(|| format!("Write {label} as name=value"))?;
            let (name, value) = (name.trim(), value.trim());
            anyhow::ensure!(
                !name.is_empty() && !value.is_empty(),
                "Write {label} as name=value"
            );
            anyhow::ensure!(
                !name.starts_with("intendo."),
                "Names starting with intendo. are taken"
            );
            Ok((name.to_owned(), value.to_owned()))
        })
        .collect()
}

fn labels_text(labels: &[(String, String)]) -> String {
    labels
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .join(", ")
}

/// How far an agent is that belongs on screen and has no terminal here.
impl AgentPanel {
    pub(super) fn stop_agent(&mut self, terminal_id: TerminalId, cx: &mut Context<Self>) {
        let stopped = hc_terminal::interrupt(terminal_id.to_key_string(), cx);
        cx.spawn(async move |this, cx| {
            if let Err(error) = stopped.await {
                this.update(cx, |this, cx| this.show_agent_error(error, cx))?;
            }
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    }

    pub(super) fn machine_of(&self, terminal_id: TerminalId, cx: &App) -> Option<SharedString> {
        let terminals = HcTerminals::try_global(cx)?;
        let machine = terminals.read(cx).machine(&terminal_id.to_key_string())?;
        Some(machine.to_owned().into())
    }

    /// Copies files to the machine an agent runs on and types where they landed.
    /// Returns whether that was needed.
    pub(in crate::agent_panel) fn send_files_to_machine(
        &mut self,
        terminal_id: TerminalId,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.machine_of(terminal_id, cx).is_none() {
            return false;
        }
        let uploads = paths
            .iter()
            .map(|path| hc_terminal::put_file(terminal_id.to_key_string(), path.clone(), cx))
            .collect::<Vec<_>>();
        cx.spawn_in(window, async move |this, cx| {
            let mut sent = Vec::new();
            let mut failed = None;
            for upload in uploads {
                match upload.await {
                    Ok(path) => sent.push(PathBuf::from(path)),
                    Err(error) => failed = Some(error),
                }
            }
            this.update_in(cx, |this, window, cx| {
                if !sent.is_empty()
                    && let Some(terminal) = this.terminals.get(&terminal_id)
                {
                    let view = terminal.view.clone();
                    view.update(cx, |view, cx| view.add_paths_to_terminal(&sent, window, cx));
                }
                if let Some(error) = failed {
                    this.show_agent_error(error, cx);
                }
            })
        })
        .detach_and_log_err(cx);
        true
    }
}

/// Edits the labels of an agent, which `hc ls --label` filters by.
pub fn edit_agent_labels(
    terminal_id: TerminalId,
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    workspace.toggle_modal(window, cx, |window, cx| {
        LabelsModal::new(terminal_id, window, cx)
    });
}

struct LabelsModal {
    terminal_id: TerminalId,
    labels: Entity<Editor>,
    error: Option<SharedString>,
}

impl EventEmitter<DismissEvent> for LabelsModal {}
impl ModalView for LabelsModal {}

impl Focusable for LabelsModal {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.labels.focus_handle(cx)
    }
}

impl LabelsModal {
    fn new(terminal_id: TerminalId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let current = HcTerminals::try_global(cx)
            .map(|terminals| terminals.read(cx).labels(&terminal_id.to_key_string()))
            .unwrap_or_default();
        let labels = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text("pr=12, area=login", window, cx);
            editor.set_text(labels_text(&current), window, cx);
            editor
        });
        Self {
            terminal_id,
            labels,
            error: None,
        }
    }

    fn confirm(&mut self, _: &menu::Confirm, _: &mut Window, cx: &mut Context<Self>) {
        let labels = match parse_labels(&self.labels.read(cx).text(cx)) {
            Ok(labels) => labels,
            Err(error) => {
                self.error = Some(error.to_string().into());
                cx.notify();
                return;
            }
        };
        let saved = hc_terminal::set_labels(self.terminal_id.to_key_string(), labels, cx);
        cx.spawn(async move |this, cx| {
            let saved = saved.await;
            this.update(cx, |this, cx| match saved {
                Ok(()) => cx.emit(DismissEvent),
                Err(error) => {
                    this.error = Some(format!("{error:#}").into());
                    cx.notify();
                }
            })
        })
        .detach_and_log_err(cx);
    }
}

impl Render for LabelsModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .key_context("LabelsModal")
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .on_action(cx.listener(Self::confirm))
            .elevation_3(cx)
            .w(rems(28.))
            .child(
                Modal::new("agent-labels", None)
                    .header(ModalHeader::new().headline("Labels"))
                    .section(
                        Section::new().child(
                            v_flex()
                                .w_full()
                                .gap_2()
                                .child(
                                    div()
                                        .w_full()
                                        .px_2()
                                        .py_1()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(cx.theme().colors().border)
                                        .bg(cx.theme().colors().editor_background)
                                        .child(self.labels.clone()),
                                )
                                .when_some(self.error.clone(), |this, error| {
                                    this.child(
                                        Label::new(error)
                                            .size(LabelSize::Small)
                                            .color(Color::Error),
                                    )
                                }),
                        ),
                    )
                    .footer(
                        ModalFooter::new().end_slot(
                            Button::new("save-labels", "Save labels")
                                .style(ButtonStyle::Filled)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm(&menu::Confirm, window, cx)
                                })),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_read_as_they_are_shown() {
        let labels = parse_labels(" pr=12 , area = login,").unwrap();
        assert_eq!(labels_text(&labels), "pr=12, area=login");
        assert!(parse_labels("").unwrap().is_empty());
        for wrong in ["urgent", "=12", "pr=", "intendo.terminal=1"] {
            assert!(parse_labels(wrong).is_err(), "{wrong}");
        }
    }
}
