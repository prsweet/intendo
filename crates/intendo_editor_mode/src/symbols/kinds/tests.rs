use gpui::{AppContext as _, TestAppContext};
use language::{Anchor, Buffer, BufferSnapshot, OutlineItem, ToOffset as _};

use super::{Kind, Kind::*, classify};
use crate::{symbols::file_symbols, tests::bundled_language};

async fn parse(language: &str, source: &str, cx: &mut TestAppContext) -> BufferSnapshot {
    let language = bundled_language(language);
    let buffer = cx.new(|cx| Buffer::local(source, cx).with_language(language, cx));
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
                ("cents", Some(Value)),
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
                (source.get(name).unwrap(), classify(&snapshot, row, None))
            })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected, "{language}");
    }
}

#[gpui::test]
async fn local_values_leave_nested_functions_and_class_fields_in_place(cx: &mut TestAppContext) {
    type ExpectedRows = &'static [(&'static str, Option<Kind>, usize)];
    let cases: &[(&str, &str, ExpectedRows)] = &[
        (
            "cpp",
            r#"std::vector<std::array<int, 3>> edges;
void solve() {
    int nodes, count;
    Dsu groups(nodes);
    auto dfs = [&](int node) { int total = node; };
    struct Local { int field; void apply() {} };
}"#,
            &[
                ("edges", Some(Value), 0),
                ("solve", Some(Function), 0),
                ("dfs", Some(Function), 1),
                ("Local", Some(Type), 1),
                ("field", Some(Value), 2),
                ("apply", Some(Function), 2),
            ],
        ),
        (
            "typescript",
            r#"function solve() {
    const local = 1;
    const [first, second] = values;
    const dfs = (node: number) => { const total = node; };
    function nested() { let count = 1; }
    const object = { key: true, run() { const value = 1; } };
    class Local { field = 1; }
}"#,
            &[
                ("solve", Some(Function), 0),
                ("dfs", Some(Function), 1),
                ("nested", Some(Function), 1),
                ("key", None, 1),
                ("run", Some(Function), 1),
                ("Local", Some(Type), 1),
                ("field", Some(Value), 2),
            ],
        ),
    ];
    for &(language, source, expected) in cases {
        let snapshot = parse(language, source, cx).await;
        let rows = file_symbols(&snapshot, snapshot.outline(None).items);
        let actual = rows
            .iter()
            .map(|row| (row.name.as_str(), row.kind, row.depth))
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
    assert_eq!(classify(&arrow, &server_row(&arrow), None), Some(Function));

    let prototype = parse("c", "int *quote(int price);", cx).await;
    assert_eq!(
        classify(&prototype, &server_row(&prototype), None),
        Some(Function)
    );

    let rust = parse("rust", "fn quote() {}", cx).await;
    let mut row = server_row(&rust);
    assert_eq!(classify(&rust, &row, None), Some(Function));
    row.selection_range = rust.anchor_after(3)..rust.anchor_before(8);
    row.range = row.selection_range.clone();
    assert_eq!(classify(&rust, &row, None), None);

    let broken = parse("rust", "fn quote(", cx).await;
    let mut row = server_row(&broken);
    row.selection_range = broken.anchor_after(3)..broken.anchor_before(8);
    assert_eq!(classify(&broken, &row, None), None);

    let plain = cx.new(|cx| Buffer::local("fn quote() {}", cx));
    let plain = plain.read_with(cx, |buffer, _| buffer.snapshot());
    let rows = file_symbols(&plain, vec![server_row(&plain)]);
    assert_eq!(rows[0].name.as_str(), "quote");
    assert_eq!(rows[0].kind, None);
}
