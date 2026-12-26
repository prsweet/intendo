use editor::actions::{Backtab, Tab};
use editor::{Editor, EditorEvent};
use gpui::{DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Subscription};
use menu::{Cancel, Confirm};
use ui::prelude::*;

/// Something that the user writes before it is sent, such as what should be different.
/// It keeps the text until whoever embeds it lets go of it, which is when it arrived.
pub(crate) struct Note {
    editor: Entity<Editor>,
    send_label: &'static str,
    is_sending: bool,
    _subscription: Subscription,
}

pub(crate) struct SendNote(pub(crate) String);

impl EventEmitter<SendNote> for Note {}
impl EventEmitter<DismissEvent> for Note {}

impl Focusable for Note {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl Note {
    /// Takes the focus.
    pub(crate) fn new(
        text: &str,
        send_label: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = Editor::auto_height(2, 8, window, cx);
            editor.set_placeholder_text("What should be different?", window, cx);
            editor.set_text(text, window, cx);
            editor
        });
        Self::with(editor, send_label, window, cx)
    }

    /// For a command, which is one line.
    pub(crate) fn for_command(
        command: &str,
        send_label: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text("Such as npm run dev", window, cx);
            editor.set_text(command, window, cx);
            editor
        });
        Self::with(editor, send_label, window, cx)
    }

    fn with(
        editor: Entity<Editor>,
        send_label: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&editor, |_, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::BufferEdited) {
                cx.notify();
            }
        });
        window.focus(&editor.focus_handle(cx), cx);
        Self {
            editor,
            send_label,
            is_sending: false,
            _subscription: subscription,
        }
    }

    pub(crate) fn set_sending(&mut self, is_sending: bool, cx: &mut Context<Self>) {
        self.is_sending = is_sending;
        cx.notify();
    }

    fn text(&self, cx: &App) -> String {
        self.editor.read(cx).text(cx).trim().to_owned()
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        if !text.is_empty() && !self.is_sending {
            cx.emit(SendNote(text));
        }
    }
}

impl Render for Note {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        let border = match self.editor.focus_handle(cx).is_focused(window) {
            true => colors.border_focused,
            false => colors.border,
        };
        v_flex()
            .debug_selector(|| "note".into())
            .key_context("PlanNote")
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.send(cx)))
            .on_action(cx.listener(|_, _: &Cancel, _, cx| cx.emit(DismissEvent)))
            // Nobody wants a tab in a note, but somebody may want to reach the buttons.
            .capture_action(cx.listener(|_, _: &Tab, window, cx| {
                cx.stop_propagation();
                window.focus_next(cx);
            }))
            .capture_action(cx.listener(|_, _: &Backtab, window, cx| {
                cx.stop_propagation();
                window.focus_prev(cx);
            }))
            .w_full()
            .gap_1p5()
            .child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .bg(colors.editor_background)
                    .child(self.editor.clone()),
            )
            .child(
                h_flex()
                    .gap_1()
                    .justify_end()
                    .child(
                        Button::new("note-back", "Back")
                            .tab_index(0_isize)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
                    )
                    .child(
                        Button::new("note-send", self.send_label)
                            .style(ButtonStyle::Outlined)
                            .tab_index(0_isize)
                            .loading(self.is_sending)
                            .disabled(self.is_sending || self.text(cx).is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                    ),
            )
    }
}
