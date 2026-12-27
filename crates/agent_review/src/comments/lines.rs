//! Which lines a comment is about, now and after they have moved.

use std::ops::Range;
use std::path::PathBuf;

use agent_hub_client::Subject;
use buffer_diff::BufferDiff;
use editor::Editor;
use gpui::{App, Entity};
use language::{Buffer, BufferSnapshot, Point};
use multi_buffer::{MultiBufferRow, ToPoint as _};

use super::{Drafted, Place};

/// Lines of a file that the user has chosen in an editor.
#[derive(Clone)]
pub(crate) struct Chosen {
    pub buffer: Entity<Buffer>,
    /// Counted from 0.
    pub rows: Range<u32>,
}

impl Chosen {
    /// Lines that the branch has removed are not in the file, so those next to them stand
    /// in for them. What was there goes along as the text from before.
    pub fn in_editor(
        editor: &Editor,
        range: Range<multi_buffer::Anchor>,
        cx: &App,
    ) -> Option<Self> {
        let multi_buffer = editor.buffer().read(cx);
        let snapshot = multi_buffer.snapshot(cx);
        let first = range.start.to_point(&snapshot).row;
        let last = range.end.to_point(&snapshot).row;
        let row_in_file = |row: u32| {
            let info = snapshot.row_infos(MultiBufferRow(row)).next()?;
            let is_removed = info.diff_status.is_some_and(|status| status.is_deleted());
            (!is_removed).then_some((info.buffer_id?, info.buffer_row?))
        };
        let mut chosen = (first..=last).filter_map(row_in_file);
        let (file, start) = chosen
            .next()
            .or_else(|| (last + 1..=snapshot.max_row().0).find_map(row_in_file))
            .or_else(|| (0..first).rev().find_map(row_in_file))?;
        let same_file = chosen.filter(|(its, _)| *its == file);
        let end = same_file.map(|(_, row)| row).next_back().unwrap_or(start);
        Some(Self {
            buffer: multi_buffer.buffer(file)?,
            rows: start..end + 1,
        })
    }

    pub(super) fn described(&self, file: PathBuf, cx: &App) -> (Subject, Place) {
        let buffer = self.buffer.read(cx).snapshot();
        let about = Subject::Lines {
            file,
            first: self.rows.start + 1,
            last: self.rows.end,
            code: text_of(&buffer, &self.rows),
            before: None,
            has_changed: false,
        };
        let place = Place::Found(self.buffer.clone(), anchored(&buffer, &self.rows));
        (about, place)
    }

    pub(super) fn text_before(&self, diff: &Entity<BufferDiff>, cx: &App) -> Option<String> {
        let buffer = self.buffer.read(cx).snapshot();
        let diff = diff.read(cx).snapshot(cx);
        let base = diff.base_text();
        let whole = buffer.anchor_before(Point::zero())..buffer.anchor_after(buffer.max_point());
        let its = diff
            .hunks_intersecting_range(whole, &buffer)
            .filter(|hunk| {
                let (start, end) = (hunk.range.start.row, hunk.range.end.row);
                match start == end {
                    true => self.rows.contains(&start),
                    false => start < self.rows.end && self.rows.start < end,
                }
            });
        let before = its.map(|hunk| {
            let text = base.text_for_range(hunk.diff_base_byte_range);
            text.collect::<String>()
        });
        let before = before.collect::<String>();
        let before = before.trim_end();
        (!before.is_empty()).then(|| before.to_owned())
    }
}

impl Drafted {
    pub fn place(&self) -> Option<(&Entity<Buffer>, &Range<language::Anchor>)> {
        match &self.place {
            Place::Found(buffer, range) => Some((buffer, range)),
            Place::Unknown | Place::Gone => None,
        }
    }

    pub fn is_about_a_screen(&self) -> bool {
        matches!(self.about, Subject::Screen { .. })
    }

    /// Whether what the comment is about is not what the user read.
    pub fn is_outdated(&self, cx: &App) -> bool {
        matches!(self.place, Place::Gone)
            || matches!(self.as_it_is_now(cx), Subject::Lines { has_changed, .. } if has_changed)
    }

    /// With the lines where they are by now, and the code as the user read it.
    pub fn as_it_is_now(&self, cx: &App) -> Subject {
        let mut about = self.about.clone();
        let Subject::Lines {
            first,
            last,
            code,
            has_changed,
            ..
        } = &mut about
        else {
            return about;
        };
        match &self.place {
            Place::Unknown => {}
            Place::Gone => *has_changed = true,
            Place::Found(buffer, range) => {
                let buffer = buffer.read(cx).snapshot();
                let rows = rows_of(&buffer, range);
                *has_changed = text_of(&buffer, &rows) != *code;
                (*first, *last) = (rows.start + 1, rows.end);
            }
        }
        about
    }

    /// In the order of the files, and of the lines in each. What is about no line comes
    /// last.
    pub fn position(&self, cx: &App) -> (bool, PathBuf, u32) {
        match self.as_it_is_now(cx) {
            Subject::Lines { file, first, .. } => (false, file, first),
            Subject::Screen { .. } => (true, PathBuf::new(), 0),
        }
    }

    pub(super) fn find(&mut self, buffer: Option<&Entity<Buffer>>, cx: &App) {
        let Subject::Lines { first, code, .. } = &self.about else {
            return;
        };
        let found = buffer.and_then(|buffer| {
            let snapshot = buffer.read(cx).snapshot();
            let rows = nearest(&snapshot.text(), code, first.saturating_sub(1))?;
            Some(Place::Found(buffer.clone(), anchored(&snapshot, &rows)))
        });
        self.place = found.unwrap_or(Place::Gone);
    }
}

fn anchored(buffer: &BufferSnapshot, rows: &Range<u32>) -> Range<language::Anchor> {
    let last = rows.end.saturating_sub(1);
    let end = Point::new(last, buffer.line_len(last));
    buffer.anchor_after(Point::new(rows.start, 0))..buffer.anchor_before(end)
}

fn rows_of(buffer: &BufferSnapshot, range: &Range<language::Anchor>) -> Range<u32> {
    use language::ToPoint as _;
    range.start.to_point(buffer).row..range.end.to_point(buffer).row + 1
}

fn text_of(buffer: &BufferSnapshot, rows: &Range<u32>) -> String {
    let last = rows.end.saturating_sub(1);
    let end = Point::new(last, buffer.line_len(last));
    buffer
        .text_for_range(Point::new(rows.start, 0)..end)
        .collect()
}

/// The lines that read like `code`, as near as possible to where they were.
fn nearest(text: &str, code: &str, row: u32) -> Option<Range<u32>> {
    let lines = text.split('\n').collect::<Vec<_>>();
    let code = code.split('\n').collect::<Vec<_>>();
    let found = lines.windows(code.len()).enumerate();
    let found = found.filter(|(_, window)| *window == code);
    let (start, _) = found.min_by_key(|(start, _)| start.abs_diff(row as usize))?;
    Some(start as u32..(start + code.len()) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_found_again_where_they_are_now() {
        let text = "a\n}\nb\nc\n}\nd";
        assert_eq!(nearest(text, "b\nc", 0), Some(2..4));
        assert_eq!(nearest(text, "}", 1), Some(1..2));
        assert_eq!(nearest(text, "}", 5), Some(4..5));
        assert_eq!(nearest(text, "b\nd", 2), None);
    }
}
