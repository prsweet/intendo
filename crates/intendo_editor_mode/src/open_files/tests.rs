use std::path::Path;

use editor::Editor;
use fs::{FakeFs, Fs as _};
use gpui::{ListOffset, TestAppContext};
use project::Project;
use workspace::{AppState, MultiWorkspace};

use super::OpenFiles;

#[gpui::test]
async fn scrolling_twenty_thousand_lines_uses_the_same_outline(cx: &mut TestAppContext) {
    cx.update(|cx| {
        AppState::test(cx);
        editor::init(cx);
        crate::init(cx);
    });
    let root = Path::new("/project");
    let fs = FakeFs::new(cx.executor());
    fs.create_dir(root).await.unwrap();
    let mut source = String::new();
    let spacing = "\n".repeat(20);
    for index in 0..500 {
        source.push_str(&format!(
            "fn row_{index}() {{}}{spacing}mod group_{index} {{}}{spacing}"
        ));
    }
    assert_eq!(source.lines().count(), 20_000);
    fs.insert_file(root.join("long.rs"), source.into_bytes())
        .await;
    let project = Project::test(fs, [root], cx).await;
    project.read_with(cx, |project, _| {
        project.languages().add(language::rust_lang())
    });
    let (multi, cx) =
        cx.add_window_view(|window, cx| MultiWorkspace::test_new(project.clone(), window, cx));
    let workspace = multi.read_with(cx, |multi, _| multi.workspace().clone());
    workspace.update_in(cx, |workspace, window, cx| {
        crate::install(workspace, window, cx);
        workspace.finish_dock_restoration(cx);
    });
    let buffer = project
        .update(cx, |project, cx| {
            project.open_local_buffer("/project/long.rs", cx)
        })
        .await
        .unwrap();
    buffer
        .read_with(cx, |buffer, _| buffer.parsing_idle())
        .await;
    let panel = workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_project_item::<Editor>(None, buffer, true, true, false, false, window, cx);
        workspace.focus_panel::<OpenFiles>(window, cx).unwrap()
    });
    cx.run_until_parked();
    let scroll = panel.read_with(cx, |panel, _| panel.main.scroll.clone());
    assert_eq!(scroll.item_count(), 1001);
    let outline =
        |panel: &OpenFiles, _: &gpui::App| panel.outlines.values().next().unwrap().symbols.clone();
    let symbols = panel.read_with(cx, outline);
    for item_ix in [500, 501, 0] {
        scroll.scroll_to(ListOffset {
            item_ix,
            ..Default::default()
        });
        panel.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(scroll.logical_scroll_top().item_ix, item_ix);
        assert_eq!(panel.read_with(cx, outline), symbols);
        assert_eq!(symbols.read_with(cx, |symbols, _| symbols.requests), 1);
    }
}
