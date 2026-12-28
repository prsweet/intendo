use std::{cell::Cell, path::Path, rc::Rc};

use editor::MultiBuffer;
use fs::{FakeFs, Fs as _};
use futures::{StreamExt as _, channel::oneshot};
use gpui::{TestAppContext, UpdateGlobal as _, VisualTestContext};
use language::{Capability, FakeLspAdapter, Point};
use project::Project;
use settings::{DocumentSymbols, SettingsStore};
use workspace::{AppState, MultiWorkspace, Workspace};

use super::*;

async fn project(source: &str, cx: &mut TestAppContext) -> Entity<Project> {
    cx.update(|cx| {
        AppState::test(cx);
        editor::init(cx);
    });
    let root = Path::new("/project");
    let fs = FakeFs::new(cx.executor());
    fs.create_dir(root).await.unwrap();
    fs.insert_file(root.join("file.rs"), source.as_bytes().to_vec())
        .await;
    let project = Project::test(fs, [root], cx).await;
    project.read_with(cx, |project, _| {
        project.languages().add(language::rust_lang())
    });
    project
}

async fn open(
    project: Entity<Project>,
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, Entity<Editor>, &mut VisualTestContext) {
    let (multi_workspace, cx) =
        cx.add_window_view(|window, cx| MultiWorkspace::test_new(project.clone(), window, cx));
    let workspace = multi_workspace.read_with(cx, |multi, _| multi.workspace().clone());
    let buffer = project
        .update(cx, |project, cx| {
            project.open_local_buffer("/project/file.rs", cx)
        })
        .await
        .unwrap();
    let editor = workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_project_item::<Editor>(None, buffer, true, true, false, false, window, cx)
    });
    cx.run_until_parked();
    (workspace, editor, cx)
}

fn expand(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Entity<Symbols> {
    let symbols = cx.update(|window, cx| Symbols::of(editor, window, cx).unwrap());
    cx.run_until_parked();
    symbols
}

fn advance(duration: Duration, cx: &mut VisualTestContext) {
    cx.executor().advance_clock(duration);
    cx.run_until_parked();
}

fn requests(symbols: &Entity<Symbols>, cx: &VisualTestContext) -> usize {
    symbols.read_with(cx, |symbols, _| symbols.requests)
}

fn outline(symbols: &Entity<Symbols>, cx: &VisualTestContext) -> (Vec<String>, Option<usize>) {
    symbols.read_with(cx, |symbols, _| {
        let Outline::Ready { rows, current } = symbols.outline() else {
            panic!("still loading")
        };
        (
            rows.iter().map(|row| row.text.to_string()).collect(),
            current,
        )
    })
}

fn move_to(editor: &Entity<Editor>, point: Point, cx: &mut VisualTestContext) {
    editor.update_in(cx, |editor, window, cx| {
        editor.change_selections(
            SelectionEffects::no_scroll().nav_history(false),
            window,
            cx,
            |selections| {
                selections.select_ranges([point..point]);
            },
        );
    });
    cx.run_until_parked();
}

fn caret(editor: &Entity<Editor>, cx: &VisualTestContext) -> Point {
    editor.read_with(cx, |editor, cx| {
        editor
            .selections
            .newest_anchor()
            .head()
            .to_point(&editor.buffer().read(cx).read(cx))
    })
}

fn jump(symbols: &Entity<Symbols>, row: usize, cx: &mut VisualTestContext) {
    symbols.update_in(cx, |symbols, window, cx| symbols.jump(row, window, cx));
    cx.run_until_parked();
}

#[gpui::test]
async fn a_burst_in_twenty_thousand_lines_costs_one_request_after_the_pause(
    cx: &mut TestAppContext,
) {
    let source = (0..2_000)
        .map(|index| format!("fn f{index}() {{\n    let x = {index};\n\n\n\n\n\n\n\n}}"))
        .collect::<Vec<_>>()
        .join("\n");
    let project = project(&source, cx).await;
    let (_, editor, cx) = open(project, cx).await;
    let symbols = expand(&editor, cx);
    assert_eq!(outline(&symbols, cx).0.len(), 2_000);
    assert_eq!(requests(&symbols, cx), 1);

    move_to(&editor, Point::new(0, 5), cx);
    for _ in 0..12 {
        editor.update_in(cx, |editor, window, cx| editor.insert("x", window, cx));
        advance(SETTLE / 4, cx);
        assert_eq!(requests(&symbols, cx), 1);
    }
    advance(SETTLE, cx);
    assert_eq!(requests(&symbols, cx), 2);
    assert_eq!(outline(&symbols, cx).0[0], "fn f0xxxxxxxxxxxx");
    move_to(&editor, Point::new(19_999, 0), cx);
    assert_eq!(outline(&symbols, cx).1, Some(1_999));
    advance(SETTLE * 2, cx);
    assert_eq!(requests(&symbols, cx), 2);
}

#[gpui::test]
async fn a_caret_only_announces_crossing_a_symbol_boundary(cx: &mut TestAppContext) {
    let project = project("mod outer {\n    fn inner() {}\n}\n\nfn next() {}", cx).await;
    let (_, editor, cx) = open(project, cx).await;
    let symbols = expand(&editor, cx);
    assert_eq!(outline(&symbols, cx).1, Some(0));
    let changes = Rc::new(Cell::new(0));
    let _subscription = cx.update(|_, cx| {
        let changes = changes.clone();
        cx.subscribe(&symbols, move |_, _: &OutlineChanged, _| {
            changes.set(changes.get() + 1)
        })
    });
    move_to(&editor, Point::new(1, 8), cx);
    for column in 9..16 {
        move_to(&editor, Point::new(1, column), cx);
    }
    assert_eq!(outline(&symbols, cx).1, Some(1));
    assert_eq!(changes.get(), 1);
    move_to(&editor, Point::new(2, 0), cx);
    assert_eq!(outline(&symbols, cx).1, Some(0));
    move_to(&editor, Point::new(3, 0), cx);
    assert_eq!(outline(&symbols, cx).1, None);
    move_to(&editor, Point::new(4, 3), cx);
    assert_eq!(outline(&symbols, cx).1, Some(2));
    advance(SETTLE * 2, cx);
    assert_eq!(changes.get(), 4);
    assert_eq!(requests(&symbols, cx), 1);
}

#[gpui::test]
async fn a_jump_tracks_inserted_lines_and_back_restores_the_caret(cx: &mut TestAppContext) {
    let project = project("fn one() {}\nfn two() {}", cx).await;
    let (workspace, editor, cx) = open(project, cx).await;
    let symbols = expand(&editor, cx);
    editor.update(cx, |editor, cx| {
        editor.edit([(Point::zero()..Point::zero(), "// above\n")], cx)
    });
    move_to(&editor, Point::new(1, 4), cx);
    jump(&symbols, 1, cx);
    assert_eq!(requests(&symbols, cx), 1);
    assert_eq!(caret(&editor, cx), Point::new(2, 3));
    assert!(cx.update(|window, cx| editor.read(cx).is_focused(window)));
    workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.go_back(workspace.active_pane().downgrade(), window, cx)
        })
        .await
        .unwrap();
    cx.run_until_parked();
    assert_eq!(caret(&editor, cx), Point::new(1, 4));
}

#[gpui::test]
async fn back_also_undoes_a_jump_on_the_same_line(cx: &mut TestAppContext) {
    let project = project("fn one() {} fn two() {}", cx).await;
    let (workspace, editor, cx) = open(project, cx).await;
    let symbols = expand(&editor, cx);
    move_to(&editor, Point::new(0, 4), cx);
    jump(&symbols, 1, cx);
    assert_eq!(caret(&editor, cx), Point::new(0, 15));
    workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.go_back(workspace.active_pane().downgrade(), window, cx)
        })
        .await
        .unwrap();
    assert_eq!(caret(&editor, cx), Point::new(0, 4));
}

#[gpui::test]
async fn a_deleted_target_cannot_jump_to_its_former_neighbour(cx: &mut TestAppContext) {
    let project = project("fn one() {}\nfn two() {}\nfn three() {}", cx).await;
    let (_, editor, cx) = open(project, cx).await;
    let symbols = expand(&editor, cx);
    editor.update(cx, |editor, cx| {
        editor.edit([(Point::new(1, 0)..Point::new(2, 0), "")], cx)
    });
    let before = caret(&editor, cx);
    jump(&symbols, 1, cx);
    assert_eq!(caret(&editor, cx), before);
    advance(SETTLE * 2, cx);
    assert_eq!(outline(&symbols, cx).0, ["fn one", "fn three"]);
    assert_eq!(requests(&symbols, cx), 2);
}

#[gpui::test]
async fn an_edit_from_another_view_refreshes_an_empty_outline(cx: &mut TestAppContext) {
    let project = project("// empty", cx).await;
    let (_, editor, cx) = open(project, cx).await;
    let symbols = expand(&editor, cx);
    assert_eq!(outline(&symbols, cx), (Vec::new(), None));
    let buffer = editor.read_with(cx, |editor, cx| {
        editor.buffer().read(cx).as_singleton().unwrap()
    });
    buffer.update(cx, |buffer, cx| {
        buffer
            .edit([(0..0, "fn external() {}\n")], None, cx)
            .unwrap();
    });
    cx.run_until_parked();
    assert_eq!(requests(&symbols, cx), 1);
    advance(SETTLE * 2, cx);
    assert_eq!(outline(&symbols, cx).0, ["fn external"]);
    assert_eq!(requests(&symbols, cx), 2);
}

#[gpui::test]
async fn collapsing_cancels_pending_work_and_reopening_reads_the_new_version(
    cx: &mut TestAppContext,
) {
    let project = project("fn one() {}", cx).await;
    let (_, editor, cx) = open(project, cx).await;
    let symbols = expand(&editor, cx);
    editor.update_in(cx, |editor, window, cx| {
        editor.insert("fn added() {}\n", window, cx)
    });
    let weak = symbols.downgrade();
    drop(symbols);
    advance(SETTLE * 2, cx);
    assert!(weak.upgrade().is_none());
    let symbols = expand(&editor, cx);
    assert_eq!(outline(&symbols, cx).0, ["fn added", "fn one"]);
    assert_eq!(requests(&symbols, cx), 1);

    cx.update(|window, cx| {
        let excerpts = cx.new(|_| MultiBuffer::new(Capability::ReadOnly));
        let editor = cx.new(|cx| Editor::for_multibuffer(excerpts, None, window, cx));
        assert!(Symbols::of(&editor, window, cx).is_none());
    });
}

fn document_symbols(setting: DocumentSymbols, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        SettingsStore::update_global(cx, |store, cx| {
            store.update_user_settings(cx, |settings| {
                settings.project.all_languages.defaults.document_symbols = Some(setting);
            });
        });
    });
    cx.run_until_parked();
}

#[gpui::test]
async fn a_delayed_server_reply_cannot_replace_a_newer_revision(cx: &mut TestAppContext) {
    let project = project("fn tree() {}", cx).await;
    let mut servers = project.read_with(cx, |project, _| {
        project.languages().register_fake_lsp(
            "Rust",
            FakeLspAdapter {
                capabilities: lsp::ServerCapabilities {
                    document_symbol_provider: Some(lsp::OneOf::Left(true)),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
    });
    let (_, editor, cx) = open(project, cx).await;
    let server = servers.next().await.unwrap();
    let (release, wait) = oneshot::channel();
    let mut first = Some(wait);
    let (started, mut pending) = oneshot::channel();
    let mut started = Some(started);
    let _responses =
        server.set_request_handler::<lsp::request::DocumentSymbolRequest, _, _>(move |_, _| {
            let wait = first.take();
            if let Some(started) = started.take() {
                started.send(()).unwrap();
            }
            async move {
                let name = if let Some(wait) = wait {
                    wait.await.unwrap();
                    "late"
                } else {
                    "fresh"
                };
                #[allow(deprecated)]
                let symbol = lsp::DocumentSymbol {
                    name: name.into(),
                    detail: None,
                    kind: lsp::SymbolKind::FUNCTION,
                    tags: None,
                    deprecated: None,
                    range: lsp::Range::new(lsp::Position::new(0, 0), lsp::Position::new(0, 12)),
                    selection_range: lsp::Range::new(
                        lsp::Position::new(0, 3),
                        lsp::Position::new(0, 7),
                    ),
                    children: None,
                };
                Ok(Some(lsp::DocumentSymbolResponse::Nested(vec![symbol])))
            }
        });
    let symbols = expand(&editor, cx);
    assert_eq!(outline(&symbols, cx).0, ["fn tree"]);
    document_symbols(DocumentSymbols::On, cx);
    advance(SETTLE * 2, cx);
    assert_eq!(pending.try_recv().unwrap(), Some(()));
    assert_eq!(requests(&symbols, cx), 2);
    assert_eq!(outline(&symbols, cx).0, ["fn tree"]);

    move_to(&editor, Point::new(0, 12), cx);
    editor.update_in(cx, |editor, window, cx| editor.insert(" ", window, cx));
    release.send(()).ok();
    cx.run_until_parked();
    assert_eq!(outline(&symbols, cx).0, ["fn tree"]);
    advance(SETTLE * 2, cx);
    assert_eq!(outline(&symbols, cx).0, ["fresh"]);
    for column in 1..8 {
        move_to(&editor, Point::new(0, column), cx);
    }
    advance(SETTLE * 2, cx);
    assert_eq!(requests(&symbols, cx), 3);
    document_symbols(DocumentSymbols::Off, cx);
    advance(SETTLE * 2, cx);
    assert_eq!(outline(&symbols, cx).0, ["fn tree"]);
    assert_eq!(requests(&symbols, cx), 4);
}
