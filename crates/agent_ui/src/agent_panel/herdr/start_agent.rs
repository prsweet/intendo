//! The box that starts an agent on a task: who, what, and if wanted on which
//! computer and after whom.

use std::rc::Rc;

use agent_hub_client::{AgentChoice, AgentProgram, Role, StartAgent as Start};
use agent_picker::{AgentOptions, AgentPicker};
use gpui::DismissEvent;
use hc_terminal::Machine;
use ui::IconPosition;
use workspace::ModalView;

use super::{
    form::{labelled, render_box, render_field, text_area, text_field, text_of},
    running::running_agent_title,
    start::{default_choice, program_of},
    *,
};

/// An agent that is working, which another one can be started after.
#[derive(Clone, Debug, PartialEq)]
struct Busy {
    address: String,
    title: SharedString,
}

#[derive(Clone, Debug, PartialEq)]
enum RunsOn {
    Here,
    Machine(String),
    NewMachine,
}

/// What was filled in.
#[derive(Clone, Debug)]
struct Filled {
    who: Option<AgentChoice>,
    /// Any other command line, instead of an agent.
    command: String,
    task: String,
    folder: Option<PathBuf>,
    machine: Option<String>,
    after: Option<String>,
}

impl Filled {
    fn start(self) -> Result<Start> {
        let (program, name) = match (self.command.is_empty(), self.who) {
            (false, _) => (AgentProgram::Command(self.command), None),
            (true, Some(who)) => {
                let name = match &who {
                    AgentChoice::Saved { name, .. } => Some(name.clone()),
                    AgentChoice::New(_) => None,
                };
                (program_of(who), name)
            }
            (true, None) => anyhow::bail!("Choose an agent, or write a command to run"),
        };
        Ok(Start {
            directory: self.folder,
            program,
            name,
            message: (!self.task.is_empty()).then_some(self.task),
            after: self.after,
            machine: self.machine,
            ..Start::default()
        })
    }
}

pub(super) struct StartAgentModal {
    panel: WeakEntity<AgentPanel>,
    agents: Entity<ProjectAgents>,
    folder: Option<PathBuf>,
    /// What the user chose, before that the first CLI that is suited.
    chosen: Option<AgentChoice>,
    task: Entity<Editor>,
    shows_more: bool,
    command: Entity<Editor>,
    machines: Vec<Machine>,
    runs_on: RunsOn,
    ssh_target: Entity<Editor>,
    remote_folder: Entity<Editor>,
    busy: Vec<Busy>,
    after: Option<Busy>,
    is_starting: bool,
    error: Option<SharedString>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<DismissEvent> for StartAgentModal {}
impl ModalView for StartAgentModal {}

impl Focusable for StartAgentModal {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.task.focus_handle(cx)
    }
}

impl StartAgentModal {
    pub(super) fn open(
        workspace: &mut Workspace,
        _: &StartAgent,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let Some(panel) = workspace.panel::<AgentPanel>(cx) else {
            return;
        };
        if !panel.read(cx).offers_agents(cx) {
            // Without terminals that last, an agent is a chat.
            window.dispatch_action(NewThread.boxed_clone(), cx);
            return;
        }
        let folder = panel
            .read(cx)
            .terminal_working_directory(Some(workspace), cx);
        panel.update(cx, |panel, cx| {
            panel.open_box(window, cx, |panel, agents, window, cx| {
                Self::new(panel, agents, folder, window, cx)
            })
        });
    }

    fn new(
        panel: WeakEntity<AgentPanel>,
        agents: Entity<ProjectAgents>,
        folder: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let machines = hc_terminal::machines(cx);
        cx.spawn(async move |this, cx| {
            let machines = machines.await?;
            this.update(cx, |this, cx| {
                this.machines = machines;
                cx.notify();
            })
        })
        .detach_and_log_err(cx);
        let command = text_field("aider --model deepseek", window, cx);
        Self {
            panel,
            folder,
            chosen: None,
            task: text_area("What should it do?", window, cx),
            shows_more: false,
            machines: Vec::new(),
            runs_on: RunsOn::Here,
            ssh_target: text_field("user@host", window, cx),
            remote_folder: text_field("/srv/app", window, cx),
            busy: busy_agents(cx),
            after: None,
            is_starting: false,
            error: None,
            _subscriptions: [
                cx.observe(&agents, |_, _, cx| cx.notify()),
                // Whoever was chosen is not asked once there is a command.
                cx.observe(&command, |_, _, cx| cx.notify()),
            ],
            agents,
            command,
        }
    }

    fn who(&self, cx: &App) -> Option<AgentChoice> {
        let default = || default_choice(self.agents.read(cx).state()?);
        self.chosen.clone().or_else(default)
    }

    fn filled(&self, cx: &App) -> Filled {
        let (machine, folder) = match &self.runs_on {
            RunsOn::Machine(machine) => {
                let folder = text_of(&self.remote_folder, cx);
                let folder = (!folder.is_empty()).then(|| folder.into());
                (Some(machine.clone()), folder)
            }
            RunsOn::Here | RunsOn::NewMachine => (None, self.folder.clone()),
        };
        Filled {
            who: self.who(cx),
            command: text_of(&self.command, cx),
            task: text_of(&self.task, cx),
            folder,
            machine,
            after: self.after.as_ref().map(|busy| busy.address.clone()),
        }
    }

    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_starting {
            return;
        }
        self.error = None;
        let started = match &self.runs_on {
            RunsOn::NewMachine => {
                let target = text_of(&self.ssh_target, cx);
                self.panel
                    .update(cx, |panel, cx| panel.add_machine(&target, window, cx))
            }
            RunsOn::Here | RunsOn::Machine(_) => self.filled(cx).start().and_then(|start| {
                self.panel
                    .update(cx, |panel, cx| panel.launch(start, window, cx))
            }),
        };
        self.is_starting = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let started = async { started?.await }.await;
            this.update(cx, |this, cx| {
                match started {
                    Ok(()) => cx.emit(DismissEvent),
                    Err(error) => {
                        this.is_starting = false;
                        this.error = Some(format!("{error:#}").into());
                    }
                }
                cx.notify();
            })
        })
        .detach_and_log_err(cx);
    }

    fn render_who(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.agents.read(cx).state();
        let (Some(state), Some(who)) = (state, self.who(cx)) else {
            let missing = match state {
                None => "Looking for agents…",
                Some(_) => "No command line agent is installed",
            };
            return Label::new(missing)
                .size(LabelSize::Small)
                .color(Color::Muted)
                .into_any_element();
        };
        let has_command = !self.command.read(cx).is_empty(cx);
        let this = cx.weak_entity();
        AgentPicker::new(
            "start-agent-who",
            Role::Solo,
            who,
            Rc::new(AgentOptions::of(state)),
            move |choice, _, cx| {
                this.update(cx, |this, cx| {
                    this.chosen = Some(choice);
                    cx.notify();
                })
                .log_err();
            },
        )
        .tab_index(0)
        .disabled(has_command)
        .into_any_element()
    }

    fn render_options<T: Clone + PartialEq + 'static>(
        label: &'static str,
        options: Vec<(SharedString, T)>,
        selected: &T,
        select: fn(&mut Self, T),
        cx: &mut Context<Self>,
    ) -> Div {
        let text = options
            .iter()
            .find(|(_, value)| value == selected)
            .map(|(text, _)| text.clone())
            .unwrap_or_else(|| label.into());
        let selected = selected.clone();
        let modal = cx.weak_entity();
        let menu = PopoverMenu::new(label)
            .full_width(true)
            .trigger(
                Button::new(label, text)
                    .truncate(true)
                    .tab_index(0_isize)
                    .label_size(LabelSize::Small)
                    .style(ButtonStyle::Outlined)
                    .end_icon(Icon::new(IconName::ChevronDown).size(IconSize::XSmall)),
            )
            .menu(move |window, cx| {
                Some(ContextMenu::build(window, cx, |menu, _, _| {
                    options.iter().fold(menu, |menu, (text, value)| {
                        let (modal, value) = (modal.clone(), value.clone());
                        let is_selected = value == selected;
                        menu.toggleable_entry(
                            text.clone(),
                            is_selected,
                            IconPosition::Start,
                            None,
                            move |_, cx| {
                                modal
                                    .update(cx, |this, cx| {
                                        select(this, value.clone());
                                        this.error = None;
                                        cx.notify();
                                    })
                                    .log_err();
                            },
                        )
                    })
                }))
            });
        labelled(label, menu)
    }

    fn render_runs_on(&self, cx: &mut Context<Self>) -> Div {
        let machines = self.machines.iter().map(|machine| {
            let label = match machine.state.as_str() {
                "connected" | "" => machine.name.clone(),
                state => format!("{} ({})", machine.name, state.replace('_', " ")),
            };
            (label.into(), RunsOn::Machine(machine.name.clone()))
        });
        let options = [("This computer".into(), RunsOn::Here)]
            .into_iter()
            .chain(machines)
            .chain([("Add a machine…".into(), RunsOn::NewMachine)])
            .collect();
        let select = |this: &mut Self, runs_on| this.runs_on = runs_on;
        Self::render_options("Computer", options, &self.runs_on, select, cx)
    }

    fn render_after(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.busy.iter();
        let busy = busy.map(|busy| {
            let label = format!("After {}", busy.title);
            (label.into(), Some(busy.clone()))
        });
        let options = [("Now".into(), None)].into_iter().chain(busy).collect();
        let select = |this: &mut Self, after| this.after = after;
        Self::render_options("When", options, &self.after, select, cx)
    }
}

fn busy_agents(cx: &App) -> Vec<Busy> {
    let Some(terminals) = HcTerminals::try_global(cx) else {
        return Vec::new();
    };
    let terminals = terminals.read(cx);
    let records = terminals.records();
    records
        .filter(|record| terminals.is_busy(&record.address) == Some(true))
        .map(|record| Busy {
            address: record.address.clone(),
            title: running_agent_title(record, cx),
        })
        .sorted_by(|a, b| a.title.cmp(&b.title))
        .collect()
}

impl Render for StartAgentModal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_adding_machine = self.runs_on == RunsOn::NewMachine;
        let more = v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(self.render_runs_on(cx))
                    .when(!is_adding_machine, |row| row.child(self.render_after(cx))),
            )
            .when(matches!(self.runs_on, RunsOn::Machine(_)), |this| {
                this.child(render_field("Folder there", &self.remote_folder, cx))
            })
            .map(|this| match is_adding_machine {
                true => this.child(render_field("SSH address", &self.ssh_target, cx)),
                false => this.child(render_field(
                    "Another command instead of an agent",
                    &self.command,
                    cx,
                )),
            });
        let fields = v_flex()
            .when(!is_adding_machine, |this| {
                this.child(render_field("Task", &self.task, cx))
                    .child(labelled("Agent", h_flex().child(self.render_who(cx))))
            })
            .child(
                h_flex().child(
                    Button::new("more", if self.shows_more { "Less" } else { "More" })
                        .tab_index(0_isize)
                        .label_size(LabelSize::Small)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.shows_more = !this.shows_more;
                            cx.notify();
                        })),
                ),
            )
            .when(self.shows_more, |this| this.child(more));
        let start = match (self.is_starting, is_adding_machine) {
            (true, _) => "Starting…",
            (false, true) => "Add machine",
            (false, false) => "Start",
        };
        let start = Button::new("start", start)
            .tab_index(0_isize)
            .style(ButtonStyle::Filled)
            .disabled(self.is_starting)
            .on_click(cx.listener(|this, _, window, cx| this.confirm(&menu::Confirm, window, cx)));
        render_box("Start an agent", fields, self.error.clone(), start, cx)
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .on_action(cx.listener(Self::confirm))
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::{super::test_project::*, *};

    fn filled(who: Option<AgentChoice>) -> Filled {
        Filled {
            who,
            command: String::new(),
            task: "Fix the login".into(),
            folder: Some("/project".into()),
            machine: None,
            after: Some("t7".into()),
        }
    }

    #[test]
    fn a_saved_agent_keeps_its_name_and_a_command_stands_alone() {
        let who = AgentChoice::Saved {
            name: "reviewer".into(),
            model: None,
            effort: None,
        };
        let start = filled(Some(who.clone())).start().unwrap();
        assert_eq!(start.name.as_deref(), Some("reviewer"));
        assert_eq!(start.program, AgentProgram::Agent(who.clone()));
        assert_eq!(start.message.as_deref(), Some("Fix the login"));
        assert_eq!(start.after.as_deref(), Some("t7"));

        let command = Filled {
            command: "ollama run llama3".into(),
            task: String::new(),
            ..filled(Some(who))
        };
        let start = command.start().unwrap();
        assert_eq!(
            start.program,
            AgentProgram::Command("ollama run llama3".into())
        );
        assert_eq!((start.name, start.message), (None, None));

        assert!(filled(None).start().is_err());
    }

    #[gpui::test]
    async fn the_task_is_typed_first_and_an_error_stays_in_the_box(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let mut state = project_with_branches(&[]);
        state.clis = vec![installed("claude", &[Role::Solo])];
        test.set(state, &mut cx);
        test.panel.update_in(&mut cx, |panel, window, cx| {
            panel.open_box(window, cx, |panel, agents, window, cx| {
                StartAgentModal::new(panel, agents, None, window, cx)
            });
        });
        cx.run_until_parked();
        let modal = test.modal::<StartAgentModal>(&mut cx);
        cx.simulate_input("Write tests");
        modal.update_in(&mut cx, |modal, window, cx| {
            assert_eq!(modal.filled(cx).task, "Write tests");
            modal.confirm(&menu::Confirm, window, cx);
            assert!(modal.is_starting);
        });
        cx.run_until_parked();
        modal.read_with(&cx, |modal, _| {
            assert!(!modal.is_starting);
            let error = modal.error.clone().unwrap_or_default();
            assert!(error.contains("hc socket"), "{error}");
        });
    }
}
