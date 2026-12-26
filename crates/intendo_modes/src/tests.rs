use fs::FakeFs;
use gpui::{AppContext as _, TestAppContext, VisualTestContext};
use project::Project;
use settings::SettingsStore;
use workspace::{
    MultiWorkspace,
    dock::{DockPosition, test::TestPanel},
};

use super::*;

const TEST_PANEL: &str = "TestPanel";

async fn workspace_with_panel(
    cx: &mut TestAppContext,
) -> (
    Entity<Workspace>,
    Entity<ModeSwitcher>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        let settings_store = SettingsStore::test(cx);
        cx.set_global(settings_store);
        theme_settings::init(theme::LoadThemes::JustBase, cx);
        editor::init(cx);
    });
    let project = Project::test(FakeFs::new(cx.executor()), [], cx).await;
    let (multi_workspace, cx) =
        cx.add_window_view(|window, cx| MultiWorkspace::test_new(project, window, cx));
    let workspace = multi_workspace.read_with(cx, |multi, _| multi.workspace().clone());
    let switcher = workspace.update_in(cx, |workspace, window, cx| {
        let panel = cx.new(|cx| TestPanel::new(DockPosition::Right, 100, cx));
        workspace.add_panel(panel, window, cx);
        cx.new(|cx| ModeSwitcher::for_panel(workspace, TEST_PANEL, window, cx))
    });
    cx.run_until_parked();
    (workspace, switcher, cx)
}

fn switch(workspace: &Entity<Workspace>, mode: Mode, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |workspace, window, cx| {
        set_mode_for_panel(workspace, TEST_PANEL, mode, window, cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
async fn test_every_mode_is_reachable_from_every_other(cx: &mut TestAppContext) {
    let (workspace, switcher, cx) = workspace_with_panel(cx).await;
    let modes = [Mode::Ai, Mode::Editor];
    for from in modes {
        for to in modes {
            switch(&workspace, from, cx);
            switch(&workspace, to, cx);
            assert_eq!(
                switcher.read_with(cx, |switcher, _| switcher.mode),
                Some(to),
                "switching from {from:?} to {to:?}"
            );
            workspace.read_with(cx, |workspace, cx| {
                assert_eq!(workspace.zoomed_item().is_some(), to == Mode::Ai);
                assert_eq!(
                    workspace.right_dock().read(cx).is_open(),
                    to != Mode::Editor
                );
            });
        }
    }
}

#[gpui::test]
async fn test_mode_follows_a_panel_closed_another_way(cx: &mut TestAppContext) {
    let (workspace, switcher, cx) = workspace_with_panel(cx).await;
    switch(&workspace, Mode::Ai, cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_dock(DockPosition::Right, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        switcher.read_with(cx, |switcher, _| switcher.mode),
        Some(Mode::Editor)
    );
}

#[gpui::test]
async fn test_no_switcher_without_an_agent_panel(cx: &mut TestAppContext) {
    let (workspace, _, cx) = workspace_with_panel(cx).await;
    let switcher = workspace.update_in(cx, |workspace, window, cx| {
        cx.new(|cx| ModeSwitcher::new(workspace, window, cx))
    });
    cx.run_until_parked();
    assert_eq!(switcher.read_with(cx, |switcher, _| switcher.mode), None);
}

#[gpui::test]
async fn test_restored_ai_mode_survives_focus_going_to_the_editor(cx: &mut TestAppContext) {
    let (workspace, switcher, cx) = workspace_with_panel(cx).await;
    // What restoring a session does: open and zoom the panel, focus the editor.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.right_dock().update(cx, |dock, cx| {
            dock.activate_panel(0, window, cx);
            if let Some(panel) = dock.active_panel().cloned() {
                panel.set_zoomed(true, window, cx);
            }
            dock.set_open(true, window, cx);
        });
        let focus_handle = workspace.active_pane().read(cx).focus_handle(cx);
        window.focus(&focus_handle, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        switcher.read_with(cx, |switcher, _| switcher.mode),
        Some(Mode::Ai)
    );
}

#[gpui::test]
async fn test_opening_the_panel_any_way_is_ai_mode(cx: &mut TestAppContext) {
    let (workspace, switcher, cx) = workspace_with_panel(cx).await;
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_dock(DockPosition::Right, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        switcher.read_with(cx, |switcher, _| switcher.mode),
        Some(Mode::Ai)
    );
    workspace.read_with(cx, |workspace, _| {
        assert!(
            workspace.zoomed_item().is_some(),
            "the panel fills the window"
        );
    });
}
