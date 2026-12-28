use editor::SelectionEffects;
use language::Point;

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
    assert!(cx.debug_bounds("Symbol fn added").is_some());
    cx.simulate_keystrokes("enter");
    assert_eq!(caret(&editor, cx).row, 2);
}

#[gpui::test]
async fn adding_a_second_root_prefixes_the_title_of_the_open_file(cx: &mut TestAppContext) {
    let (folder, cx) = folder(cx).await;
    folder.install_title(cx);
    folder.choose("red/main.rs", Choice::Open, cx).await;
    assert!(cx.debug_bounds("Title folder red").is_some());
    let other = Path::new("/other");
    folder.fs.create_dir(other).await.unwrap();
    let project = folder
        .workspace
        .read_with(cx, |workspace, _| workspace.project().clone());
    project
        .update(cx, |project, cx| project.create_worktree(other, true, cx))
        .await
        .unwrap();
    cx.run_until_parked();
    assert!(cx.debug_bounds("Title folder garden / red").is_some());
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
    let move_to = |row, cx: &mut VisualTestContext| {
        editor.update_in(cx, |editor, window, cx| {
            editor.change_selections(
                SelectionEffects::no_scroll().nav_history(false),
                window,
                cx,
                |selections| {
                    let point = Point::new(row, 5);
                    selections.select_ranges([point..point]);
                },
            );
        });
        cx.run_until_parked();
    };
    assert!(cx.debug_bounds("Symbol fn f0").is_some());
    click("Show Project", cx);
    move_to(140, cx);
    assert!(cx.debug_bounds("Title symbol f140").is_some());
    click("Show Open", cx);
    assert!(cx.debug_bounds("Symbol fn f140").is_some());
    cx.simulate_keystrokes("down");
    move_to(125, cx);
    assert!(cx.debug_bounds("Title symbol f125").is_some());
    assert!(cx.debug_bounds("Symbol fn f0").is_some());
    assert!(cx.debug_bounds("Symbol fn f125").is_none());
    cx.simulate_keystrokes("enter");
    assert_eq!(caret(&editor, cx).row, 0);
}
