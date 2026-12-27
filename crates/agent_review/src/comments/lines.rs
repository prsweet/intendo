//! Which lines a comment is about, now and after they have moved.

use std::cmp::Reverse;
use std::ops::Range;
use std::path::PathBuf;

use agent_hub_client::Subject;
use buffer_diff::BufferDiff;
use editor::Editor;
use gpui::{App, Entity};
use language::{Buffer, BufferSnapshot, Point};
use multi_buffer::{MultiBufferRow, ToPoint as _};
use serde::{Deserialize, Serialize};

use super::{Drafted, Place};

/// How many lines are kept from each side of a comment.
const SURROUNDINGS: usize = 2;

/// The lines next to a comment. A file has many lines like `return false;`, and this tells
/// one from another.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Surroundings {
    above: Vec<String>,
    below: Vec<String>,
}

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
            Place::Found(buffer, range) | Place::Similar(buffer, range) => Some((buffer, range)),
            Place::Unknown | Place::Gone => None,
        }
    }

    pub(super) fn lines(&self, cx: &App) -> Option<Chosen> {
        let (buffer, range) = self.place()?;
        Some(Chosen {
            buffer: buffer.clone(),
            rows: rows_of(&buffer.read(cx).snapshot(), range),
        })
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
            place @ (Place::Found(buffer, range) | Place::Similar(buffer, range)) => {
                let buffer = buffer.read(cx).snapshot();
                let rows = rows_of(&buffer, range);
                let is_similar = matches!(place, Place::Similar(..));
                *has_changed = is_similar || text_of(&buffer, &rows) != *code;
                (*first, *last) = (rows.start + 1, rows.end);
            }
        }
        about
    }

    /// What is next to it by now.
    pub(super) fn surroundings_now(&self, cx: &App) -> Surroundings {
        match self.place() {
            Some((buffer, range)) => {
                let buffer = buffer.read(cx).snapshot();
                let text = buffer.text();
                let lines = text.split('\n').collect::<Vec<_>>();
                Surroundings::of(&rows_of(&buffer, range), &lines)
            }
            None => self.surroundings.clone(),
        }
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
            let row = first.saturating_sub(1);
            let (rows, is_sure) = found_again(&snapshot.text(), code, row, &self.surroundings)?;
            let range = anchored(&snapshot, &rows);
            Some(match is_sure {
                true => Place::Found(buffer.clone(), range),
                false => Place::Similar(buffer.clone(), range),
            })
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

impl Surroundings {
    fn of(rows: &Range<u32>, lines: &[&str]) -> Self {
        // A bracket is next to everything.
        let says_something = |line: &&&str| line.chars().any(char::is_alphanumeric);
        let some = |lines: &mut dyn Iterator<Item = &&str>| {
            let lines = lines.filter(says_something).take(SURROUNDINGS);
            lines.map(|line| line.trim().to_owned()).collect()
        };
        let above = lines.get(..rows.start as usize).unwrap_or_default();
        let below = lines.get(rows.end as usize..).unwrap_or_default();
        Self {
            above: some(&mut above.iter().rev()),
            below: some(&mut below.iter()),
        }
    }

    fn len(&self) -> usize {
        self.above.len() + self.below.len()
    }

    /// How many of these lines are still there.
    fn kept_in(&self, other: &Self) -> usize {
        let above = self.above.iter().filter(|line| other.above.contains(line));
        let below = self.below.iter().filter(|line| other.below.contains(line));
        above.count() + below.count()
    }
}

/// The lines that read like `code` in the same surroundings, as near as possible to where
/// they were, and whether these are all the same. Somebody may have worked there.
fn found_again(
    text: &str,
    code: &str,
    row: u32,
    surroundings: &Surroundings,
) -> Option<(Range<u32>, bool)> {
    let lines = text.split('\n').collect::<Vec<_>>();
    let code = code.split('\n').collect::<Vec<_>>();
    let same = lines.windows(code.len()).enumerate();
    let same = same.filter(|(_, window)| *window == code);
    let same = same.map(|(start, _)| {
        let rows = start as u32..(start + code.len()) as u32;
        let kept = surroundings.kept_in(&Surroundings::of(&rows, &lines));
        (rows, kept)
    });
    let found = same.filter(|(_, kept)| kept * 2 >= surroundings.len());
    let nearest = |(rows, kept): &(Range<u32>, usize)| (Reverse(*kept), rows.start.abs_diff(row));
    let (rows, kept) = found.min_by_key(nearest)?;
    Some((rows, kept == surroundings.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next_to(rows: Range<u32>, text: &str) -> Surroundings {
        Surroundings::of(&rows, &text.split('\n').collect::<Vec<_>>())
    }

    #[test]
    fn lines_are_found_again_where_they_are_now() {
        let before = "a\nb\nc\nd";
        let next_to_b = next_to(1..2, before);
        let find = |text: &str| found_again(text, "b", 1, &next_to_b);
        assert_eq!(find(before), Some((1..2, true)));
        assert_eq!(find("0\n0\na\nb\nc"), Some((3..4, false)));
        assert_eq!(find("a\nb\nother"), None);
        assert_eq!(find("a\nc\nd"), None);
        let alone = found_again("b", "b", 0, &Surroundings::default());
        assert_eq!(alone, Some((0..1, true)));
    }

    #[test]
    fn the_same_words_elsewhere_are_not_meant() {
        let text = "fn paid() {\n    if late {\n        return false;\n    }\n    true\n}\n\n\
                    fn sent() {\n    if lost {\n        return false;\n    }\n    found()\n}\n";
        let in_paid = |text: &str| next_to(2..3, text);
        let find = |text: &str, next_to| found_again(text, "        return false;", 2, &next_to);
        assert_eq!(find(text, in_paid(text)), Some((2..3, true)));
        // Somebody has written much above it.
        let moved = format!("{}{text}", "use this;\n".repeat(20));
        assert_eq!(find(&moved, in_paid(text)), Some((22..23, true)));
        let change = |text: &str| text.replacen("return false;", "return is_paid;", 1);
        assert_eq!(find(&change(text), in_paid(text)), None);

        // It may have moved there, or not.
        let alike = text
            .replace("if lost", "if late")
            .replace("found()", "true");
        let found = find(&change(&alike), in_paid(&alike));
        assert_eq!(found, Some((9..10, false)));
    }
}
