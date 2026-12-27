mod files;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use agent_hub_client::TerminalScreen;
use alacritty_terminal::Term;
use alacritty_terminal::event::{EventListener, WindowSize};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, NamedColor};

use self::files::Files;

use super::screen::resolve;

pub(super) struct Capture {
    folder: PathBuf,
    command: Option<String>,
    last: Option<TerminalScreen>,
    /// Whether that is of a program with the whole screen to itself, as an editor has.
    is_full_screen: bool,
    files: Files,
}

impl Capture {
    pub(super) fn new(folder: &Path, command: Option<&str>) -> Self {
        Self {
            folder: folder.to_owned(),
            command: command.map(str::to_owned),
            last: None,
            is_full_screen: false,
            files: Files::default(),
        }
    }

    pub(super) fn keeps_screen(&self) -> bool {
        self.command.is_some()
    }

    pub(super) fn changed_files(&mut self) -> Option<String> {
        self.files.changes(&self.folder).names()
    }

    pub(super) fn record(
        &mut self,
        ansi: Option<String>,
        size: WindowSize,
        is_full_screen: bool,
        has_quit: bool,
    ) {
        self.files.after_look(&self.folder);
        // Whoever looks at a program carefully also quits it, and it takes its screen away
        // then. What counts is what it showed before. A crash is worth seeing instead.
        if has_quit && (ansi.is_none() || self.is_full_screen && !is_full_screen) {
            return;
        }
        self.is_full_screen = is_full_screen;
        self.last = ansi.and_then(|ansi| {
            let screen = TerminalScreen {
                command: self.command.clone()?,
                columns: size.num_cols,
                rows: size.num_lines,
                ansi,
                changes: Default::default(),
            };
            screen.fits().then_some(screen)
        });
    }

    pub(super) fn hand_in(&mut self) -> Option<TerminalScreen> {
        let mut screen = self.last.clone()?;
        screen.changes = self.files.changes(&self.folder);
        screen.fits().then_some(screen)
    }
}

// Reconstruct only visible cells. Raw PTY output could also contain clipboard requests,
// terminal titles, hyperlinks or values the program has already erased.
pub(super) fn encode(terminal: &Term<impl EventListener>) -> Option<String> {
    let mut text = String::new();
    let colors = terminal.colors();
    let mut position = None;
    let mut style = None;
    for cell in terminal.grid().display_iter() {
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            continue;
        }
        let flags = cell.flags
            & (Flags::BOLD
                | Flags::DIM
                | Flags::ITALIC
                | Flags::ALL_UNDERLINES
                | Flags::INVERSE
                | Flags::STRIKEOUT);
        let blank = cell.flags.contains(Flags::HIDDEN) || cell.c.is_control();
        let background = cell.bg != Color::Named(NamedColor::Background)
            || colors[NamedColor::Background].is_some();
        if (blank || (cell.c == ' ' && cell.zerowidth().is_none()))
            && !background
            && !flags.intersects(Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
        {
            continue;
        }
        let row = cell.point.line.0;
        let column = cell.point.column.0;
        if position != Some((row, column)) {
            write!(text, "\x1b[{};{}H", row + 1, column + 1).ok()?;
        }
        let next = (cell.fg, cell.bg, flags);
        if style != Some(next) {
            text.push_str("\x1b[0");
            for (flag, code) in [
                (Flags::BOLD, ";1"),
                (Flags::DIM, ";2"),
                (Flags::ITALIC, ";3"),
                (Flags::ALL_UNDERLINES, ";4"),
                (Flags::INVERSE, ";7"),
                (Flags::STRIKEOUT, ";9"),
            ] {
                if flags.intersects(flag) {
                    text.push_str(code);
                }
            }
            for (color, default, code) in [
                (cell.fg, NamedColor::Foreground, 38),
                (cell.bg, NamedColor::Background, 48),
            ] {
                let index = match color {
                    Color::Named(name) => Some(name as usize),
                    Color::Indexed(index) => Some(usize::from(index)),
                    Color::Spec(_) => None,
                };
                if let Some(index @ 0..=15) = index
                    && colors[index].is_none()
                {
                    write!(text, ";{code};5;{index}").ok()?;
                } else if color != Color::Named(default) || colors[default].is_some() {
                    let [red, green, blue] = resolve(color, colors);
                    write!(text, ";{code};2;{red};{green};{blue}").ok()?;
                }
            }
            text.push('m');
            style = Some(next);
        }
        let width = if cell.flags.contains(Flags::WIDE_CHAR) {
            2
        } else {
            1
        };
        if blank {
            text.push_str(if width == 2 { "  " } else { " " });
        } else {
            text.push(cell.c);
            text.extend(
                cell.zerowidth()
                    .unwrap_or_default()
                    .iter()
                    .filter(|c| !c.is_control()),
            );
        }
        position = Some((row, column + width));
        if text.len() > TerminalScreen::MAX_BYTES {
            return None;
        }
    }
    if text.is_empty() {
        return None;
    }
    text.push_str("\x1b[0m");
    Some(text)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::{Config, test::TermSize};
    use alacritty_terminal::vte::ansi::Processor;

    use serde_json::json;
    use smol::process::Command;
    use std::fs;

    use crate::look::Look;
    use crate::look::screen::describe;

    fn terminal(bytes: &str) -> Term<VoidListener> {
        let mut term = Term::new(Config::default(), &TermSize::new(80, 18), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, bytes.as_bytes());
        term
    }

    #[test]
    fn only_visible_cells_are_replayed_with_their_colours_and_widths() {
        let term = terminal(concat!(
            "\x1b]0;title\x07erased\r\x1b[2K",
            "\x1b[1;38;2;10;90;200;48;5;22m  東京  \x1b[0m  Cafe\u{301}",
            "\x1b[6;3H\x1b[7;31;43mRun\x1b[0m\x1b[8mhidden\x1b[0m",
            "\x1b[18;80H!"
        ));
        let ansi = encode(&term).unwrap();
        assert!(!ansi.contains("erased") && !ansi.contains("hidden") && !ansi.contains("title"));
        let replayed = terminal(&ansi);
        assert!(describe(&term) == describe(&replayed), "{ansi:?}");
        assert!(encode(&terminal("")).is_none());
    }

    #[test]
    fn basic_colours_still_belong_to_the_terminal_after_replay() {
        let mut input = String::new();
        for index in 0..16 {
            write!(input, "\x1b[38;5;{index};48;5;{}mx", 15 - index).unwrap();
        }
        input.push_str("\x1b[97;44my\x1b[33;107mz");
        let encoded = encode(&terminal(&input)).unwrap();
        let replayed = terminal(&encoded);
        let mut cells = replayed.grid().display_iter();
        for index in 0..16 {
            let cell = cells.next().unwrap();
            assert_eq!(cell.fg, Color::Indexed(index));
            assert_eq!(cell.bg, Color::Indexed(15 - index));
        }
        for (foreground, background) in [(15, 4), (3, 15)] {
            let cell = cells.next().unwrap();
            assert_eq!(cell.fg, Color::Indexed(foreground));
            assert_eq!(cell.bg, Color::Indexed(background));
        }
        assert_eq!(encode(&replayed).unwrap(), encoded);
    }

    #[test]
    fn the_programs_own_palette_and_extended_colours_are_absolute() {
        let input = "\x1b]4;4;rgb:12/34/56\x07\x1b[34;48;5;4mx\x1b[38;5;196;48;2;1;2;3my";
        let encoded = encode(&terminal(input)).unwrap();
        assert!(
            encoded.contains("38;2;18;52;86;48;2;18;52;86"),
            "{encoded:?}"
        );
        assert!(encoded.contains("38;2;255;0;0;48;2;1;2;3"), "{encoded:?}");
    }

    fn size() -> WindowSize {
        WindowSize {
            num_cols: 80,
            num_lines: 18,
            cell_width: 8,
            cell_height: 16,
        }
    }

    #[test]
    fn the_last_frame_wins_even_if_the_program_later_clears_the_screen() {
        let folder = repository();
        let mut capture = Capture::new(folder.path(), Some("demo"));
        let mut term = terminal("seen");
        capture.record(encode(&term), size(), false, false);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, b"\x1b[2J");
        let frame = capture.hand_in().unwrap();
        assert!(frame.ansi.contains("seen"));
        assert!(frame.changes.is_empty());
        capture.record(encode(&term), size(), false, false);
        assert!(capture.hand_in().is_none());
    }

    #[test]
    fn without_git_the_screen_is_never_shown_as_current() {
        let folder = tempfile::tempdir().unwrap();
        let mut capture = Capture::new(folder.path(), Some("demo"));
        capture.record(encode(&terminal("seen")), size(), false, false);
        assert!(capture.hand_in().unwrap().changes.unknown);
    }

    pub(in crate::look) fn repository() -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            assert!(
                smol::block_on(
                    Command::new("git")
                        .current_dir(folder.path())
                        .args(args)
                        .status()
                )
                .unwrap()
                .success()
            );
        };
        git(&["init", "-q"]);
        fs::write(folder.path().join(".gitignore"), "/target/\n").unwrap();
        fs::write(folder.path().join("tracked"), "source").unwrap();
        git(&["add", ".gitignore", "tracked"]);
        folder
    }

    fn in_folder<'a>(
        look: &'a Look,
        folder: &'a Path,
    ) -> impl Fn(serde_json::Value) -> String + 'a {
        |value| {
            look.in_folder(folder, serde_json::from_value(value).unwrap())
                .unwrap()
        }
    }

    #[test]
    fn an_edit_between_looks_ages_even_an_exited_program() {
        let folder = repository();
        let look = Look::default();
        let show = in_folder(&look, folder.path());
        show(json!({"command":"cat tracked"}));
        fs::write(folder.path().join("tracked"), "edited").unwrap();
        let reply = show(json!({}));
        let saved = look.finish(Ok).unwrap().unwrap();
        assert!(saved.changes.paths == ["tracked"]);
        assert!(saved.ansi.contains("source"));
        assert_eq!(
            reply,
            "100 × 30, ended with 0, screen unchanged\nChanged after this program started: tracked"
        );
    }

    #[test]
    fn an_edit_between_looks_stays_visible_after_keys() {
        let folder = repository();
        let look = Look::default();
        let show = in_folder(&look, folder.path());
        let command = "echo ready; read -r answer; echo done";
        show(json!({"command":command}));
        fs::write(folder.path().join("tracked"), "edited").unwrap();
        let reply = show(json!({"keys":["enter"]}));
        assert!(
            reply.contains("Changed after this program started: tracked"),
            "{reply}"
        );
        assert!(show(json!({})).contains("Changed after this program started: tracked"));
        assert!(look.finish(Ok).unwrap().unwrap().changes.paths == ["tracked"]);
    }

    #[test]
    fn a_program_can_write_its_own_data_while_taking_input() {
        let folder = repository();
        let look = Look::default();
        let show = in_folder(&look, folder.path());
        let command = "echo ready; read -r answer; echo data > new.db; echo done";
        show(json!({"command":command}));
        let reply = show(json!({"keys":["enter"]}));
        assert!(folder.path().join("new.db").is_file());
        assert!(reply.ends_with("done"), "{reply}");
        assert!(!show(json!({})).contains("Changed after"));
        assert!(look.finish(Ok).unwrap().unwrap().changes.is_empty());
    }

    #[test]
    fn starting_again_clears_the_warning_even_if_the_first_screen_was_blank() {
        let folder = repository();
        let look = Look::default();
        let show = in_folder(&look, folder.path());
        show(json!({"command":"true"}));
        fs::write(folder.path().join("tracked"), "edited").unwrap();
        assert!(show(json!({})).contains("Changed after"));
        let reply = show(json!({"command":"cat tracked"}));
        assert!(reply.ends_with("edited"), "{reply}");
        assert!(look.finish(Ok).unwrap().unwrap().changes.is_empty());
    }

    #[test]
    fn edits_accumulate_once_through_finish_with_at_most_five_names() {
        let folder = repository();
        let mut capture = Capture::new(folder.path(), Some("demo"));
        capture.record(Some("seen".into()), size(), false, false);
        for name in ["README.md", "test_cases.py"] {
            fs::write(folder.path().join(name), "first").unwrap();
        }
        assert_eq!(
            capture.changed_files().as_deref(),
            Some("README.md, test_cases.py")
        );
        fs::write(folder.path().join("program.db"), "data").unwrap();
        capture.record(Some("seen again".into()), size(), false, false);
        for name in ["README.md", "a", "b", "c", "d"] {
            fs::write(folder.path().join(name), "more").unwrap();
        }
        let changes = capture.hand_in().unwrap().changes;
        assert_eq!(changes.total, 6);
        assert_eq!(
            changes.names().as_deref(),
            Some("README.md, a, b, c, d (6 files total)")
        );
    }

    #[test]
    fn an_ignored_build_after_looking_keeps_the_screen_current() {
        let folder = repository();
        let mut capture = Capture::new(folder.path(), Some("demo"));
        capture.record(encode(&terminal("seen")), size(), false, false);
        let target = folder.path().join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("build output"), "compiled").unwrap();
        assert!(capture.hand_in().unwrap().changes.is_empty());
        fs::remove_file(folder.path().join("tracked")).unwrap();
        assert_eq!(capture.hand_in().unwrap().changes.paths, ["tracked"]);
        let mut capture = Capture::new(folder.path(), Some("demo"));
        capture.record(encode(&terminal("seen")), size(), false, false);
        assert!(capture.hand_in().unwrap().changes.is_empty());
    }

    #[test]
    fn edits_additions_and_deletions_in_subfolders_age_a_screen() {
        let folder = repository();
        let sub = folder.path().join("sub");
        fs::create_dir(&sub).unwrap();
        let file = sub.join("source\nwith space");
        let term = terminal("seen");
        for edit in ["create", "replace", "remove"] {
            let mut capture = Capture::new(folder.path(), Some("demo"));
            capture.record(encode(&term), size(), false, false);
            assert!(capture.hand_in().unwrap().changes.is_empty());
            if edit == "remove" {
                fs::remove_file(&file).unwrap();
            } else {
                fs::write(&file, edit).unwrap();
            }
            let changes = capture.hand_in().unwrap().changes;
            assert_eq!(
                changes.names().as_deref(),
                Some("sub/source\\nwith space"),
                "{edit}"
            );
        }
    }
}
