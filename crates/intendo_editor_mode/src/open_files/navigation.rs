use gpui::{KeyDownEvent, Modifiers, Stateful};
use intendo_actions::editor::{MoveDown, MoveUp};

use super::*;

#[derive(PartialEq)]
pub(super) enum Selection {
    Follow,
    File(Key),
    Symbol(Key, language::Anchor),
    All,
}

impl OpenFiles {
    pub(super) fn controls(&self, cx: &Context<Self>) -> Stateful<Div> {
        v_flex()
            .id("open-files")
            .key_context("OpenFiles")
            .track_focus(&self.focus)
            .aria_label("Open files")
            .capture_action(cx.listener(|this, _: &menu::SelectNext, _, cx| this.step(1, cx)))
            .capture_action(cx.listener(|this, _: &menu::SelectPrevious, _, cx| this.step(-1, cx)))
            .capture_action(
                cx.listener(|this, _: &menu::Confirm, window, cx| this.confirm(window, cx)),
            )
            .capture_action(
                cx.listener(|this, _: &menu::Cancel, window, cx| this.escape(window, cx)),
            )
            .when(self.all.is_some(), |view| {
                view.capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(1, cx)))
                    .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(-1, cx)))
                    .capture_action(cx.listener(
                        |this, _: &editor::actions::Newline, window, cx| this.confirm(window, cx),
                    ))
                    .capture_action(
                        cx.listener(|this, _: &editor::actions::Cancel, window, cx| {
                            this.escape(window, cx)
                        }),
                    )
            })
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers != Modifiers::default() {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "down" => this.step(1, cx),
                    "up" => this.step(-1, cx),
                    "enter" => this.confirm(window, cx),
                    "escape" => this.escape(window, cx),
                    "left" | "right" if this.all.is_none() => {
                        this.fold(&event.keystroke.key, window, cx)
                    }
                    _ => {}
                }
            }))
    }

    pub(super) fn row(&self, index: usize) -> Option<Row> {
        if index < self.main.len() {
            self.main.row(index)
        } else {
            self.priority.row(index - self.main.len())
        }
    }

    fn file_index(&self, key: &Key) -> Option<usize> {
        if let Some(all) = &self.all {
            return all
                .matches
                .iter()
                .position(|(candidate, _)| candidate == key);
        }
        self.main.position(key).or_else(|| {
            self.priority
                .position(key)
                .map(|index| index + self.main.len())
        })
    }

    fn selected_index(&self, cx: &App) -> Option<usize> {
        match &self.selection {
            Selection::Follow => {
                if self.all.is_some() {
                    return Some(0);
                }
                Some(
                    self.active
                        .as_ref()
                        .and_then(|key| self.main.position(key))
                        .unwrap_or_default(),
                )
            }
            Selection::File(key) => self.file_index(key),
            Selection::Symbol(key, anchor) => {
                let expanded = self.outlines.get(key)?;
                let Outline::Ready { rows, .. } = expanded.symbols.read(cx).outline() else {
                    return None;
                };
                let symbol = rows
                    .iter()
                    .position(|row| row.selection_range.start == *anchor)?;
                Some(self.file_index(key)? + 1 + symbol)
            }
            Selection::All => Some(self.len()),
        }
    }

    pub(super) fn restore_selection(&mut self, cx: &App) {
        if self.selection != Selection::Follow {
            if let Some(index) = self.selected_index(cx) {
                self.reveal(index);
                return;
            }
            if let Selection::Symbol(key, _) = &self.selection
                && let Some(index) = self.file_index(key)
            {
                self.selection = Selection::File(key.clone());
                self.reveal(index);
                return;
            }
            self.selection = Selection::Follow;
        }
        if let Some((key, _)) = self.all.as_ref().and_then(|all| all.matches.first()) {
            self.selection = Selection::File(key.clone());
            self.reveal(0);
        }
    }

    pub(super) fn len(&self) -> usize {
        self.all.as_ref().map_or_else(
            || self.main.len() + self.priority.len(),
            |all| all.matches.len(),
        )
    }

    pub(super) fn filter(&mut self, cx: &mut Context<Self>) {
        let Some(all) = self.all.as_mut() else { return };
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let query = all.filter.read(cx).text(cx).trim().to_lowercase();
        all.matches.clear();
        for (number, pane) in workspace.read(cx).panes().iter().enumerate() {
            for item in pane.read(cx).items() {
                let key = Key {
                    pane: pane.downgrade(),
                    item: item.item_id(),
                };
                if self
                    .files
                    .entries
                    .get(&key)
                    .is_some_and(|file| file.matches(&query))
                {
                    all.matches.push((key, number + 1));
                }
            }
        }
        self.restore_selection(cx);
        cx.notify();
    }

    pub(super) fn show_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let filter = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text("Filter by file or folder", window, cx);
            editor
        });
        let edits = cx.subscribe(&filter, |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::BufferEdited) {
                this.selection = Selection::Follow;
                this.filter(cx);
            }
        });
        window.focus(&filter.focus_handle(cx), cx);
        self.all = Some(AllFiles {
            filter,
            matches: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            _edits: edits,
        });
        self.selection = Selection::Follow;
        self.outlines.clear();
        self.filter(cx);
    }

    fn step(&mut self, direction: isize, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some(mut index) = self.selected_index(cx) else {
            return;
        };
        while let Some(next) = index.checked_add_signed(direction) {
            if next >= self.len() + usize::from(self.all.is_none()) {
                break;
            }
            index = next;
            if self.all.is_some() || !matches!(self.row(index), Some(Row::Hint(_))) {
                self.select(index, cx);
                break;
            }
        }
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selection = if let Some(all) = &self.all {
            let Some((key, _)) = all.matches.get(index) else {
                return;
            };
            Selection::File(key.clone())
        } else {
            match self.row(index) {
                Some(Row::File(key)) => Selection::File(key),
                Some(Row::Symbol(key, position)) => {
                    let Some(expanded) = self.outlines.get(&key) else {
                        return;
                    };
                    let Outline::Ready { rows, .. } = expanded.symbols.read(cx).outline() else {
                        return;
                    };
                    let Some(row) = rows.get(position) else {
                        return;
                    };
                    Selection::Symbol(key, row.selection_range.start)
                }
                Some(Row::Hint(_)) => return,
                None => Selection::All,
            }
        };
        self.reveal(index);
        cx.notify();
    }

    fn reveal(&self, index: usize) {
        if let Some(all) = &self.all {
            all.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        } else if index < self.main.len() {
            self.main.scroll.scroll_to_reveal_item(index);
        } else if index < self.len() {
            self.priority
                .scroll
                .scroll_to_reveal_item(index - self.main.len());
        }
    }

    fn fold(&mut self, direction: &str, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some(row) = self.selected_index(cx).and_then(|index| self.row(index)) else {
            return;
        };
        let key = row.key().clone();
        if !matches!(row, Row::File(_)) {
            if direction == "left"
                && let Some(parent) = self.file_index(&key)
            {
                self.select(parent, cx);
            }
        } else if self.outlines.contains_key(&key) == (direction == "left") {
            self.run(&key, Intent::Toggle, window, cx);
        } else if direction == "right" && self.outlines.contains_key(&key) {
            self.step(1, cx);
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some(index) = self.selected_index(cx) else {
            return;
        };
        if let Some(all) = &self.all {
            if let Some((key, _)) = all.matches.get(index).cloned() {
                self.run(&key, Intent::Open, window, cx);
            }
            return;
        }
        match self.row(index) {
            Some(Row::File(key)) => self.run(&key, Intent::Open, window, cx),
            Some(Row::Symbol(key, index)) => {
                if let Some(expanded) = self.outlines.get(&key)
                    && let Outline::Ready { rows, .. } = expanded.symbols.read(cx).outline()
                    && let Some(row) = rows.get(index)
                {
                    self.run(
                        &key,
                        Intent::Jump(index, row.selection_range.start),
                        window,
                        cx,
                    );
                }
            }
            Some(Row::Hint(_)) => {}
            None => self.show_all(window, cx),
        }
    }

    pub(super) fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.all = None;
        self.selection = Selection::Follow;
        self.refresh(window, cx);
        window.focus(&self.focus, cx);
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.all.is_some() {
            self.back(window, cx);
        }
        if let Some(workspace) = self.workspace.upgrade() {
            let pane = workspace.read(cx).active_pane().clone();
            pane.update(cx, |pane, cx| pane.focus_active_item(window, cx));
        }
    }
}
