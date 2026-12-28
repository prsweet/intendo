use std::{path::Path, sync::Arc};

use editor::Editor;
use fs::{FakeFs, Fs as _};
use gpui::{AppContext as _, ListOffset, TestAppContext};
use language::{Anchor, Buffer, BufferSnapshot, Language, OutlineItem, ToOffset as _};
use project::Project;
use workspace::{AppState, MultiWorkspace};

use super::super::OpenFiles;
use super::{Kind, Kind::*, classify};

async fn parse(language: &str, source: &str, cx: &mut TestAppContext) -> BufferSnapshot {
    let (_, grammar) = grammars::native_grammars()
        .into_iter()
        .find(|(name, _)| *name == language)
        .unwrap();
    let language = Language::new(grammars::load_config(language), Some(grammar))
        .with_queries(grammars::load_queries(language))
        .unwrap();
    let buffer = cx.new(|cx| Buffer::local(source, cx).with_language(Arc::new(language), cx));
    buffer
        .read_with(cx, |buffer, _| buffer.parsing_idle())
        .await;
    buffer.read_with(cx, |buffer, _| buffer.snapshot())
}

#[gpui::test]
async fn bundled_outline_rows(cx: &mut TestAppContext) {
    type ExpectedRows = &'static [(&'static str, Option<Kind>)];
    let cases: &[(&str, &str, ExpectedRows)] = &[
        (
            "rust",
            "struct Price { cents: i32 }\nimpl Price { fn quote(&self) {} }\nconst TAX: i32 = 1;",
            &[
                ("Price", Some(Type)),
                ("cents", Some(Value)),
                ("Price", Some(Type)),
                ("quote", Some(Function)),
                ("TAX", Some(Value)),
            ],
        ),
        (
            "python",
            "class Cart:\n    def quote(self):\n        pass\n",
            &[("Cart", Some(Type)), ("quote", Some(Function))],
        ),
        (
            "go",
            "package shop\ntype Price int\nconst Tax = 1\nvar cart int\nfunc quote() {}\n",
            &[
                ("Price", Some(Type)),
                ("Tax", Some(Value)),
                ("cart", None),
                ("quote", Some(Function)),
            ],
        ),
        (
            "cpp",
            "class Cart { int cents; int quote(); };",
            &[
                ("Cart", Some(Type)),
                ("cents", None),
                ("quote", Some(Function)),
            ],
        ),
        (
            "typescript",
            "type Price = number;\nconst quote = (p: Price) => p;\nconst fee = function() {};\nconst tax = 1;",
            &[
                ("Price", Some(Type)),
                ("quote", Some(Function)),
                ("fee", Some(Function)),
                ("tax", Some(Value)),
            ],
        ),
        (
            "tsx",
            "interface Props {}\nconst Card = () => <div/>;",
            &[("Props", Some(Type)), ("Card", Some(Function))],
        ),
        (
            "markdown",
            "# Prices\n\n## Tax\n",
            &[("Prices", Some(Heading)), ("Tax", Some(Heading))],
        ),
        ("c", "int *quote(int price);", &[("quote", Some(Function))]),
    ];
    for &(language, source, expected) in cases {
        let snapshot = parse(language, source, cx).await;
        let rows = snapshot.outline(None).items;
        let actual = rows
            .iter()
            .map(|row| {
                let name = row.selection_range.start.to_offset(&snapshot)
                    ..row.selection_range.end.to_offset(&snapshot);
                (source.get(name).unwrap(), classify(&snapshot, row))
            })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected, "{language}");
    }
}

fn server_row(snapshot: &BufferSnapshot) -> OutlineItem<Anchor> {
    let range = snapshot.anchor_after(0)..snapshot.anchor_before(snapshot.len());
    OutlineItem {
        depth: 0,
        range: range.clone(),
        selection_range: range.clone(),
        source_range_for_text: range,
        text: "quote".into(),
        highlight_ranges: Vec::new(),
        name_ranges: Vec::new(),
        body_range: None,
        annotation_range: None,
    }
}

#[gpui::test]
async fn server_ranges_and_uncertain_syntax(cx: &mut TestAppContext) {
    let arrow = parse("typescript", "const quote = (() => 1);", cx).await;
    assert_eq!(classify(&arrow, &server_row(&arrow)), Some(Function));

    let prototype = parse("c", "int *quote(int price);", cx).await;
    assert_eq!(
        classify(&prototype, &server_row(&prototype)),
        Some(Function)
    );

    let rust = parse("rust", "fn quote() {}", cx).await;
    let mut row = server_row(&rust);
    assert_eq!(classify(&rust, &row), Some(Function));
    row.selection_range = rust.anchor_after(3)..rust.anchor_before(8);
    row.range = row.selection_range.clone();
    assert_eq!(classify(&rust, &row), None);

    let broken = parse("rust", "fn quote(", cx).await;
    let mut row = server_row(&broken);
    row.selection_range = broken.anchor_after(3)..broken.anchor_before(8);
    assert_eq!(classify(&broken, &row), None);

    let plain = cx.new(|cx| Buffer::local("fn quote() {}", cx));
    let plain = plain.read_with(cx, |buffer, _| buffer.snapshot());
    assert_eq!(classify(&plain, &server_row(&plain)), None);
}

#[gpui::test]
async fn scrolling_only_classifies_visible_symbols(cx: &mut TestAppContext) {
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
    let visible = || {
        let top = scroll.logical_scroll_top().item_ix;
        let viewport = scroll.viewport_bounds();
        (top..scroll.item_count())
            .take_while(|&index| {
                scroll.bounds_for_item(index).is_some_and(|bounds| {
                    bounds.top() < viewport.bottom() && bounds.bottom() > viewport.top()
                })
            })
            .filter(|&index| index != 0)
            .count()
    };
    let initial = visible();
    assert!(initial > 0 && initial < 500);
    assert_eq!(panel.read_with(cx, |panel, _| panel.kind_lookups), initial);
    scroll.scroll_to(ListOffset {
        item_ix: 500,
        ..Default::default()
    });
    panel.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(scroll.logical_scroll_top().item_ix, 500);
    let total = initial + visible();
    assert!(total > initial);
    assert_eq!(panel.read_with(cx, |panel, _| panel.kind_lookups), total);
    panel.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(panel.read_with(cx, |panel, _| panel.kind_lookups), total);

    scroll.scroll_to(ListOffset {
        item_ix: 501,
        ..Default::default()
    });
    panel.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(scroll.logical_scroll_top().item_ix, 501);
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.kind_lookups),
        total + 1
    );
}
