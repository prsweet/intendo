use fs::FakeFs;
use gpui::{
    Action, AppContext as _, EventEmitter, FocusHandle, Focusable, TestAppContext,
    VisualTestContext,
};
use project::Project;
use settings::SettingsStore;
use workspace::{
    Panel,
    dock::{DockPosition, PanelEvent},
};

use super::*;

struct Agents {
    focus: FocusHandle,
    zoomed: bool,
}

impl EventEmitter<PanelEvent> for Agents {}

impl Focusable for Agents {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Agents {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.focus)
    }
}

impl Panel for Agents {
    fn persistent_name() -> &'static str {
        "AgentPanel"
    }

    fn panel_key() -> &'static str {
        Self::persistent_name()
    }

    fn position(&self, _: &Window, _: &App) -> DockPosition {
        DockPosition::Right
    }

    fn position_is_valid(&self, position: DockPosition) -> bool {
        position == DockPosition::Right
    }

    fn set_position(&mut self, _: DockPosition, _: &mut Window, _: &mut Context<Self>) {}

    fn default_size(&self, _: &Window, _: &App) -> Pixels {
        px(300.)
    }

    fn icon(&self, _: &Window, _: &App) -> Option<ui::IconName> {
        None
    }

    fn icon_tooltip(&self, _: &Window, _: &App) -> Option<&'static str> {
        None
    }

    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ToggleMode)
    }

    fn activation_priority(&self) -> u32 {
        0
    }

    fn is_zoomed(&self, _: &Window, _: &App) -> bool {
        self.zoomed
    }

    fn set_zoomed(&mut self, zoomed: bool, _: &mut Window, cx: &mut Context<Self>) {
        self.zoomed = zoomed;
        cx.notify();
    }
}

async fn project(cx: &mut TestAppContext) -> Entity<Project> {
    cx.update(|cx| {
        let settings = SettingsStore::test(cx);
        cx.set_global(settings);
        theme_settings::init(theme::LoadThemes::JustBase, cx);
        editor::init(cx);
        init(cx);
    });
    Project::test(FakeFs::new(cx.executor()), [], cx).await
}

fn window_for(
    project: Entity<Project>,
    cx: &mut TestAppContext,
) -> (
    Entity<MultiWorkspace>,
    Entity<Workspace>,
    &mut VisualTestContext,
) {
    let (root, cx) = cx.add_window_view(|window, cx| MultiWorkspace::test_new(project, window, cx));
    let workspace = root.read_with(cx, |multi, _| multi.workspace().clone());
    (root, workspace, cx)
}

fn add_agents(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Entity<Agents> {
    let panel = workspace.update_in(cx, |workspace, window, cx| {
        let panel = cx.new(|cx| Agents {
            focus: cx.focus_handle(),
            zoomed: false,
        });
        workspace.add_panel(panel.clone(), window, cx);
        panel
    });
    cx.run_until_parked();
    panel
}

fn switch(workspace: &Entity<Workspace>, mode: Mode, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |workspace, window, cx| {
        set_mode(workspace, mode, window, cx);
    });
    cx.run_until_parked();
}

fn check_mode(root: &Entity<MultiWorkspace>, expected: Option<Mode>, cx: &VisualTestContext) {
    root.read_with(cx, |multi, cx| {
        let workspace = multi.workspace().read(cx);
        assert_eq!(Mode::current(workspace, cx), expected);
        assert_eq!(
            workspace.zoomed_item().is_some(),
            expected == Some(Mode::Ai)
        );
        assert_eq!(multi.sidebar_open(), expected == Some(Mode::Ai));
    });
}

#[gpui::test]
async fn every_mode_is_reachable_from_every_other(cx: &mut TestAppContext) {
    let (root, workspace, cx) = window_for(project(cx).await, cx);
    add_agents(&workspace, cx);
    for from in [Mode::Ai, Mode::Editor] {
        for to in [Mode::Ai, Mode::Editor] {
            switch(&workspace, from, cx);
            switch(&workspace, to, cx);
            check_mode(&root, Some(to), cx);
        }
    }
}

#[gpui::test]
async fn opening_and_closing_the_dock_still_works_after_hiding_the_title(cx: &mut TestAppContext) {
    let (root, workspace, cx) = window_for(project(cx).await, cx);
    add_agents(&workspace, cx);
    workspace.update_in(cx, |workspace, window, cx| {
        let switcher = cx.new(|cx| ModeSwitcher::new(workspace, window, cx));
        workspace.set_titlebar_item(switcher.into(), window, cx);
    });
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.clear_titlebar_item(window, cx)
    });
    cx.run_until_parked();
    for mode in [Mode::Ai, Mode::Editor] {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.toggle_dock(DockPosition::Right, window, cx);
        });
        cx.run_until_parked();
        check_mode(&root, Some(mode), cx);
    }
}

#[gpui::test]
async fn two_windows_on_one_project_have_independent_modes(cx: &mut TestAppContext) {
    let project = project(cx).await;
    let mut other = cx.clone();
    let (first, first_workspace, first_window) = window_for(project.clone(), cx);
    // A second test_new would register another WorkspaceStore on the same client.
    let app_state =
        first_workspace.read_with(first_window, |workspace, _| workspace.app_state().clone());
    let (second, second_window) = other.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| Workspace::new(None, project, app_state, window, cx));
        let multi = MultiWorkspace::new(workspace, window, cx);
        multi.focus_active_workspace(window, cx);
        multi
    });
    let second_workspace = second.read_with(second_window, |multi, _| multi.workspace().clone());
    add_agents(&first_workspace, first_window);
    add_agents(&second_workspace, second_window);
    switch(&first_workspace, Mode::Ai, first_window);
    check_mode(&first, Some(Mode::Ai), first_window);
    check_mode(&second, Some(Mode::Editor), second_window);
    switch(&second_workspace, Mode::Ai, second_window);
    switch(&first_workspace, Mode::Editor, first_window);
    check_mode(&second, Some(Mode::Ai), second_window);
    check_mode(&first, Some(Mode::Editor), first_window);
}

#[gpui::test]
async fn the_agent_list_follows_the_active_workspace_in_one_window(cx: &mut TestAppContext) {
    let first_project = project(cx).await;
    let second_project = Project::test(FakeFs::new(cx.executor()), [], cx).await;
    let (root, first, cx) = window_for(first_project, cx);
    add_agents(&first, cx);
    switch(&first, Mode::Ai, cx);
    check_mode(&root, Some(Mode::Ai), cx);
    let second = root.update_in(cx, |multi, window, cx| {
        multi.test_add_workspace(second_project, window, cx)
    });
    add_agents(&second, cx);
    check_mode(&root, Some(Mode::Editor), cx);
    root.update_in(cx, |multi, window, cx| {
        multi.activate(first, None, window, cx)
    });
    cx.run_until_parked();
    check_mode(&root, Some(Mode::Ai), cx);
}

fn restore_ai(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |workspace, window, cx| {
        let mut saved = workspace.capture_dock_state(window, cx);
        saved.right.active_panel = Some(Agents::persistent_name().into());
        saved.right.visible = true;
        saved.right.zoom = true;
        workspace.set_dock_structure(saved, window, cx);
        window.focus(&workspace.active_pane().read(cx).focus_handle(cx), cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
async fn restoring_ai_keeps_the_panel_when_the_editor_takes_focus(cx: &mut TestAppContext) {
    let (root, workspace, cx) = window_for(project(cx).await, cx);
    add_agents(&workspace, cx);
    restore_ai(&workspace, cx);
    check_mode(&root, Some(Mode::Ai), cx);
}

#[gpui::test]
async fn a_restored_ai_window_focuses_the_panel_when_it_arrives(cx: &mut TestAppContext) {
    let (root, workspace, cx) = window_for(project(cx).await, cx);
    restore_ai(&workspace, cx);
    let panel = add_agents(&workspace, cx);
    check_mode(&root, Some(Mode::Ai), cx);
    panel.update_in(cx, |panel, window, _| {
        assert!(panel.focus.is_focused(window))
    });
}

#[gpui::test]
async fn no_panel_leaves_the_window_alone_and_unloading_it_closes_the_agent_list(
    cx: &mut TestAppContext,
) {
    let (root, workspace, cx) = window_for(project(cx).await, cx);
    switch(&workspace, Mode::Ai, cx);
    check_mode(&root, None, cx);
    let panel = add_agents(&workspace, cx);
    check_mode(&root, Some(Mode::Editor), cx);
    switch(&workspace, Mode::Ai, cx);
    check_mode(&root, Some(Mode::Ai), cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.remove_panel(&panel, window, cx)
    });
    cx.run_until_parked();
    check_mode(&root, None, cx);
}

#[gpui::test]
async fn leaving_ai_keeps_the_sidebar_the_user_had_opened(cx: &mut TestAppContext) {
    let (root, workspace, cx) = window_for(project(cx).await, cx);
    add_agents(&workspace, cx);
    root.update(cx, |multi, cx| multi.open_sidebar(cx));
    switch(&workspace, Mode::Ai, cx);
    switch(&workspace, Mode::Editor, cx);
    root.read_with(cx, |multi, _| assert!(multi.sidebar_open()));
}
