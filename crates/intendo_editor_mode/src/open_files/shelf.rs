use super::*;
use gpui::{ListAlignment, ListState};

pub(super) enum Row {
    File(Key),
    Symbol(Key, usize),
    Hint(Key),
}

impl Row {
    pub(super) fn key(&self) -> &Key {
        match self {
            Self::File(key) | Self::Symbol(key, _) | Self::Hint(key) => key,
        }
    }
}

// A long outline needs one list position per file, not a cloned pane handle per symbol.
#[derive(PartialEq)]
struct Section {
    key: Key,
    start: usize,
    symbols: Option<usize>,
}

pub(super) struct Shelf {
    pub scroll: ListState,
    sections: Vec<Section>,
}

impl Shelf {
    pub(super) fn new() -> Self {
        Self {
            scroll: ListState::new(0, ListAlignment::Top, px(0.)),
            sections: Vec::new(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.sections.last().map_or(0, |section| {
            section.start + 1 + section.symbols.map_or(0, |count| count.max(1))
        })
    }

    pub(super) fn position(&self, key: &Key) -> Option<usize> {
        self.sections
            .iter()
            .find(|section| &section.key == key)
            .map(|section| section.start)
    }

    pub(super) fn row(&self, index: usize) -> Option<Row> {
        let end = self
            .sections
            .partition_point(|section| section.start <= index);
        let section = self.sections.get(end.checked_sub(1)?)?;
        let key = section.key.clone();
        let offset = index - section.start;
        if offset == 0 {
            return Some(Row::File(key));
        }
        match section.symbols? {
            0 if offset == 1 => Some(Row::Hint(key)),
            count if offset <= count => Some(Row::Symbol(key, offset - 1)),
            _ => None,
        }
    }

    pub(super) fn replace(&mut self, keys: Vec<Key>, outlines: &HashMap<Key, Expanded>, cx: &App) {
        let mut length = 0;
        let sections =
            keys.into_iter()
                .map(|key| {
                    let start = length;
                    let symbols = outlines.get(&key).map(|expanded| {
                        match expanded.symbols.read(cx).outline() {
                            Outline::Loading => 0,
                            Outline::Ready { rows, .. } => rows.len(),
                        }
                    });
                    length += 1 + symbols.map_or(0, |count| count.max(1));
                    Section {
                        key,
                        start,
                        symbols,
                    }
                })
                .collect::<Vec<_>>();
        if self.sections != sections {
            let top = self.scroll.logical_scroll_top();
            self.scroll.reset(length);
            if top.item_ix < length {
                self.scroll.scroll_to(top);
            }
            self.sections = sections;
        }
    }

    pub(super) fn resize(&mut self, start: usize, count: usize) {
        let Ok(index) = self
            .sections
            .binary_search_by_key(&start, |section| section.start)
        else {
            return;
        };
        let Some(section) = self.sections.get_mut(index) else {
            return;
        };
        let Some(previous) = section.symbols else {
            return;
        };
        if previous == count {
            return;
        }
        section.symbols = Some(count);
        // Loading and empty outlines both reserve one line for a hint.
        let previous = previous.max(1);
        let count = count.max(1);
        self.scroll.splice(start + 1..start + 1 + previous, count);
        for section in self.sections.iter_mut().skip(index + 1) {
            section.start = section.start - previous + count;
        }
    }
}
