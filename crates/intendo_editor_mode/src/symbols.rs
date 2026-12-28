use std::{
    ops::Range,
    time::{Duration, Instant},
};

use editor::{Editor, EditorEvent, SelectionEffects, ToPoint as _, scroll::Autoscroll};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Focusable as _, SharedString,
    Subscription, Task, WeakEntity, Window,
};
use language::{
    Anchor, Buffer, BufferId, BufferSnapshot, OutlineItem, ToOffset as _,
    language_settings::LanguageSettings,
};
use workspace::item::ItemHandle;

use kinds::{Kind, classify};

pub(crate) mod kinds;
#[cfg(test)]
mod tests;

const SETTLE: Duration = Duration::from_millis(250);

pub(crate) struct Symbols {
    editor: WeakEntity<Editor>,
    buffer_id: BufferId,
    answer: Option<Answer>,
    from_server: bool,
    due: Option<Instant>,
    refresh: Task<()>,
    _editor_events: Subscription,
    _project_events: Option<Subscription>,
    #[cfg(test)]
    pub(crate) requests: usize,
}

struct Answer {
    version: clock::Global,
    rows: Vec<Symbol>,
    current: Option<usize>,
    caret_span: Range<usize>,
}

pub(crate) enum Outline<'a> {
    Loading,
    Ready {
        rows: &'a [Symbol],
        current: Option<usize>,
    },
}

pub(crate) struct Symbol {
    pub(crate) name: SharedString,
    pub(crate) kind: Option<Kind>,
    pub(crate) depth: usize,
    pub(crate) range: Range<Anchor>,
    pub(crate) selection_range: Range<Anchor>,
}

fn name(item: &OutlineItem<Anchor>) -> SharedString {
    if let Some(first) = item.name_ranges.first()
        && let Some(last) = item.name_ranges.last()
        && let Some(name) = item.text.get(first.start..last.end)
    {
        return SharedString::new(name);
    }
    item.text.clone()
}

pub(crate) fn file_symbols(
    snapshot: &BufferSnapshot,
    items: Vec<OutlineItem<Anchor>>,
) -> Vec<Symbol> {
    let mut rows = Vec::with_capacity(items.len());
    // Only kept ancestors indent a row. A nested type has fields of its own.
    let mut parents = Vec::<(usize, Option<Kind>)>::new();
    for item in items {
        while parents
            .last()
            .is_some_and(|(depth, _)| *depth >= item.depth)
        {
            parents.pop();
        }
        let scope = parents.last().and_then(|(_, scope)| *scope);
        let kind = classify(snapshot, &item, scope);
        if scope == Some(Kind::Function) && kind == Some(Kind::Value) {
            continue;
        }
        let depth = parents.len();
        let scope = match kind {
            Some(Kind::Function | Kind::Type) => kind,
            _ => scope,
        };
        parents.push((item.depth, scope));
        rows.push(Symbol {
            name: name(&item),
            kind,
            depth,
            range: item.range,
            selection_range: item.selection_range,
        });
    }
    rows
}

pub(crate) enum OutlineChanged {
    Caret,
    Rows,
}

impl EventEmitter<OutlineChanged> for Symbols {}

impl Symbols {
    pub(crate) fn source(
        item: &dyn ItemHandle,
        cx: &App,
    ) -> Option<(Entity<Editor>, Entity<Buffer>)> {
        let editor = item.downcast::<Editor>()?;
        let buffer = editor.read(cx).buffer().read(cx).as_singleton()?;
        if !editor.read(cx).mode().is_full() || buffer.read(cx).base_buffer().is_some() {
            return None;
        }
        Some((editor, buffer))
    }

    pub(crate) fn of(
        item: &dyn ItemHandle,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<Entity<Self>> {
        let (editor, buffer) = Self::source(item, cx)?;
        let buffer = buffer.read(cx);
        let buffer_id = buffer.remote_id();
        let from_server = uses_server(buffer, cx);

        Some(cx.new(|cx: &mut Context<Self>| {
            let events = cx.subscribe(&editor, Self::on_editor_event);
            let project = editor.read(cx).project().cloned();
            // A server can replace its symbols without an edit, for example on startup.
            let project_events =
                project.map(|project| {
                    cx.subscribe(&project, |this, _, event: &project::Event, cx| {
                        if !this.from_server {
                            return;
                        }
                        match event {
                            project::Event::LanguageServerBufferRegistered {
                                buffer_id, ..
                            } if *buffer_id == this.buffer_id => this.schedule(SETTLE, cx),
                            project::Event::RefreshDocumentSymbols { .. }
                            | project::Event::LanguageServerRemoved(_) => this.schedule(SETTLE, cx),
                            _ => {}
                        }
                    })
                });
            let mut symbols = Self {
                editor: editor.downgrade(),
                buffer_id,
                answer: None,
                from_server,
                due: None,
                refresh: Task::ready(()),
                _editor_events: events,
                _project_events: project_events,
                #[cfg(test)]
                requests: 0,
            };
            symbols.schedule(Duration::ZERO, cx);
            symbols
        }))
    }

    pub(crate) fn outline(&self) -> Outline<'_> {
        match &self.answer {
            Some(answer) => Outline::Ready {
                rows: &answer.rows,
                current: answer.current,
            },
            None => Outline::Loading,
        }
    }

    fn buffer(&self, editor: &Editor, cx: &App) -> Option<Entity<Buffer>> {
        editor
            .buffer()
            .read(cx)
            .as_singleton()
            .filter(|buffer| buffer.read(cx).remote_id() == self.buffer_id)
    }

    fn on_editor_event(
        &mut self,
        editor: Entity<Editor>,
        event: &EditorEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            EditorEvent::BuffersEdited { buffer_ids } if buffer_ids.contains(&self.buffer_id) => {
                self.schedule(SETTLE, cx);
            }
            // Edits made from a second pane only reach this editor as BufferEdited.
            EditorEvent::BufferEdited => self.schedule(SETTLE, cx),
            EditorEvent::Reparsed(id) if *id == self.buffer_id && self.due.is_none() => {
                self.schedule(SETTLE, cx);
            }
            // This also fires for every caret move. Only a change of source needs
            // another request here. The editor awaits its own pending LSP results.
            EditorEvent::OutlineSymbolsChanged if self.due.is_none() => {
                if let Some(buffer) = self.buffer(editor.read(cx), cx) {
                    let from_server = uses_server(buffer.read(cx), cx);
                    if self.from_server != from_server {
                        self.from_server = from_server;
                        self.schedule(SETTLE, cx);
                    }
                }
            }
            EditorEvent::SelectionsChanged { .. } if self.refresh.is_ready() => {
                if let Some(answer) = &mut self.answer
                    && answer.update_current(editor.read(cx), cx)
                {
                    cx.emit(OutlineChanged::Caret);
                }
            }
            _ => {}
        }
    }

    fn schedule(&mut self, delay: Duration, cx: &mut Context<Self>) {
        // Only the first edit cancels an in-flight request. Subsequent edits
        // move the same timer's deadline without spawning a task per keystroke.
        let due = cx.background_executor().now() + delay;
        if self.due.replace(due).is_some() {
            return;
        }
        self.refresh = cx.spawn(async move |this, cx| {
            loop {
                let Ok(Some(due)) = this.read_with(cx, |this, _| this.due) else {
                    return;
                };
                let now = cx.background_executor().now();
                if due > now {
                    cx.background_executor().timer(due - now).await;
                    continue;
                }
                let Ok(Some(idle)) = this.read_with(cx, |this, cx| {
                    let editor = this.editor.upgrade()?;
                    let buffer = this.buffer(editor.read(cx), cx)?;
                    Some(buffer.read(cx).parsing_idle())
                }) else {
                    return;
                };
                idle.await;
                let Ok(request) = this.update(cx, |this, cx| {
                    if this.due != Some(due) {
                        return None;
                    }
                    this.due = None;
                    let editor = this.editor.upgrade()?;
                    let buffer = this.buffer(editor.read(cx), cx)?;
                    let snapshot = buffer.read(cx).snapshot();
                    this.from_server = uses_server(buffer.read(cx), cx);
                    #[cfg(test)]
                    {
                        this.requests += 1;
                    }
                    let rows = editor.update(cx, |editor, cx| {
                        editor.buffer_outline_items(this.buffer_id, cx)
                    });
                    Some((snapshot, rows))
                }) else {
                    return;
                };
                let Some((snapshot, rows)) = request else {
                    continue;
                };
                let rows = rows.await;
                let version = snapshot.version().clone();
                let rows = cx
                    .background_spawn(async move { file_symbols(&snapshot, rows) })
                    .await;
                let Some(this) = this.upgrade() else {
                    return;
                };
                this.update(cx, |this, cx| {
                    let Some(editor) = this.editor.upgrade() else {
                        return;
                    };
                    let Some(buffer) = this.buffer(editor.read(cx), cx) else {
                        return;
                    };
                    if this.due.is_some()
                        || buffer.read(cx).as_text_snapshot().version() != &version
                    {
                        return;
                    }
                    let mut answer = Answer {
                        version,
                        rows,
                        current: None,
                        caret_span: 0..0,
                    };
                    answer.update_current(editor.read(cx), cx);
                    this.answer = Some(answer);
                    cx.emit(OutlineChanged::Rows);
                });
                return;
            }
        });
    }

    pub(crate) fn jump(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.upgrade() else {
            return;
        };
        let Some(buffer) = self.buffer(editor.read(cx), cx) else {
            return;
        };
        let Some(item) = self.answer.as_ref().and_then(|answer| answer.rows.get(row)) else {
            return;
        };
        let target = item.selection_range.start;
        let destination = {
            let editor = editor.read(cx);
            let snapshot = editor.buffer().read(cx).read(cx);
            snapshot
                .anchor_in_buffer(target)
                .filter(|_| target.is_valid(buffer.read(cx).as_text_snapshot()))
                .map(|anchor| {
                    let caret = editor.selections.newest_anchor().head();
                    (
                        anchor,
                        caret.to_point(&snapshot) != anchor.to_point(&snapshot),
                    )
                })
        };
        let Some((anchor, moved)) = destination else {
            if self.refresh.is_ready() {
                self.schedule(SETTLE, cx);
            }
            return;
        };
        editor.update(cx, |editor, cx| {
            // Automatic selection history skips jumps within the same line.
            if moved {
                editor.create_nav_history_entry(cx);
            }
            editor.change_selections(
                SelectionEffects::scroll(Autoscroll::center())
                    .unfold()
                    .nav_history(false),
                window,
                cx,
                |selections| selections.select_ranges([anchor..anchor]),
            );
            window.focus(&editor.focus_handle(cx), cx);
        });
    }
}

fn uses_server(buffer: &Buffer, cx: &App) -> bool {
    LanguageSettings::for_buffer(buffer, cx)
        .document_symbols
        .lsp_enabled()
}

impl Answer {
    fn update_current(&mut self, editor: &Editor, cx: &App) -> bool {
        let snapshot = editor.buffer().read(cx).read(cx);
        let Some((caret, buffer)) =
            snapshot.anchor_to_buffer_anchor(editor.selections.newest_anchor().head())
        else {
            return false;
        };
        if buffer.version() != &self.version {
            return false;
        }
        let offset = caret.to_offset(buffer);
        if self.caret_span.contains(&offset) {
            return false;
        }
        // A parent can cover both sides of a child. Cache only the uninterrupted
        // part under the caret, including gaps where no symbol is current.
        let upper = self
            .rows
            .partition_point(|item| item.range.start.to_offset(buffer) <= offset);
        let mut start = 0;
        let mut end = self
            .rows
            .get(upper)
            .map_or(usize::MAX, |item| item.range.start.to_offset(buffer));
        let mut current = None;
        let mut depth = usize::MAX;
        for (index, item) in self.rows.iter().enumerate().take(upper).rev() {
            if item.depth >= depth {
                continue;
            }
            let after = item.range.end.to_offset(buffer) + 1;
            if offset < after {
                start = start.max(item.range.start.to_offset(buffer));
                end = end.min(after);
                current = Some(index);
                break;
            }
            start = start.max(after);
            if item.depth == 0 {
                break;
            }
            depth = item.depth;
        }
        self.caret_span = start..end;
        let changed = self.current != current;
        self.current = current;
        changed
    }
}
