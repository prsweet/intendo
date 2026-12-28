use gpui::{KeyDownEvent, Modifiers, Stateful};
use intendo_actions::editor::{MoveDown, MoveUp};

use super::*;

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

    fn step(&mut self, direction: isize, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let mut index = self.selection;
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
        self.selection = index;
        if let Some(all) = &self.all {
            all.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        } else if index < self.main.len() {
            self.main.scroll.scroll_to_reveal_item(index);
        } else if index < self.len() {
            self.priority
                .scroll
                .scroll_to_reveal_item(index - self.main.len());
        }
        cx.notify();
    }

    fn fold(&mut self, direction: &str, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some(row) = self.row(self.selection) else {
            return;
        };
        let key = row.key().clone();
        if !matches!(row, Row::File(_)) {
            if direction == "left"
                && let Some(parent) = self.main.position(&key).or_else(|| {
                    self.priority
                        .position(&key)
                        .map(|index| index + self.main.len())
                })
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
        if let Some(all) = &self.all {
            if let Some((key, _)) = all.matches.get(self.selection).cloned() {
                self.run(&key, Intent::Open, window, cx);
            }
            return;
        }
        match self.row(self.selection) {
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
        self.selection = 0;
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
