use std::{path::Path, sync::Arc};

use editor::{Editor, SelectionEffects, ToPoint as _};
use fs::{FakeFs, Fs as _};
use gpui::{
    Action, Entity, EventEmitter, FocusHandle, Focusable, Modifiers, TestAppContext,
    UpdateGlobal as _, VisualTestContext, point,
};
use language::Point;
use project::Project;
use settings::SettingsStore;
use ui::prelude::*;
use workspace::{
    AppState, MultiWorkspace, Panel, SplitDirection,
    dock::{DockPosition, PanelEvent},
};

use super::*;

#[cfg(debug_assertions)]
mod column;
#[cfg(debug_assertions)]
mod title;

struct Tree(FocusHandle);
impl EventEmitter<PanelEvent> for Tree {}
impl Focusable for Tree {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.0.clone()
    }
}
impl Render for Tree {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.0)
    }
}
impl Panel for Tree {
    fn persistent_name() -> &'static str {
        "Project Panel"
    }
    fn panel_key() -> &'static str {
        "project_panel"
    }
    fn starts_open(&self, _: &Window, _: &App) -> bool {
        true
    }
    fn position(&self, _: &Window, _: &App) -> DockPosition {
        DockPosition::Left
    }
    fn position_is_valid(&self, position: DockPosition) -> bool {
        position == DockPosition::Left
    }
    fn set_position(&mut self, _: DockPosition, _: &mut Window, _: &mut Context<Self>) {}
    fn default_size(&self, _: &Window, _: &App) -> Pixels {
        px(240.)
    }
    fn icon(&self, _: &Window, _: &App) -> Option<IconName> {
        None
    }
    fn icon_tooltip(&self, _: &Window, _: &App) -> Option<&'static str> {
        None
    }
    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ShowOpenFiles)
    }
    fn activation_priority(&self) -> u32 {
        0
    }
}

struct Folder {
    workspace: Entity<Workspace>,
    fs: Arc<FakeFs>,
}

pub(super) fn move_to(editor: &Entity<Editor>, point: Point, cx: &mut VisualTestContext) {
    editor.update_in(cx, |editor, window, cx| {
        editor.change_selections(
            SelectionEffects::no_scroll().nav_history(false),
            window,
            cx,
            |selections| selections.select_ranges([point..point]),
        );
    });
    cx.run_until_parked();
}

pub(super) fn bundled_language(language: &str) -> Arc<language::Language> {
    let (_, grammar) = grammars::native_grammars()
        .into_iter()
        .find(|(name, _)| *name == language)
        .unwrap();
    let language = language::Language::new(grammars::load_config(language), Some(grammar))
        .with_queries(grammars::load_queries(language))
        .unwrap();
    Arc::new(language)
}

async fn folder(cx: &mut TestAppContext) -> (Folder, &mut VisualTestContext) {
    cx.update(|cx| {
        AppState::test(cx);
        editor::init(cx);
        init(cx);
    });
    let fs = FakeFs::new(cx.executor());
    let root = Path::new("/garden");
    for name in ["red/main.rs", "blue/main.rs", "lib.rs", "apple.rs"] {
        let path = root.join(name);
        fs.create_dir(path.parent().unwrap()).await.unwrap();
        fs.insert_file(path, b"fn one() {}\nfn two() {}\n".to_vec())
            .await;
    }
    let project = Project::test(fs.clone(), [root], cx).await;
    project.read_with(cx, |project, _| {
        project.languages().add(language::rust_lang())
    });
    let (multi, cx) =
        cx.add_window_view(|window, cx| MultiWorkspace::test_new(project, window, cx));
    let workspace = multi.read_with(cx, |multi, _| multi.workspace().clone());
    cx.run_until_parked();
    (Folder { workspace, fs }, cx)
}

#[derive(Clone, Copy)]
enum Choice {
    Preview,
    Open,
}
impl Folder {
    fn tree(&self, cx: &mut VisualTestContext) {
        self.workspace.update_in(cx, |workspace, window, cx| {
            let tree = cx.new(|cx| Tree(cx.focus_handle()));
            workspace.add_panel(tree, window, cx);
        });
        cx.run_until_parked();
    }

    fn install(&self, cx: &mut VisualTestContext) {
        self.tree(cx);
        self.workspace.update_in(cx, |workspace, window, cx| {
            install(workspace, window, cx);
            workspace.finish_dock_restoration(cx);
        });
        cx.run_until_parked();
    }

    fn visible(&self, cx: &VisualTestContext) -> Option<&'static str> {
        self.workspace.read_with(cx, |workspace, cx| {
            workspace
                .left_dock()
                .read(cx)
                .visible_panel()
                .map(|panel| panel.persistent_name())
        })
    }

    async fn choose(
        &self,
        path: &str,
        choice: Choice,
        cx: &mut VisualTestContext,
    ) -> Entity<Editor> {
        let project = self
            .workspace
            .read_with(cx, |workspace, _| workspace.project().clone());
        let buffer = project
            .update(cx, |project, cx| {
                project.open_local_buffer(format!("/garden/{path}"), cx)
            })
            .await
            .unwrap();
        let editor = self.workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_project_item::<Editor>(
                Some(workspace.active_pane().clone()),
                buffer,
                true,
                true,
                matches!(choice, Choice::Preview),
                matches!(choice, Choice::Preview),
                window,
                cx,
            )
        });
        cx.run_until_parked();
        editor
    }

    fn restore(&self, name: Option<&str>, cx: &mut VisualTestContext) {
        self.workspace.update_in(cx, |workspace, window, cx| {
            let mut docks = workspace.capture_dock_state(window, cx);
            docks.left.visible = name.is_some();
            docks.left.active_panel = name.map(str::to_owned);
            workspace.set_dock_structure(docks, window, cx);
        });
        cx.run_until_parked();
    }

    fn active(&self, cx: &VisualTestContext) -> Entity<Editor> {
        self.workspace.read_with(cx, |workspace, cx| {
            workspace.active_item_as::<Editor>(cx).unwrap()
        })
    }
}

#[gpui::test]
async fn saved_open_wins_before_either_panel_loads(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.restore(Some("OpenFiles"), cx);
    folder.install(cx);
    assert_eq!(folder.visible(cx), Some("OpenFiles"));
}

#[gpui::test]
async fn saved_closed_beats_a_late_startup_default(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.restore(None, cx);
    folder.install(cx);
    folder.choose("lib.rs", Choice::Open, cx).await;
    assert_eq!(folder.visible(cx), None);
    cx.dispatch_action(ShowOpenFiles);
    cx.run_until_parked();
    assert_eq!(folder.visible(cx), Some("OpenFiles"));
}

#[gpui::test]
async fn saved_project_after_loading_stays_on_project(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install(cx);
    folder.restore(Some("Project Panel"), cx);
    folder.choose("lib.rs", Choice::Open, cx).await;
    assert_eq!(folder.visible(cx), Some("Project Panel"));
}

#[gpui::test]
async fn only_the_first_deliberate_file_switches_from_project(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install(cx);
    assert_eq!(folder.visible(cx), Some("Project Panel"));
    folder.choose("lib.rs", Choice::Preview, cx).await;
    folder.choose("apple.rs", Choice::Preview, cx).await;
    assert_eq!(folder.visible(cx), Some("Project Panel"));
    let editor = folder.choose("apple.rs", Choice::Open, cx).await;
    assert_eq!(folder.visible(cx), Some("OpenFiles"));
    cx.update(|window, cx| assert!(editor.focus_handle(cx).is_focused(window)));
    folder.workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_panel::<Tree>(window, cx)
    });
    folder.choose("lib.rs", Choice::Open, cx).await;
    assert_eq!(folder.visible(cx), Some("Project Panel"));
}

#[gpui::test]
async fn filter_finds_the_folder_and_escape_returns_to_text(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install(cx);
    let red = folder.choose("red/main.rs", Choice::Open, cx).await;
    folder.choose("blue/main.rs", Choice::Open, cx).await;
    cx.dispatch_action(ShowOpenFiles);
    cx.simulate_keystrokes("left down enter");
    cx.simulate_input("RED");
    cx.simulate_keystrokes("enter");
    assert_eq!(folder.active(cx), red);
    cx.dispatch_action(ShowOpenFiles);
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| assert!(red.focus_handle(cx).is_focused(window)));
}

#[gpui::test]
async fn arrows_and_enter_jump_to_the_selected_symbol(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install(cx);
    let editor = folder.choose("lib.rs", Choice::Open, cx).await;
    cx.dispatch_action(ShowOpenFiles);
    cx.simulate_keystrokes("down down enter");
    editor.read_with(cx, |editor, cx| {
        assert_eq!(
            editor
                .selections
                .newest_anchor()
                .head()
                .to_point(&editor.buffer().read(cx).read(cx))
                .row,
            1
        );
    });
    cx.update(|window, cx| assert!(editor.focus_handle(cx).is_focused(window)));
}

#[cfg(debug_assertions)]
fn click(label: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx.debug_bounds(label).unwrap();
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

#[cfg(debug_assertions)]
fn trailing_control(label: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx.debug_bounds(label).unwrap();
    let position = point(bounds.right() - px(12.), bounds.center().y);
    cx.simulate_mouse_move(position, None, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_click(position, Modifiers::none());
    cx.run_until_parked();
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn close_asks_and_cancel_keeps_the_unsaved_item(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    cx.update(|_, cx| {
        SettingsStore::update_global(cx, |store, cx| {
            store.update_user_settings(cx, |settings| {
                settings.workspace.autosave = Some(workspace::AutosaveSetting::Off);
            });
        });
    });
    folder.install(cx);
    let editor = folder.choose("lib.rs", Choice::Open, cx).await;
    editor.update_in(cx, |editor, window, cx| {
        editor.insert("unsaved", window, cx)
    });
    cx.run_until_parked();
    click("All open files", cx);
    trailing_control("File lib.rs", cx);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(folder.active(cx), editor);
    assert!(cx.debug_bounds("File lib.rs").is_some());
    assert!(editor.read_with(cx, |editor, cx| editor.text(cx).contains("unsaved")));
    assert!(
        !folder
            .fs
            .load(Path::new("/garden/lib.rs"))
            .await
            .unwrap()
            .contains("unsaved")
    );
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn default_close_saves_the_file_without_a_prompt(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install(cx);
    let editor = folder.choose("lib.rs", Choice::Open, cx).await;
    editor.update_in(cx, |editor, window, cx| {
        editor.insert("// saved on close\n", window, cx)
    });
    cx.run_until_parked();
    click("All open files", cx);
    let path = Path::new("/garden/lib.rs");
    let edited = editor.read_with(cx, |editor, cx| editor.text(cx));
    assert_ne!(folder.fs.load(path).await.unwrap(), edited);
    trailing_control("File lib.rs", cx);
    assert!(!cx.has_pending_prompt());
    assert_eq!(folder.fs.load(path).await.unwrap(), edited);
    folder.workspace.read_with(cx, |workspace, cx| {
        assert_eq!(workspace.active_pane().read(cx).items_len(), 0);
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn default_close_still_asks_for_an_untitled_file(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install(cx);
    let editor = folder
        .workspace
        .update_in(cx, Editor::new_in_workspace)
        .await
        .unwrap();
    editor.update_in(cx, |editor, window, cx| editor.insert("draft", window, cx));
    cx.run_until_parked();
    cx.dispatch_action(ShowOpenFiles);
    cx.run_until_parked();
    click("All open files", cx);
    trailing_control("File draft", cx);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(folder.active(cx), editor);
    assert_eq!(editor.read_with(cx, |editor, cx| editor.text(cx)), "draft");
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn unpinning_the_other_splits_active_tab_preserves_focus(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install(cx);
    folder.choose("lib.rs", Choice::Open, cx).await;
    trailing_control("File lib.rs", cx);
    folder.choose("apple.rs", Choice::Open, cx).await;
    trailing_control("File apple.rs", cx);
    click("File lib.rs", cx);
    let left = folder
        .workspace
        .read_with(cx, |workspace, _| workspace.active_pane().clone());
    folder
        .workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.split_and_clone(left.clone(), SplitDirection::Right, window, cx)
        })
        .await
        .unwrap();
    cx.run_until_parked();
    let editor = folder.choose("blue/main.rs", Choice::Open, cx).await;
    assert_eq!(left.read_with(cx, |pane, _| pane.pinned_count()), 2);
    trailing_control("File lib.rs", cx);
    assert_eq!(left.read_with(cx, |pane, _| pane.pinned_count()), 1);
    assert_eq!(folder.active(cx), editor);
    cx.update(|window, cx| assert!(editor.focus_handle(cx).is_focused(window)));
}

#[cfg(debug_assertions)]
fn hide_tabs(cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        SettingsStore::update_global(cx, |settings, cx| {
            settings.update_user_settings(cx, |content| {
                content.tab_bar.get_or_insert_default().show = Some(false)
            });
        })
    });
    cx.run_until_parked();
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn hidden_tabs_show_all_files_and_renames(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install(cx);
    folder.choose("lib.rs", Choice::Open, cx).await;
    folder.choose("apple.rs", Choice::Open, cx).await;
    assert!(cx.debug_bounds("File lib.rs").is_none());
    hide_tabs(cx);
    assert!(cx.debug_bounds("File lib.rs").is_some());
    folder
        .fs
        .rename(
            Path::new("/garden/lib.rs"),
            Path::new("/garden/fruit.rs"),
            Default::default(),
        )
        .await
        .unwrap();
    cx.run_until_parked();
    assert!(cx.debug_bounds("File lib.rs").is_none());
    assert!(cx.debug_bounds("File fruit.rs").is_some());
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn both_views_of_one_file_are_reachable_and_the_header_returns_to_the_tree(
    cx: &mut TestAppContext,
) {
    let (folder, cx) = folder(cx).await;
    folder.install(cx);
    let first = folder.choose("lib.rs", Choice::Open, cx).await;
    folder
        .workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.split_and_clone(
                workspace.active_pane().clone(),
                SplitDirection::Right,
                window,
                cx,
            )
        })
        .await
        .unwrap();
    cx.run_until_parked();
    let second = folder.active(cx);
    assert_ne!(first, second);
    hide_tabs(cx);
    assert!(cx.debug_bounds("File detail Pane 1").is_some());
    assert!(cx.debug_bounds("File detail Pane 2").is_some());
    click("All open files", cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(folder.active(cx), first);
    click("All open files", cx);
    cx.simulate_keystrokes("down enter");
    assert_eq!(folder.active(cx), second);
    click("Show Project", cx);
    assert_eq!(folder.visible(cx), Some("Project Panel"));
    click("Show Open", cx);
    assert_eq!(folder.visible(cx), Some("OpenFiles"));
}

#[gpui::test]
async fn an_empty_open_panel_can_return_to_an_editor_after_a_file_is_added(
    cx: &mut TestAppContext,
) {
    let (folder, cx) = folder(cx).await;
    folder.install(cx);
    folder.workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_panel::<OpenFiles>(window, cx);
    });
    cx.simulate_keystrokes("down enter escape");
    let editor = folder.choose("lib.rs", Choice::Open, cx).await;
    cx.dispatch_action(ShowOpenFiles);
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| assert!(editor.focus_handle(cx).is_focused(window)));
}

#[cfg(debug_assertions)]
#[gpui::test]
async fn closing_a_file_between_press_and_release_spares_the_next_file(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install(cx);
    let first = folder.choose("lib.rs", Choice::Open, cx).await;
    let second = folder.choose("apple.rs", Choice::Open, cx).await;
    click("All open files", cx);
    let bounds = cx.debug_bounds("File lib.rs").unwrap();
    let position = point(bounds.right() - px(12.), bounds.center().y);
    cx.simulate_mouse_move(position, None, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_down(position, gpui::MouseButton::Left, Modifiers::none());
    let pane = folder
        .workspace
        .read_with(cx, |workspace, _| workspace.active_pane().clone());
    pane.update_in(cx, |pane, window, cx| {
        pane.close_item_by_id(first.entity_id(), workspace::SaveIntent::Close, window, cx)
    })
    .await
    .unwrap();
    cx.run_until_parked();
    cx.simulate_mouse_up(position, gpui::MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(folder.active(cx), second);
    assert_eq!(pane.read_with(cx, |pane, _| pane.items_len()), 1);
}
