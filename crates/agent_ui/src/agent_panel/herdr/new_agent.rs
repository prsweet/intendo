//! The box to describe an agent that is kept and can be started again and again.

use std::rc::Rc;

use agent_files::{AgentFile, Program};
use agent_hub_client::{AgentChoice, AgentProgram, NewAgent, Role, StartAgent};
use agent_picker::{AgentOptions, AgentPicker};
use gpui::DismissEvent;
use workspace::ModalView;

use super::{
    form::{
        labelled, render_box, render_field, render_for_all_projects, text_area, text_field, text_of,
    },
    saved::{files_of, root_of},
    start::default_choice,
    *,
};

/// What happens to an agent once it is described.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Then {
    Keep,
    KeepAndStart,
}

pub(super) struct NewAgentModal {
    panel: WeakEntity<AgentPanel>,
    agents: Entity<ProjectAgents>,
    name: Entity<Editor>,
    purpose: Entity<Editor>,
    instructions: Entity<Editor>,
    /// What the user chose, before that the first CLI that is suited.
    chosen: Option<NewAgent>,
    for_all_projects: bool,
    is_saving: bool,
    error: Option<SharedString>,
}

impl EventEmitter<DismissEvent> for NewAgentModal {}
impl ModalView for NewAgentModal {}

impl Focusable for NewAgentModal {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl NewAgentModal {
    pub(super) fn new(
        panel: WeakEntity<AgentPanel>,
        agents: Entity<ProjectAgents>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&agents, |_, _, cx| cx.notify()).detach();
        Self {
            panel,
            agents,
            name: text_field("reviewer", window, cx),
            purpose: text_field("Looks for bugs and missing tests", window, cx),
            instructions: text_area("Who it is and how it works, for every task", window, cx),
            chosen: None,
            for_all_projects: false,
            is_saving: false,
            error: None,
        }
    }

    fn runs_on(&self, cx: &App) -> Option<NewAgent> {
        let state = self.agents.read(cx).state()?;
        let default = || match default_choice(state)? {
            AgentChoice::New(agent) => Some(agent),
            AgentChoice::Saved { .. } => None,
        };
        self.chosen.clone().or_else(default)
    }

    fn described(&self, cx: &App) -> Result<AgentFile> {
        let name = text_of(&self.name, cx);
        anyhow::ensure!(!name.is_empty(), "Give the agent a name");
        let runs_on = self.runs_on(cx).context("Choose what it runs on")?;
        Ok(AgentFile {
            name,
            description: text_of(&self.purpose, cx),
            program: Program::Cli {
                id: runs_on.cli,
                model: runs_on.model,
                effort: runs_on.effort,
            },
            instructions: text_of(&self.instructions, cx),
            for_all_projects: self.for_all_projects,
        })
    }

    fn save(&mut self, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saving {
            return;
        }
        let agent = match self.described(cx) {
            Ok(agent) => agent,
            Err(error) => {
                self.error = Some(error.to_string().into());
                cx.notify();
                return;
            }
        };
        self.is_saving = true;
        self.error = None;
        cx.notify();
        let root = root_of(&self.agents, cx);
        let saved = cx.background_spawn(async move {
            let path = files_of(&root)?.save_agent(&agent, false)?;
            // It is called by its folder from now on.
            let folder = path.parent().and_then(|folder| folder.file_name());
            let name = folder.context("the agent has no folder")?;
            anyhow::Ok(name.to_string_lossy().into_owned())
        });
        cx.spawn_in(window, async move |this, cx| {
            let saved = saved.await;
            this.update_in(cx, |this, window, cx| {
                match saved {
                    Ok(name) => {
                        this.agents
                            .update(cx, |agents, _| agents.begin_saving(&name));
                        cx.emit(DismissEvent);
                        if then == Then::KeepAndStart {
                            this.start(name, window, cx);
                        }
                    }
                    Err(error) => {
                        this.is_saving = false;
                        this.error = Some(format!("{error:#}").into());
                    }
                }
                cx.notify();
            })
        })
        .detach_and_log_err(cx);
    }

    fn start(&self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let start = StartAgent {
            directory: Some(self.agents.read(cx).directory().to_path_buf()),
            program: AgentProgram::Agent(AgentChoice::Saved {
                name: name.clone(),
                model: None,
                effort: None,
            }),
            name: Some(name),
            ..StartAgent::default()
        };
        let started = self
            .panel
            .update(cx, |panel, cx| panel.launch(start, window, cx));
        let panel = self.panel.clone();
        cx.spawn(async move |_, cx| {
            if let Err(error) = started?.await {
                // The box is gone, and the agent is kept.
                panel.update(cx, |panel, cx| panel.show_agent_error(error, cx))?;
            }
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    }

    fn render_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.agents.read(cx).state();
        let (Some(state), Some(runs_on)) = (state, self.runs_on(cx)) else {
            return Label::new("No command line agent is installed")
                .size(LabelSize::Small)
                .color(Color::Muted)
                .into_any_element();
        };
        let this = cx.weak_entity();
        AgentPicker::new(
            "new-agent-runs-on",
            Role::Solo,
            AgentChoice::New(runs_on),
            Rc::new(AgentOptions::of(state)),
            move |choice, _, cx| {
                if let AgentChoice::New(agent) = choice {
                    this.update(cx, |this, cx| {
                        this.chosen = Some(agent);
                        cx.notify();
                    })
                    .log_err();
                }
            },
        )
        .without_saved()
        .tab_index(0)
        .into_any_element()
    }
}

impl Render for NewAgentModal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let fields = v_flex()
            .child(render_field("Name", &self.name, cx))
            .child(render_field("What it is for", &self.purpose, cx))
            .child(labelled("Runs on", h_flex().child(self.render_picker(cx))))
            .child(render_field("Instructions", &self.instructions, cx))
            .child(render_for_all_projects(
                self.for_all_projects,
                move |for_all_projects, _, cx| {
                    this.update(cx, |this, cx| {
                        this.for_all_projects = for_all_projects;
                        cx.notify();
                    })
                    .log_err();
                },
            ));
        let save = if self.is_saving { "Saving…" } else { "Save" };
        let buttons = h_flex()
            .gap_2()
            .child(
                Button::new("save-and-start", "Save and start")
                    .tab_index(0_isize)
                    .disabled(self.is_saving)
                    .on_click(
                        cx.listener(|this, _, window, cx| {
                            this.save(Then::KeepAndStart, window, cx)
                        }),
                    ),
            )
            .child(
                Button::new("save", save)
                    .tab_index(0_isize)
                    .style(ButtonStyle::Filled)
                    .disabled(self.is_saving)
                    .on_click(cx.listener(|this, _, window, cx| this.save(Then::Keep, window, cx))),
            );
        render_box("New agent", fields, self.error.clone(), buttons, cx)
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .on_action(
                cx.listener(|this, _: &menu::Confirm, window, cx| {
                    this.save(Then::Keep, window, cx)
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::{super::test_project::*, *};

    #[gpui::test]
    async fn a_new_agent_is_what_the_user_described(cx: &mut TestAppContext) {
        let (test, mut cx) = TestPanel::open(cx).await;
        let mut state = project_with_branches(&[]);
        state.clis = vec![
            installed("reader", &[Role::Reader]),
            installed("claude", &[Role::Solo]),
        ];
        test.set(state, &mut cx);
        test.panel.update_in(&mut cx, |panel, window, cx| {
            panel.describe_new_agent(window, cx);
        });
        cx.run_until_parked();
        let modal = test.modal::<NewAgentModal>(&mut cx);
        modal.read_with(&cx, |modal, cx| {
            assert_eq!(
                modal.described(cx).unwrap_err().to_string(),
                "Give the agent a name"
            );
        });

        cx.simulate_input("Reviewer");
        modal.update_in(&mut cx, |modal, window, cx| {
            modal.purpose.update(cx, |editor, cx| {
                editor.set_text("Finds bugs", window, cx);
            });
            modal.for_all_projects = true;
            let described = modal.described(cx).unwrap();
            assert_eq!(described.name, "Reviewer");
            assert_eq!(described.description, "Finds bugs");
            assert!(described.for_all_projects);
            let on_claude = Program::Cli {
                id: "claude".into(),
                model: None,
                effort: None,
            };
            assert_eq!(described.program, on_claude);

            modal.chosen = Some(NewAgent {
                model: Some("opus".into()),
                effort: Some("high".into()),
                ..modal.runs_on(cx).unwrap()
            });
            let on_opus = Program::Cli {
                id: "claude".into(),
                model: Some("opus".into()),
                effort: Some("high".into()),
            };
            assert_eq!(modal.described(cx).unwrap().program, on_opus);
        });
    }
}
