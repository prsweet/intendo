use agent_hub_client::{MessageId, MessageState, ProjectState, Seat, Speaker, is_command};
use gpui::{Entity, Focusable, FollowMode, ListAlignment, ListState, Subscription};
use markdown::parser::{MarkdownEvent, MarkdownTagEnd};
use markdown::{
    CodeBlockRenderer, CopyButtonVisibility, Markdown, MarkdownElement, MarkdownFont,
    MarkdownStyle, WrapButtonVisibility,
};
use ui::prelude::*;

use crate::{AgentChat, draft::Draft};

pub(super) struct Transcript {
    pub list: ListState,
    rows: Vec<Row>,
    finished_stream: Option<String>,
    question: Option<Question>,
}

struct Question {
    id: MessageId,
    options: Vec<SharedString>,
}

impl Question {
    fn buttons(&self, cx: &Context<AgentChat>) -> Div {
        let id = self.id;
        h_flex().w_full().flex_wrap().gap_1p5().pt_1().children(
            self.options.iter().enumerate().map(|(index, label)| {
                div()
                    .debug_selector(move || format!("chat-choice-{index}"))
                    .min_w_0()
                    .max_w_full()
                    .child(
                        Button::new(("chat-choice", index), label.clone())
                            .style(ButtonStyle::Outlined)
                            .tab_index(0_isize)
                            .truncate(true)
                            .tooltip(ui::Tooltip::text(label.clone()))
                            .on_click(cx.listener(move |chat, _, window, cx| {
                                chat.choose(id, index, window, cx);
                            })),
                    )
            }),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    Saved(MessageId),
    Sending,
    Writing,
}

struct Row {
    key: Key,
    from: Speaker,
    text: Entity<Markdown>,
    continuation: Vec<(Entity<Markdown>, Subscription)>,
    _changes: Subscription,
}

struct Line<'a> {
    key: Key,
    from: &'a Speaker,
    text: &'a str,
}

enum Change {
    Append(String),
    NextBlock(String),
    Replace(String),
}

impl Row {
    fn parts(&self) -> impl Iterator<Item = &Entity<Markdown>> {
        std::iter::once(&self.text).chain(self.continuation.iter().map(|(part, _)| part))
    }

    fn edit(&self, source: &str, cx: &App) -> Option<Change> {
        // Restore a single document on completion for selections and references
        // that span paragraphs. The old layout stays until the new parse is ready.
        if self.key != Key::Writing && !self.continuation.is_empty() {
            return Some(Change::Replace(source.to_owned()));
        }
        let mut remaining = source;
        for part in self.parts() {
            let Some(suffix) = remaining.strip_prefix(part.read(cx).source().as_ref()) else {
                return Some(Change::Replace(source.to_owned()));
            };
            remaining = suffix;
        }
        if remaining.is_empty() {
            return None;
        }
        let current = self.last_part().read(cx);
        if self.key == Key::Writing && starts_block(current, remaining) {
            return Some(Change::NextBlock(remaining.to_owned()));
        }
        Some(Change::Append(remaining.to_owned()))
    }

    fn last_part(&self) -> &Entity<Markdown> {
        self.continuation
            .last()
            .map_or(&self.text, |(part, _)| part)
    }
}

// Markdown::append coalesces work but still parses the source of that entity.
// Leave completed paragraphs alone. A blank line inside code or a list isn't a boundary.
fn starts_block(current: &Markdown, more: &str) -> bool {
    let source = current.source();
    let separated = source.ends_with("\n\n")
        || more.starts_with("\n\n")
        || (source.ends_with('\n') && more.starts_with('\n'));
    if !separated || more.trim().is_empty() {
        return false;
    }
    let parsed = current.parsed_markdown_snapshot();
    parsed.source() == source
        && matches!(
            parsed.events().as_ref(),
            [
                ..,
                (
                    _,
                    MarkdownEvent::End(MarkdownTagEnd::Paragraph | MarkdownTagEnd::Heading(_))
                ),
                (_, MarkdownEvent::RootEnd(_))
            ]
        )
}

fn markdown(source: String, cx: &mut Context<AgentChat>) -> (Entity<Markdown>, Subscription) {
    let text = cx.new(|cx| Markdown::new_deferred(source, None, cx));
    let changes = cx.observe(&text, |chat, text, cx| {
        let transcript = &mut chat.transcript;
        let Some(index) = transcript
            .rows
            .iter()
            .position(|row| row.parts().any(|part| part == &text))
        else {
            return;
        };
        if let Some(row) = transcript.rows.get_mut(index)
            && row.key != Key::Writing
            && row.text == text
            && !text.read(cx).is_parsing()
        {
            row.continuation.clear();
        }
        transcript.list.remeasure_items(index..index + 1);
        cx.notify();
    });
    (text, changes)
}

impl Transcript {
    pub fn new(cx: &Context<AgentChat>) -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(1024.));
        list.set_follow_mode(FollowMode::Tail);
        let chat = cx.weak_entity();
        list.set_item_measurement_readiness(move |index, cx| {
            chat.upgrade().is_none_or(|chat| {
                chat.read(cx)
                    .transcript
                    .rows
                    .get(index)
                    .is_none_or(|row| row.parts().all(|part| !part.read(cx).has_pending_render()))
            })
        });
        Self {
            list,
            rows: Vec::new(),
            finished_stream: None,
            question: None,
        }
    }

    pub fn choice(&self, id: MessageId, index: usize) -> Option<SharedString> {
        let question = self
            .question
            .as_ref()
            .filter(|question| question.id == id)?;
        question.options.get(index).cloned()
    }

    pub fn last_id(&self) -> Option<MessageId> {
        self.rows.iter().rev().find_map(|row| match row.key {
            Key::Saved(id) => Some(id),
            _ => None,
        })
    }

    pub fn last_sent(&self, cx: &App) -> Option<SharedString> {
        let row = self
            .rows
            .iter()
            .rev()
            .find(|row| matches!(row.from, Speaker::User { .. }))?;
        Some(row.text.read(cx).source().clone())
    }

    pub fn sync(
        &mut self,
        project: Option<&ProjectState>,
        with: &Seat,
        draft: &Draft,
        manager: &str,
        cx: &App,
    ) -> Changes {
        let empty = ProjectState::default();
        let state = project.unwrap_or(&empty);
        let messages = draft.messages(state, with);
        let mut lines = messages
            .iter()
            .map(|message| Line {
                key: Key::Saved(message.id),
                from: &message.from,
                text: &message.text,
            })
            .collect::<Vec<_>>();
        let sending;
        if let Some(write) = draft.sending() {
            sending = Speaker::User {
                state: MessageState::Waiting,
                is_command: is_command(&write.text),
            };
            lines.push(Line {
                key: Key::Sending,
                from: &sending,
                text: &write.text,
            });
        }
        let live = state.written_by(with).filter(|text| !text.is_empty());
        if self.finished_stream.as_deref() != live {
            self.finished_stream = None;
        }
        // The watcher publishes Chat before Writing. Reuse the live row for
        // the answer even if the old stream is still present for one update.
        if let Some(text) = live
            && let Some(last) = messages.last()
            && matches!(last.from, Speaker::Manager { .. })
            && Some(last.id) > self.last_id()
            && let Some(row) = self.rows.last()
            && row.key == Key::Writing
            && row.edit(text, cx).is_none()
        {
            self.finished_stream = Some(text.to_owned());
        }
        let writing;
        if let Some(text) = live
            && self.finished_stream.is_none()
        {
            writing = Speaker::Manager {
                who: agent_hub_client::Party {
                    address: None,
                    name: manager.to_owned(),
                },
            };
            lines.push(Line {
                key: Key::Writing,
                from: &writing,
                text,
            });
        }

        let previous = self.question.take().map(|question| question.id);
        if let Some(last) = lines.last_mut()
            && let Key::Saved(id) = last.key
            && let Some(choices) = messages.last().and_then(|message| message.choices())
        {
            last.text = choices.text;
            self.question = Some(Question {
                id,
                options: choices
                    .choices
                    .into_iter()
                    .map(|label| label.to_owned().into())
                    .collect(),
            });
        }
        let current = self.question.as_ref().map(|question| question.id);

        // The hub drops the oldest messages as the conversation grows. Remove
        // them from the front so GPUI can keep the reader's anchor on the same row.
        if let Some(first) = lines.first()
            && let Some(removed) = self.rows.iter().position(|row| row.key == first.key)
            && removed > 0
        {
            self.list.splice(0..removed, 0);
            self.rows.drain(..removed);
        }

        // A message can be queued while an answer is being written. Insert it
        // before the live row without changing that row's Markdown or selection.
        let keeps_live = self.rows.last().is_some_and(|row| row.key == Key::Writing)
            && lines.last().is_some_and(|line| line.key == Key::Writing);
        let start = self.rows.len() - usize::from(keeps_live);
        let end = lines.len() - usize::from(keeps_live);
        if start > end {
            self.list.splice(end..start, 0);
            self.rows.drain(end..start);
        }

        let mut changes = Changes {
            insert_at: start,
            ..Changes::default()
        };
        for (index, line) in lines.iter().enumerate() {
            let previous_index = if keeps_live && index == end {
                start.min(end)
            } else {
                index
            };
            if (start..end).contains(&index) {
                changes
                    .new
                    .push((line.key, line.from.clone(), line.text.to_owned()));
            } else if let Some(row) = self.rows.get_mut(previous_index) {
                let same_message = row.key == line.key && matches!(row.key, Key::Saved(_));
                // Only the latest question replaces its Markdown checklist with buttons.
                let buttons_changed = previous != current
                    && matches!(line.key, Key::Saved(id) if Some(id) == previous || Some(id) == current);
                if row.key != line.key || &row.from != line.from || buttons_changed {
                    row.key = line.key;
                    row.from = line.from.clone();
                    self.list
                        .remeasure_items(previous_index..previous_index + 1);
                }
                if same_message && !buttons_changed {
                    continue;
                }
                if let Some(edit) = row.edit(line.text, cx) {
                    changes.edits.push((previous_index, edit));
                }
            }
        }
        changes
    }

    pub fn apply(&mut self, changes: Changes, cx: &mut Context<AgentChat>) {
        for (index, edit) in changes.edits {
            let Some(row) = self.rows.get_mut(index) else {
                continue;
            };
            match edit {
                Change::Append(suffix) => row
                    .last_part()
                    .update(cx, |text, cx| text.append(&suffix, cx)),
                Change::NextBlock(source) => row.continuation.push(markdown(source, cx)),
                Change::Replace(source) => {
                    if row.key == Key::Writing
                        || row.text.read(cx).source().as_ref() == source.as_str()
                    {
                        row.continuation.clear();
                    }
                    row.text
                        .update(cx, |text, cx| text.reset(source.into(), cx));
                }
            }
        }
        if changes.new.is_empty() {
            return;
        }
        let start = changes.insert_at;
        let rows = changes
            .new
            .into_iter()
            .map(|(key, from, source)| {
                let (text, changes) = markdown(source, cx);
                Row {
                    key,
                    from,
                    text,
                    continuation: Vec::new(),
                    _changes: changes,
                }
            })
            .collect::<Vec<_>>();
        self.list.splice_focusable(
            start..start,
            rows.iter().map(|row| Some(row.text.focus_handle(cx))),
        );
        self.rows.splice(start..start, rows);
    }

    pub fn render_row(&self, index: usize, window: &Window, cx: &Context<AgentChat>) -> AnyElement {
        let Some(row) = self.rows.get(index) else {
            return div().into_any_element();
        };
        let style = MarkdownStyle::themed(MarkdownFont::Agent, window, cx);
        let markdown = v_flex()
            .min_w_0()
            .gap(style.paragraph_spacing)
            .children(row.parts().map(|part| {
                MarkdownElement::new(part.clone(), style.clone()).code_block_renderer(
                    CodeBlockRenderer::Default {
                        copy_button_visibility: CopyButtonVisibility::VisibleOnHover,
                        wrap_button_visibility: WrapButtonVisibility::VisibleOnHover,
                        border: false,
                    },
                )
            }));
        let colors = cx.theme().colors();
        let container = v_flex()
            .id(("message", row.text.entity_id()))
            .w_full()
            .min_w_0()
            .px_4()
            .py_2();
        match &row.from {
            Speaker::User { state, is_command } => {
                let status = if row.key == Key::Sending {
                    Some(("Sending…", Color::Muted))
                } else {
                    delivery(*state, *is_command)
                };
                container
                    .items_end()
                    .child(
                        v_flex()
                            .min_w_0()
                            .max_w(relative(0.9))
                            .gap_1()
                            .rounded_lg()
                            .border_1()
                            .border_color(colors.border)
                            .bg(colors.element_background)
                            .px_3()
                            .py_2()
                            .child(markdown)
                            .when_some(status, |this, (label, color)| {
                                this.child(Label::new(label).size(LabelSize::Small).color(color))
                            }),
                    )
                    .into_any_element()
            }
            Speaker::Manager { who } => container
                .gap_1()
                .child(
                    h_flex()
                        .gap_1p5()
                        .child(
                            Icon::new(IconName::Chat)
                                .size(IconSize::Small)
                                .color(Color::Muted),
                        )
                        .child(Label::new(who.name.clone()).weight(gpui::FontWeight::SEMIBOLD)),
                )
                .child(markdown)
                .when_some(
                    self.question
                        .as_ref()
                        .filter(|question| row.key == Key::Saved(question.id)),
                    |this, question| this.child(question.buttons(cx)),
                )
                .into_any_element(),
        }
    }

    #[cfg(test)]
    pub fn text(&self, index: usize) -> &Entity<Markdown> {
        &self.rows[index].text
    }
}

#[derive(Default)]
pub(super) struct Changes {
    insert_at: usize,
    edits: Vec<(usize, Change)>,
    new: Vec<(Key, Speaker, String)>,
}

fn delivery(state: MessageState, command: bool) -> Option<(&'static str, Color)> {
    Some(match state {
        MessageState::Waiting => ("Waiting to send", Color::Muted),
        MessageState::Given if command => ("Sent to terminal", Color::Muted),
        MessageState::Given => ("Delivered", Color::Muted),
        MessageState::Uncertain => ("May not have arrived. Check the terminal.", Color::Warning),
        MessageState::Answered => return None,
        MessageState::NoAnswer => ("No reply here. Check the terminal.", Color::Muted),
        MessageState::Stopped => ("Stopped", Color::Muted),
    })
}
