use super::{
    title::{caret, settle},
    *,
};

#[gpui::test]
async fn a_letter_only_reads_the_draft_name_among_two_hundred_files(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.restore(None, cx);
    folder.install_title(cx);
    folder.workspace.update_in(cx, |workspace, window, cx| {
        for number in 0..199 {
            let buffer = cx.new(|cx| language::Buffer::local(format!("note {number}"), cx));
            let editor = cx.new(|cx| Editor::for_buffer(buffer, None, window, cx));
            workspace.add_item_to_active_pane(Box::new(editor), None, false, window, cx);
        }
    });
    let draft = folder
        .workspace
        .update_in(cx, Editor::new_in_workspace)
        .await
        .unwrap();
    draft.update_in(cx, |editor, window, cx| editor.insert("draft", window, cx));
    cx.run_until_parked();
    assert_eq!(
        folder.pane(cx).read_with(cx, |pane, _| pane.items_len()),
        200
    );
    cx.dispatch_action(ShowOpenFiles);
    cx.run_until_parked();
    let panel = folder.workspace.read_with(cx, |workspace, cx| {
        workspace.panel::<OpenFiles>(cx).unwrap()
    });
    let type_letter = |text: &'static str, cx: &mut VisualTestContext| {
        let (column, title, orders) = panel.read_with(cx, OpenFiles::lookup_counts);
        draft.update_in(cx, |editor, window, cx| editor.insert(text, window, cx));
        cx.run_until_parked();
        let (new_column, new_title, new_orders) = panel.read_with(cx, OpenFiles::lookup_counts);
        assert_eq!(new_orders, orders);
        (new_column - column, new_title - title)
    };
    assert_eq!(type_letter("x", cx), (1, 1));
    assert!(cx.debug_bounds("File draftx").is_some());
    assert!(cx.debug_bounds("Title file draftx").is_some());
    click("Show Project", cx);
    assert_eq!(type_letter("a", cx), (0, 1));
    assert!(cx.debug_bounds("Title file draftxa").is_some());
    click("Show Open", cx);
    assert_eq!(type_letter("\n", cx), (1, 1));
    assert_eq!(type_letter("y", cx), (1, 1));
    assert!(cx.debug_bounds("File draftxa").is_some());
    click("Show Project", cx);
    assert_eq!(type_letter("z", cx), (0, 1));
}

#[gpui::test]
async fn a_rename_adds_and_removes_the_other_files_detail(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install(cx);
    hide_tabs(cx);
    folder.choose("red/main.rs", Choice::Open, cx).await;
    folder.choose("blue/main.rs", Choice::Open, cx).await;
    let main = Path::new("/garden/red/main.rs");
    let fruit = Path::new("/garden/red/fruit.rs");
    assert!(cx.debug_bounds("File detail blue").is_some());
    folder
        .fs
        .rename(main, fruit, Default::default())
        .await
        .unwrap();
    cx.run_until_parked();
    assert!(cx.debug_bounds("File fruit.rs").is_some());
    assert!(cx.debug_bounds("File detail blue").is_none());
    folder
        .fs
        .rename(fruit, main, Default::default())
        .await
        .unwrap();
    cx.run_until_parked();
    assert!(cx.debug_bounds("File detail blue").is_some());
    assert!(cx.debug_bounds("File detail red").is_some());
}

#[gpui::test]
async fn enter_keeps_the_footer_then_the_file_when_pins_change(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install(cx);
    let first = folder.choose("lib.rs", Choice::Open, cx).await;
    folder.choose("apple.rs", Choice::Open, cx).await;
    let pane = folder.pane(cx);
    cx.dispatch_action(ShowOpenFiles);
    cx.simulate_keystrokes("left down");
    pane.update_in(cx, |pane, window, cx| pane.pin_tab_at(0, window, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert!(cx.debug_bounds("All open files").is_none());
    assert!(cx.debug_bounds("File lib.rs").is_some());
    pane.update_in(cx, |pane, window, cx| pane.unpin_tab_at(0, window, cx));
    cx.run_until_parked();
    pane.update_in(cx, |pane, window, cx| pane.pin_tab_at(1, window, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert_eq!(folder.active(cx), first);
}

#[gpui::test]
async fn enter_follows_the_selected_symbol_when_another_is_inserted_above_it(
    cx: &mut TestAppContext,
) {
    let (folder, cx) = folder(cx).await;
    folder.install(cx);
    let editor = folder.choose("lib.rs", Choice::Open, cx).await;
    cx.dispatch_action(ShowOpenFiles);
    cx.simulate_keystrokes("down down");
    editor.update(cx, |editor, cx| {
        editor.edit([(Point::zero()..Point::zero(), "fn added() {}\n")], cx)
    });
    cx.run_until_parked();
    settle(cx);
    assert!(cx.debug_bounds("Symbol added").is_some());
    cx.simulate_keystrokes("enter");
    assert_eq!(caret(&editor, cx).row, 2);
}

#[gpui::test]
async fn the_title_and_all_files_show_and_search_the_root_only_with_several_folders(
    cx: &mut TestAppContext,
) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    folder.choose("red/main.rs", Choice::Open, cx).await;
    assert!(cx.debug_bounds("Title folder red").is_some());
    click("All open files", cx);
    assert!(cx.debug_bounds("File detail red").is_some());
    cx.simulate_input("garden/red");
    assert!(cx.debug_bounds("File main.rs").is_none());
    let other = Path::new("/other");
    folder.fs.create_dir(other).await.unwrap();
    let project = folder
        .workspace
        .read_with(cx, |workspace, _| workspace.project().clone());
    let tree = project
        .update(cx, |project, cx| project.create_worktree(other, true, cx))
        .await
        .unwrap();
    cx.run_until_parked();
    assert!(cx.debug_bounds("Title folder garden / red").is_some());
    assert!(cx.debug_bounds("File detail garden/red").is_some());
    assert!(cx.debug_bounds("File main.rs").is_some());
    project.update(cx, |project, cx| {
        project.remove_worktree(tree.read(cx).id(), cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("Title folder red").is_some());
    assert!(cx.debug_bounds("File main.rs").is_none());
}

#[gpui::test]
async fn returning_to_open_reveals_the_caret_until_the_keyboard_takes_over(
    cx: &mut TestAppContext,
) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    let source = (0..150)
        .map(|number| format!("fn f{number}() {{}}\n"))
        .collect::<String>();
    folder
        .fs
        .insert_file("/garden/long.rs", source.into_bytes())
        .await;
    cx.run_until_parked();
    let editor = folder.choose("long.rs", Choice::Open, cx).await;
    settle(cx);
    assert!(cx.debug_bounds("Symbol f0").is_some());
    click("Show Project", cx);
    move_to(&editor, Point::new(140, 5), cx);
    assert!(cx.debug_bounds("Title symbol f140").is_some());
    click("Show Open", cx);
    assert!(cx.debug_bounds("Symbol f140").is_some());
    cx.simulate_keystrokes("down");
    move_to(&editor, Point::new(125, 5), cx);
    assert!(cx.debug_bounds("Title symbol f125").is_some());
    assert!(cx.debug_bounds("Symbol f0").is_some());
    assert!(cx.debug_bounds("Symbol f125").is_none());
    cx.simulate_keystrokes("enter");
    assert_eq!(caret(&editor, cx).row, 0);
}

#[gpui::test]
async fn the_column_and_title_share_the_name_without_the_declaration(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    folder.workspace.read_with(cx, |workspace, cx| {
        workspace
            .project()
            .read(cx)
            .languages()
            .add(language::markdown_lang());
    });
    let source = r#"impl EventEmitter<PanelEvent> for OpenFiles {}
impl OpenFiles {
    pub(super) fn rebuild(&self) {}
}"#;
    folder
        .fs
        .insert_file("/garden/panel.rs", source.as_bytes().to_vec())
        .await;
    folder
        .fs
        .insert_file("/garden/guide.md", b"### AI mode\n".to_vec())
        .await;
    cx.run_until_parked();
    folder.choose("panel.rs", Choice::Open, cx).await;
    settle(cx);
    assert!(
        cx.debug_bounds("Symbol EventEmitter<PanelEvent> for OpenFiles")
            .is_some()
    );
    assert!(
        cx.debug_bounds("Title symbol EventEmitter<PanelEvent> for OpenFiles")
            .is_some()
    );
    assert_eq!(
        cx.debug_bounds("Symbol line 1").unwrap().right(),
        cx.debug_bounds("Symbol line 3").unwrap().right()
    );
    click("Symbol rebuild", cx);
    assert!(cx.debug_bounds("Title symbol rebuild").is_some());
    folder.choose("guide.md", Choice::Open, cx).await;
    settle(cx);
    assert!(cx.debug_bounds("Symbol AI mode").is_some());
    assert!(cx.debug_bounds("Title symbol AI mode").is_some());
}

#[gpui::test]
async fn the_title_stays_on_the_function_at_a_local_variable(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    folder.workspace.read_with(cx, |workspace, cx| {
        let project = workspace.project().read(cx);
        project.languages().add(bundled_language("cpp"));
        project.languages().add(bundled_language("typescript"));
    });
    for (path, source) in [
        (
            "solve.cpp",
            r#"std::vector<std::array<int, 3>> edges;
void solve() {
    int nodes;
    Dsu groups(nodes);
    auto dfs = [&](int node) {};
}"#,
        ),
        (
            "solve.ts",
            r#"const edges = [];
function solve() {
    const nodes = 1;
    function dfs() {}
}"#,
        ),
    ] {
        folder
            .fs
            .insert_file(format!("/garden/{path}"), source.as_bytes().to_vec())
            .await;
        cx.run_until_parked();
        let editor = folder.choose(path, Choice::Open, cx).await;
        settle(cx);
        assert!(cx.debug_bounds("Symbol edges").is_some(), "{path}");
        click("Symbol edges", cx);
        assert!(cx.debug_bounds("Title symbol edges").is_some(), "{path}");
        move_to(&editor, Point::new(2, 10), cx);
        assert!(cx.debug_bounds("Title symbol solve").is_some(), "{path}");
        assert!(cx.debug_bounds("Symbol nodes").is_none(), "{path}");
        assert!(cx.debug_bounds("Symbol groups").is_none(), "{path}");
        click("Symbol dfs", cx);
        assert!(cx.debug_bounds("Title symbol dfs").is_some(), "{path}");
    }
}
