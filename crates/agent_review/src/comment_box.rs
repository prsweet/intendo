//! Where a comment is written: under the lines it is about.

use agent_hub_client::AuthorReason;
use editor::actions::{Backtab, Tab};
use editor::{Editor, EditorEvent};
use gpui::{Entity, FocusHandle, Focusable, Subscription};
use menu::{Cancel, Confirm};
use ui::prelude::*;

use crate::comments::{BranchComments, CommentId};
use crate::who::{choose_who, step_number};

pub(crate) struct CommentBox {
    comments: Entity<BranchComments>,
    comment: CommentId,
    editor: Entity<Editor>,
    _subscriptions: [Subscription; 2],
}

impl CommentBox {
    /// Takes the focus.
    pub fn new(
        comments: Entity<BranchComments>,
        comment: CommentId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = comments.read(cx).comment(comment);
        let text = text.map(|comment| comment.text.clone()).unwrap_or_default();
        let editor = cx.new(|cx| {
            let mut editor = Editor::auto_height(1, 8, window, cx);
            editor.set_placeholder_text("What should be different?", window, cx);
            editor.set_text(text, window, cx);
            editor
        });
        window.focus(&editor.focus_handle(cx), cx);
        let subscriptions = [
            cx.observe(&comments, |_, _, cx| cx.notify()),
            // Kept as it is typed, so that a closed window loses nothing.
            cx.subscribe(&editor, |this, editor, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::BufferEdited) {
                    let text = editor.read(cx).text(cx);
                    let comment = this.comment;
                    this.comments
                        .update(cx, |comments, cx| comments.set_text(comment, text, cx));
                }
            }),
        ];
        Self {
            comments,
            comment,
            editor,
            _subscriptions: subscriptions,
        }
    }

    fn is_empty(&self, cx: &App) -> bool {
        self.editor.read(cx).text(cx).trim().is_empty()
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        if !self.is_empty(cx) {
            self.comments.update(cx, |comments, cx| comments.finish(cx));
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.comments.update(cx, |comments, cx| comments.cancel(cx));
    }

    /// Why this agent and nobody else.
    fn reason(&self, cx: &App) -> Option<String> {
        let comments = self.comments.read(cx);
        let comment = comments.comment(self.comment)?;
        let step = comments.is_for(comment, cx)?;
        let number = step_number(comments.branch(cx)?, step)?;
        let suggested = comment.suggested.as_ref()?;
        if suggested.step != step.draft.id {
            return Some(format!("did step {number}, you chose it"));
        }
        Some(match suggested.reason {
            AuthorReason::HandedInScreen => {
                let saved = comments
                    .branch(cx)?
                    .screens
                    .iter()
                    .find(|saved| Some(&saved.file) == comment.screen.as_ref());
                match saved.and_then(|saved| saved.who.as_deref()) {
                    Some(name) if name != step.draft.who.name() => {
                        format!("took over step {number} from {name}")
                    }
                    _ => format!("handed in this screen in step {number}"),
                }
            }
            AuthorReason::WroteTheLines if comment.is_about_a_screen() => {
                format!("wrote these words in step {number}")
            }
            AuthorReason::WroteTheLines => format!("wrote this in step {number}"),
            AuthorReason::ChangedTheFile => "a guess, it changed this file".into(),
            AuthorReason::WorkedLast => "a guess, it worked here last".into(),
        })
    }
}

impl Focusable for CommentBox {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl Render for CommentBox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        let border = match self.editor.focus_handle(cx).is_focused(window) {
            true => colors.border_focused,
            false => colors.border,
        };
        let is_new = self.comments.read(cx).is_new(self.comment);
        let reason = self.reason(cx).map(|reason| {
            let reason = Label::new(reason).size(LabelSize::Small);
            div().min_w_0().child(reason.color(Color::Muted).truncate())
        });
        v_flex()
            .debug_selector(|| "comment-box".into())
            .key_context("BranchComment")
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.add(cx)))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| this.cancel(cx)))
            // Nobody wants a tab in a comment, but somebody may want to reach the buttons.
            .capture_action(cx.listener(|_, _: &Tab, window, cx| {
                cx.stop_propagation();
                window.focus_next(cx);
            }))
            .capture_action(cx.listener(|_, _: &Backtab, window, cx| {
                cx.stop_propagation();
                window.focus_prev(cx);
            }))
            .w_full()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(colors.editor_background)
            .child(div().px_2().py_1p5().child(self.editor.clone()))
            .child(
                h_flex()
                    .w_full()
                    .px_2()
                    .py_1()
                    .gap_1()
                    .border_t_1()
                    .border_color(colors.border_variant)
                    .child(Label::new("To").size(LabelSize::Small).color(Color::Muted))
                    .child(choose_who(
                        "comment-for",
                        self.comments.clone(),
                        vec![self.comment],
                        cx,
                    ))
                    .children(reason)
                    .child(div().flex_1())
                    .child(
                        Button::new("cancel-comment", "Cancel")
                            .tab_index(0_isize)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    )
                    .child(
                        div().debug_selector(|| "add-comment".into()).child(
                            Button::new(
                                "add-comment",
                                if is_new {
                                    "Add comment"
                                } else {
                                    "Save comment"
                                },
                            )
                            .style(ButtonStyle::Outlined)
                            .tab_index(0_isize)
                            .disabled(self.is_empty(cx))
                            .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
                        ),
                    ),
            )
    }
}
