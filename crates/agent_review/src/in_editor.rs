//! The comments as one editor shows them: the box of the one that is being written, and a
//! number at the end of the lines of all others.

use std::any::Any;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use editor::display_map::{BlockPlacement, BlockProperties, BlockStyle, Crease, CreaseId};
use editor::{
    Addon, Editor, EditorEvent, FoldPlaceholder, RowHighlightOptions, scroll::Autoscroll,
};
use gpui::{Entity, FocusHandle, Focusable as _, Subscription, WeakEntity};
use multi_buffer::Anchor;
use ui::{Tooltip, prelude::*};
use workspace::ItemHandle as _;

use crate::comment_box::CommentBox;
use crate::comments::{BranchComments, Chosen, CommentId};

pub(crate) struct EditorComments {
    editor: WeakEntity<Editor>,
    comments: Entity<BranchComments>,
    open: Option<OpenBox>,
    numbers: Vec<CreaseId>,
    /// What `numbers` were made from.
    numbered: Vec<(CommentId, usize, Range<Anchor>)>,
    /// Whether it would be read-only for another reason.
    was_read_only: bool,
    _subscriptions: [Subscription; 3],
}

struct OpenBox {
    comment: CommentId,
    block: editor::display_map::CustomBlockId,
    /// Where the focus was, and is again.
    focus_before: Option<FocusHandle>,
    _box: Entity<CommentBox>,
}

struct CommentsAddon(Entity<EditorComments>);

impl Addon for CommentsAddon {
    fn to_any(&self) -> &dyn Any {
        self
    }
}

/// The lines that the box is open for.
enum CommentedLines {}

/// Lets the user comment on lines in this editor, if it shows files of the branch.
pub(crate) fn attach(
    editor: &Entity<Editor>,
    comments: &Entity<BranchComments>,
    window: &mut Window,
    cx: &mut App,
) {
    if editor.read(cx).addon::<CommentsAddon>().is_some() {
        return;
    }
    let this = cx.new(|cx| EditorComments {
        editor: editor.downgrade(),
        comments: comments.clone(),
        open: None,
        numbers: Vec::new(),
        numbered: Vec::new(),
        was_read_only: editor.read(cx).read_only(cx),
        _subscriptions: [
            cx.observe_in(
                comments,
                window,
                |this: &mut EditorComments, _, window, cx| this.show(window, cx),
            ),
            cx.subscribe(editor, |this, editor, event, cx| match event {
                // What is not saved yet would be missing in a merge.
                EditorEvent::DirtyChanged => this.comments.update(cx, |_, cx| cx.notify()),
                // Also when it is saved by itself, which the workspace does not hear of.
                EditorEvent::Saved => {
                    let file = editor.project_path(cx);
                    this.comments
                        .update(cx, |comments, cx| comments.has_saved(file, cx));
                }
                // The changes of a branch come in one file after the other.
                EditorEvent::BufferRangesUpdated { .. } => this.show_numbers(&editor, cx),
                _ => {}
            }),
            // What is in the box of an editor that is closed becomes a comment.
            cx.observe_release(editor, |this, _, cx| {
                if this.open.take().is_some() {
                    this.comments.update(cx, |comments, cx| comments.finish(cx));
                }
            }),
        ],
    });
    let weak = this.downgrade();
    editor.update(cx, |editor, cx| {
        editor.register_addon(CommentsAddon(this.clone()));
        let on_lines = move |editor: &mut Editor,
                             range: Range<Anchor>,
                             window: &mut Window,
                             cx: &mut Context<Editor>| {
            let chosen = Chosen::in_editor(editor, range, cx);
            let (weak, id) = (weak.clone(), cx.entity_id());
            // The editor is being updated now.
            window.defer(cx, move |_, cx| {
                let Some((this, chosen)) = weak.upgrade().zip(chosen) else {
                    return;
                };
                let comments = this.read(cx).comments.clone();
                comments.update(cx, |comments, cx| comments.begin(chosen, id, cx));
            });
        };
        editor.set_review_handler(Rc::new(on_lines), cx);
    });
    this.update(cx, |this, cx| this.show(window, cx));
}

/// Opens the box for a comment that is there already, in an editor that shows its lines.
pub(crate) fn edit(editor: &Entity<Editor>, id: CommentId, cx: &mut App) {
    let addon = editor.read(cx).addon::<CommentsAddon>();
    if let Some(this) = addon.map(|addon| addon.0.clone()) {
        let comments = this.read(cx).comments.clone();
        let editor = editor.entity_id();
        comments.update(cx, |comments, cx| comments.edit(id, editor, cx));
    }
}

impl EditorComments {
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.upgrade() else {
            return;
        };
        let is_editable = self.comments.read(cx).is_editable(cx);
        let is_read_only = self.was_read_only || !is_editable;
        if editor.read(cx).read_only(cx) != is_read_only {
            editor.update(cx, |editor, cx| {
                editor.set_read_only(is_read_only);
                cx.notify();
            });
        }
        self.show_box(&editor, window, cx);
        self.show_numbers(&editor, cx);
    }

    fn show_box(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        let written = self.comments.read(cx).written_in(editor.entity_id());
        if self.open.as_ref().map(|open| open.comment) == written {
            return;
        }
        if let Some(open) = self.open.take() {
            let has_focus = open._box.focus_handle(cx).contains_focused(window, cx);
            editor.update(cx, |editor, cx| {
                editor.remove_blocks([open.block].into_iter().collect(), None, cx);
                editor.clear_row_highlights::<CommentedLines>();
            });
            if has_focus && let Some(focus) = open.focus_before {
                window.focus(&focus, cx);
            }
        }
        let comments = self.comments.read(cx);
        let Some(id) = written else {
            return;
        };
        let Some(range) = comments
            .comment(id)
            .and_then(|comment| range_in(editor, comment.place()?, cx))
        else {
            return;
        };
        let focus_before = window.focused(cx);
        let comments = self.comments.clone();
        let comment_box = cx.new(|cx| CommentBox::new(comments, id, window, cx));
        let shown = comment_box.clone();
        let block = BlockProperties {
            placement: BlockPlacement::Below(range.end),
            height: Some(3),
            style: BlockStyle::Sticky,
            render: Arc::new(move |cx| {
                div()
                    .w_full()
                    .max_w(
                        cx.margins.gutter.full_width() + rems(44.).to_pixels(cx.window.rem_size()),
                    )
                    .pl(cx.margins.gutter.full_width())
                    .pr_4()
                    .py_1()
                    .child(shown.clone())
                    .into_any_element()
            }),
            priority: 0,
        };
        let block = editor.update(cx, |editor, cx| {
            editor.highlight_rows::<CommentedLines>(
                range,
                |cx| cx.theme().colors().editor_highlighted_line_background,
                RowHighlightOptions::default(),
                cx,
            );
            let blocks = editor.insert_blocks([block], Some(Autoscroll::fit()), cx);
            blocks.into_iter().next()
        });
        self.open = block.map(|block| OpenBox {
            comment: id,
            block,
            focus_before,
            _box: comment_box,
        });
    }

    fn show_numbers(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let comments = self.comments.read(cx);
        let mut numbered = Vec::new();
        for (number, comment) in comments.by_agent(cx).iter().flat_map(|it| &it.comments) {
            let range = comment
                .place()
                .and_then(|place| range_in(editor, place, cx));
            if let Some(range) = range {
                numbered.push((comment.id, *number, range));
            }
        }
        if self.numbered == numbered {
            return;
        }
        let weak = editor.downgrade();
        let creases = numbered.iter().map(|(id, number, range)| Crease::Inline {
            range: range.end..range.end,
            placeholder: FoldPlaceholder::default(),
            render_toggle: None,
            render_trailer: Some(number_at_the_end(*id, *number, weak.clone())),
            metadata: None,
        });
        let creases = creases.collect::<Vec<_>>();
        let gone = std::mem::take(&mut self.numbers);
        self.numbers = editor.update(cx, |editor, cx| {
            editor.remove_creases(gone, cx);
            editor.insert_creases(creases, cx)
        });
        self.numbered = numbered;
    }
}

fn number_at_the_end(
    id: CommentId,
    number: usize,
    editor: WeakEntity<Editor>,
) -> Arc<
    dyn Send + Sync + Fn(multi_buffer::MultiBufferRow, bool, &mut Window, &mut App) -> AnyElement,
> {
    Arc::new(move |_, _, _, cx| {
        let editor = editor.clone();
        numbered(number, cx)
            .id(("comment-number", number))
            .ml_2()
            .cursor_pointer()
            .tooltip(Tooltip::text("Change this comment"))
            .on_click(move |_, _, cx| {
                if let Some(editor) = editor.upgrade() {
                    edit(&editor, id, cx);
                }
            })
            .into_any_element()
    })
}

/// How a comment is called wherever it is shown.
pub(crate) fn numbered(number: usize, cx: &App) -> gpui::Div {
    let colors = cx.theme().colors();
    h_flex()
        .flex_shrink_0()
        .justify_center()
        .size(rems_from_px(16_f32))
        .rounded_full()
        .bg(colors.text_muted)
        .child(
            Label::new(number.to_string())
                .size(LabelSize::XSmall)
                .color(Color::Custom(colors.editor_background)),
        )
}

fn range_in(
    editor: &Entity<Editor>,
    (buffer, range): (&Entity<language::Buffer>, &Range<language::Anchor>),
    cx: &App,
) -> Option<Range<Anchor>> {
    let multi_buffer = editor.read(cx).buffer().read(cx);
    multi_buffer.buffer(buffer.read(cx).remote_id())?;
    let snapshot = multi_buffer.snapshot(cx);
    snapshot.buffer_anchor_range_to_anchor_range(range.clone())
}
