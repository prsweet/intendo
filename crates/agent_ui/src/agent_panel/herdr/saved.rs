//! The agents and teams that are kept as files of the user: opening and removing
//! them, keeping a branch as a team, and the menu that has all this.

use std::path::Path;

use agent_files::{Home, ProjectFiles};
use agent_hub_client::{AgentChoice, Branch, SavedTeam};
use gpui::{DismissEvent, PromptLevel};
use workspace::ModalView;

use super::{
    form::{render_box, render_field, render_for_all_projects, text_field, text_of},
    new_agent::NewAgentModal,
    *,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Kept {
    Agent(String),
    Team(String),
}

impl Kept {
    pub(super) fn name(&self) -> &str {
        match self {
            Self::Agent(name) | Self::Team(name) => name,
        }
    }

    fn path(&self, files: &ProjectFiles) -> Result<PathBuf> {
        match self {
            Self::Agent(name) => files.agent_path(name),
            Self::Team(name) => files.team_path(name),
        }?
        .with_context(|| format!("The file of {} is not there any more", self.name()))
    }

    fn remove(&self, files: &ProjectFiles) -> Result<()> {
        match self {
            Self::Agent(name) => files.remove_agent(name),
            Self::Team(name) => files.remove_team(name),
        }
    }

    fn what_goes(&self) -> &'static str {
        match self {
            Self::Agent(_) => {
                "Its instructions and what it remembers of this project are deleted. \
                 Agents that run already are not stopped."
            }
            Self::Team(_) => "Its steps are deleted. The agents in it stay.",
        }
    }
}

/// Reads git and files, so not for the main thread.
pub(super) fn files_of(root: &Path) -> Result<ProjectFiles> {
    Home::find()?.project(root)
}

impl AgentPanel {
    /// `None` while no project is open.
    pub(super) fn project_files(&self, cx: &App) -> Option<Task<Result<ProjectFiles>>> {
        let root = root_of(&self.herdr.project.as_ref()?.agents, cx);
        Some(cx.background_spawn(async move { files_of(&root) }))
    }

    pub(super) fn open_kept(&mut self, kept: Kept, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = self.project_files(cx) else {
            return;
        };
        let path = cx.background_spawn(async move { kept.path(&files.await?) });
        self.open_file_at(path, window, cx);
    }

    pub(super) fn open_file_at(
        &self,
        path: Task<Result<PathBuf>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let path = path.await;
            this.update_in(cx, |this, window, cx| match path {
                Ok(path) => this.open_file(path, window, cx),
                Err(error) => this.show_agent_error(error, cx),
            })
        })
        .detach_and_log_err(cx);
    }

    fn remove_kept(&mut self, kept: Kept, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = self.project_files(cx) else {
            return;
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Remove {}?", kept.name()),
            Some(kept.what_goes()),
            &["Remove", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return anyhow::Ok(());
            }
            let removed = cx.background_spawn(async move { kept.remove(&files.await?) });
            if let Err(error) = removed.await {
                this.update(cx, |this, cx| this.show_agent_error(error, cx))?;
            }
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    }

    /// Everything that has no button of its own.
    pub(super) fn render_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let panel = cx.weak_entity();
        PopoverMenu::new("agents-menu")
            .trigger_with_tooltip(
                IconButton::new("agents-menu", IconName::Ellipsis)
                    .icon_size(IconSize::Small)
                    .tab_index(0_isize)
                    .aria_label("More"),
                Tooltip::text("More"),
            )
            .anchor(gpui::Anchor::TopRight)
            .menu(move |window, cx| {
                let panel = panel.upgrade()?;
                let menu = panel.update(cx, |panel, cx| panel.build_menu(window, cx));
                Some(menu)
            })
    }

    pub fn saved_agents_menu(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ContextMenu> {
        let agents = self
            .herdr
            .project_state(cx)
            .into_iter()
            .flat_map(|state| &state.saved)
            .map(|agent| Kept::Agent(agent.name.clone()))
            .collect::<Vec<_>>();
        let panel = cx.weak_entity();
        ContextMenu::build(window, cx, move |menu, _, _| {
            let menu = kept_entries(menu, &agents, &panel);
            menu.when(!agents.is_empty(), |menu| menu.separator())
                .entry("New agent…", None, move |window, cx| {
                    panel
                        .update(cx, |panel, cx| panel.describe_new_agent(window, cx))
                        .log_err();
                })
        })
    }

    fn build_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> Entity<ContextMenu> {
        let project = self.herdr.project_state(cx);
        let has_manager = project.is_some_and(|project| project.project_manager().is_some());
        let kept = project.map(|project| {
            let agents = project.saved.iter().map(|it| Kept::Agent(it.name.clone()));
            let teams = project.teams.iter().map(|it| Kept::Team(it.name.clone()));
            (agents.collect::<Vec<_>>(), teams.collect::<Vec<_>>())
        });
        let (agents, teams) = kept.unwrap_or_default();
        let team_of = match self.place(cx) {
            Place::Page(Page::Branch(plan, branch)) => self.branch(plan, &branch, cx),
            Place::Page(Page::Own) | Place::Manager => None,
        }
        .filter(|branch| !branch.steps.is_empty())
        .cloned();
        let panel = cx.weak_entity();
        let does = move |act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let panel = panel.clone();
            move |window: &mut Window, cx: &mut App| {
                panel
                    .update(cx, |panel, cx| act(panel, window, cx))
                    .log_err();
            }
        };
        let panel = cx.weak_entity();
        ContextMenu::build(window, cx, move |menu, _, _| {
            menu.entry("New agent…", None, does(Self::describe_new_agent))
                .entry(
                    "Start an agent…",
                    Some(StartAgent.boxed_clone()),
                    |window, cx| window.dispatch_action(StartAgent.boxed_clone(), cx),
                )
                .when_some(team_of, |menu, branch| {
                    let panel = panel.clone();
                    menu.entry("Save as team…", None, move |window, cx| {
                        panel
                            .update(cx, |panel, cx| {
                                panel.describe_new_team(branch.clone(), window, cx)
                            })
                            .log_err();
                    })
                })
                .separator()
                .entry("Planning notes", None, does(Self::open_planning_notes))
                .entry("Project memory", None, does(Self::open_project_memory))
                .when(has_manager, |menu| {
                    menu.entry(
                        "Start another project manager…",
                        None,
                        does(Self::begin_replacing_manager),
                    )
                })
                .when(!agents.is_empty() || !teams.is_empty(), |menu| {
                    menu.separator()
                })
                .map(|menu| add_kept(menu, "Saved agents", agents, &panel))
                .map(|menu| add_kept(menu, "Saved teams", teams, &panel))
        })
    }

    pub(super) fn describe_new_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_box(window, cx, NewAgentModal::new);
    }

    fn describe_new_team(&mut self, branch: Branch, window: &mut Window, cx: &mut Context<Self>) {
        self.open_box(window, cx, |_, agents, window, cx| {
            NewTeamModal::new(agents, branch, window, cx)
        });
    }

    /// Opens a box about the agents of this project.
    pub(super) fn open_box<M: ModalView>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        build: impl FnOnce(
            WeakEntity<AgentPanel>,
            Entity<ProjectAgents>,
            &mut Window,
            &mut Context<M>,
        ) -> M
        + 'static,
    ) {
        let Some(project) = &self.herdr.project else {
            return;
        };
        let agents = project.agents.clone();
        let panel = cx.weak_entity();
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    workspace
                        .toggle_modal(window, cx, |window, cx| build(panel, agents, window, cx));
                })
                .log_err();
        });
    }
}

fn add_kept(
    menu: ContextMenu,
    title: &'static str,
    all: Vec<Kept>,
    panel: &WeakEntity<AgentPanel>,
) -> ContextMenu {
    if all.is_empty() {
        return menu;
    }
    let panel = panel.clone();
    menu.submenu(title, move |menu, _, _| kept_entries(menu, &all, &panel))
}

fn kept_entries(menu: ContextMenu, all: &[Kept], panel: &WeakEntity<AgentPanel>) -> ContextMenu {
    all.iter().fold(menu, |menu, kept| {
        let kept = kept.clone();
        let panel = panel.clone();
        menu.submenu(kept.name().to_owned(), move |menu, _, _| {
            let does = |act: fn(&mut AgentPanel, Kept, &mut Window, &mut Context<AgentPanel>)| {
                let (kept, panel) = (kept.clone(), panel.clone());
                move |window: &mut Window, cx: &mut App| {
                    panel
                        .update(cx, |panel, cx| act(panel, kept.clone(), window, cx))
                        .log_err();
                }
            };
            menu.entry("Open file", None, does(AgentPanel::open_kept))
                .entry("Remove…", None, does(AgentPanel::remove_kept))
        })
    })
}

/// The steps of a branch as they were given out, for another time.
fn team_from(branch: &Branch, name: String, purpose: String, for_all_projects: bool) -> SavedTeam {
    let draft = branch.draft();
    // What was approved is saved since, and a team only says who.
    let by_name = |choice: AgentChoice| match choice {
        AgentChoice::New(agent) => AgentChoice::saved(agent.name),
        AgentChoice::Saved { .. } => choice,
    };
    let steps = draft.steps.into_iter().map(|mut step| {
        step.who = by_name(step.who);
        // A team can be used in another project.
        step.advice = None;
        step
    });
    SavedTeam {
        name,
        purpose,
        manager: draft.manager.map(by_name),
        steps: steps.collect(),
        limit: draft.limit,
        for_all_projects,
    }
}

struct NewTeamModal {
    agents: Entity<ProjectAgents>,
    branch: Branch,
    name: Entity<Editor>,
    purpose: Entity<Editor>,
    for_all_projects: bool,
    is_saving: bool,
    error: Option<SharedString>,
}

impl EventEmitter<DismissEvent> for NewTeamModal {}
impl ModalView for NewTeamModal {}

impl Focusable for NewTeamModal {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl NewTeamModal {
    fn new(
        agents: Entity<ProjectAgents>,
        branch: Branch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            agents,
            branch,
            name: text_field("tested-feature", window, cx),
            purpose: text_field("A feature with tests and a review", window, cx),
            for_all_projects: false,
            is_saving: false,
            error: None,
        }
    }

    fn save(&mut self, _: &menu::Confirm, _: &mut Window, cx: &mut Context<Self>) {
        let name = text_of(&self.name, cx);
        if name.is_empty() {
            self.error = Some("Give the team a name".into());
            cx.notify();
            return;
        }
        if self.is_saving {
            return;
        }
        let purpose = text_of(&self.purpose, cx);
        let team = team_from(&self.branch, name, purpose, self.for_all_projects);
        let root = root_of(&self.agents, cx);
        self.is_saving = true;
        self.error = None;
        let saved = cx.background_spawn(async move { files_of(&root)?.save_team(&team, false) });
        cx.spawn(async move |this, cx| {
            let saved = saved.await;
            this.update(cx, |this, cx| {
                match saved {
                    Ok(_) => cx.emit(DismissEvent),
                    Err(error) => {
                        this.is_saving = false;
                        this.error = Some(format!("{error:#}").into());
                    }
                }
                cx.notify();
            })
        })
        .detach_and_log_err(cx);
        cx.notify();
    }
}

/// The folder that the files of a project go by.
pub(super) fn root_of(agents: &Entity<ProjectAgents>, cx: &App) -> PathBuf {
    let agents = agents.read(cx);
    let root = agents.state().map(|state| state.root.as_path());
    root.unwrap_or(agents.directory()).to_path_buf()
}

impl Render for NewTeamModal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let fields = v_flex()
            .child(render_field("Name", &self.name, cx))
            .child(render_field("What it is good for", &self.purpose, cx))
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
        let save = Button::new("save-team", if self.is_saving { "Saving…" } else { "Save" })
            .tab_index(0_isize)
            .style(ButtonStyle::Filled)
            .disabled(self.is_saving)
            .on_click(cx.listener(|this, _, window, cx| this.save(&menu::Confirm, window, cx)));
        render_box("Save as team", fields, self.error.clone(), save, cx)
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .on_action(cx.listener(Self::save))
    }
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{NewAgent, StepDraft, StepId, StepKind};

    use super::{super::test_project::*, *};

    #[test]
    fn a_team_names_the_agents_that_were_saved_for_its_branch() {
        let mut project = project_with_branches(&["api"]);
        let branch = &mut project.plans[0].branches[0];
        let new = NewAgent {
            name: "worker".into(),
            cli: "claude".into(),
            model: Some("opus".into()),
            effort: None,
            instructions: "Work.".into(),
            why: "Nobody else can".into(),
        };
        let mut draft = branch.draft();
        draft.steps = vec![StepDraft {
            id: StepId("code".into()),
            title: "Code".into(),
            task: "Write it".into(),
            advice: Some(agent_hub_client::Advice::Answer(
                agent_hub_client::RequestId(17),
            )),
            who: AgentChoice::New(new),
            kind: StepKind::Read,
            after: Vec::new(),
        }];
        *branch = Branch::new(draft);
        let team = team_from(branch, "feature".into(), "Features".into(), true);
        assert_eq!(team.steps.len(), 1);
        assert_eq!(team.steps[0].advice, None);
        assert!(matches!(
            &team.steps[0].who,
            AgentChoice::Saved { name, model: None, .. } if name == "worker"
        ));
        assert!(team.for_all_projects);
    }
}
