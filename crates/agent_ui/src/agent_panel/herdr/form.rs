//! What the boxes have in common in which the user describes something to start or
//! to keep.

use ui::{Modal, ModalFooter, ModalHeader, Section, ToggleState};

use super::*;

pub(super) fn text_field(placeholder: &str, window: &mut Window, cx: &mut App) -> Entity<Editor> {
    cx.new(|cx| {
        let mut editor = Editor::single_line(window, cx);
        editor.set_placeholder_text(placeholder, window, cx);
        editor
    })
}

/// Grows with what is written in it.
pub(super) fn text_area(placeholder: &str, window: &mut Window, cx: &mut App) -> Entity<Editor> {
    cx.new(|cx| {
        let mut editor = Editor::auto_height(3, 10, window, cx);
        editor.set_placeholder_text(placeholder, window, cx);
        editor
    })
}

pub(super) fn text_of(editor: &Entity<Editor>, cx: &App) -> String {
    editor.read(cx).text(cx).trim().to_owned()
}

pub(super) fn labelled(label: &'static str, content: impl IntoElement) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .child(Label::new(label).size(LabelSize::Small).color(Color::Muted))
        .child(content)
}

pub(super) fn render_field(label: &'static str, editor: &Entity<Editor>, cx: &App) -> Div {
    let colors = cx.theme().colors();
    let focus_handle = editor.focus_handle(cx);
    labelled(
        label,
        div()
            .id(label)
            .w_full()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(colors.border)
            .bg(colors.editor_background)
            .cursor_text()
            .on_click(move |_, window, cx| window.focus(&focus_handle, cx))
            .child(editor.clone()),
    )
}

pub(super) fn render_for_all_projects(
    for_all_projects: bool,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    ui::checkbox("for-all-projects", ToggleState::from(for_all_projects))
        .label("For all projects")
        .on_click(move |state, window, cx| on_change(*state == ToggleState::Selected, window, cx))
}

/// The box itself. Tab goes through its fields, also from within one.
pub(super) fn render_box(
    title: &'static str,
    fields: Div,
    error: Option<SharedString>,
    buttons: impl IntoElement,
    cx: &App,
) -> Div {
    v_flex()
        .capture_action(|_: &editor::actions::Tab, window, cx| {
            cx.stop_propagation();
            window.focus_next(cx);
        })
        .capture_action(|_: &editor::actions::Backtab, window, cx| {
            cx.stop_propagation();
            window.focus_prev(cx);
        })
        .elevation_3(cx)
        .w(rems(36.))
        .child(
            Modal::new(title, None)
                .header(ModalHeader::new().headline(title))
                .section(Section::new().child(fields.w_full().gap_3().children(
                    error.map(|error| Label::new(error).size(LabelSize::Small).color(Color::Error)),
                )))
                .footer(ModalFooter::new().end_slot(buttons)),
        )
}
