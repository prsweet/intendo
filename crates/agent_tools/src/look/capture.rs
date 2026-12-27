use std::collections::hash_map::DefaultHasher;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use agent_hub_client::TerminalScreen;
use alacritty_terminal::Term;
use alacritty_terminal::event::{EventListener, WindowSize};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, NamedColor};

use anyhow::{Context as _, Result, bail};
use smol::process::Command;

use super::screen::resolve;

pub(super) struct Capture {
    folder: PathBuf,
    command: String,
    last: Option<(Option<u64>, TerminalScreen)>,
}

impl Capture {
    pub(super) fn new(folder: &Path, command: &str) -> Self {
        Self {
            folder: folder.to_owned(),
            command: command.to_owned(),
            last: None,
        }
    }

    pub(super) fn record(&mut self, ansi: Option<String>, size: WindowSize) {
        self.last = ansi.and_then(|ansi| {
            let screen = TerminalScreen {
                command: self.command.clone(),
                columns: size.num_cols,
                rows: size.num_lines,
                ansi,
                outdated: false,
            };
            screen.fits().then(|| (self.fingerprint(), screen))
        });
    }

    fn fingerprint(&self) -> Option<u64> {
        fingerprint(&self.folder)
            .inspect_err(|error| log::warn!("checking for changes since the last look: {error:#}"))
            .ok()
    }

    pub(super) fn hand_in(&self) -> Option<TerminalScreen> {
        let (before, screen) = self.last.as_ref()?;
        let mut screen = screen.clone();
        screen.outdated = before.is_none() || self.fingerprint() != *before;
        Some(screen)
    }
}

fn fingerprint(folder: &Path) -> Result<u64> {
    let output = smol::block_on(
        Command::new("git")
            .current_dir(folder)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .args(["-c", "core.fsmonitor=false"])
            .args([
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ])
            .output(),
    )
    .context("listing files with git")?;
    if !output.status.success() {
        bail!("git ls-files exited with {}", output.status);
    }
    // Staging a file can change its place in git's list without changing what was run.
    let mut files = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|file| !file.is_empty())
        .collect::<Vec<_>>();
    files.sort_unstable();
    files.dedup();
    let mut hash = DefaultHasher::new();
    for file in files {
        file.hash(&mut hash);
        let path = folder.join(OsStr::from_bytes(file));
        let stamp = match fs::symlink_metadata(&path) {
            Ok(info) => Some((
                info.len(),
                info.mtime(),
                info.mtime_nsec(),
                info.ctime(),
                info.ctime_nsec(),
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
        };
        stamp.hash(&mut hash);
    }
    Ok(hash.finish())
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
        let mut capture = Capture::new(folder.path(), "demo");
        let mut term = terminal("seen");
        capture.record(encode(&term), size());
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, b"\x1b[2J");
        let frame = capture.hand_in().unwrap();
        assert!(frame.ansi.contains("seen"));
        assert!(!frame.outdated);
        capture.record(encode(&term), size());
        assert!(capture.hand_in().is_none());
    }

    #[test]
    fn without_git_the_screen_is_never_shown_as_current() {
        let folder = tempfile::tempdir().unwrap();
        let mut capture = Capture::new(folder.path(), "demo");
        capture.record(encode(&terminal("seen")), size());
        assert!(capture.hand_in().unwrap().outdated);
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

    #[test]
    fn an_ignored_build_after_looking_keeps_the_screen_current() {
        let folder = repository();
        let mut capture = Capture::new(folder.path(), "demo");
        capture.record(encode(&terminal("seen")), size());
        let target = folder.path().join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("build output"), "compiled").unwrap();
        assert!(!capture.hand_in().unwrap().outdated);
        fs::remove_file(folder.path().join("tracked")).unwrap();
        assert!(capture.hand_in().unwrap().outdated);
        capture.record(encode(&terminal("seen")), size());
        assert!(!capture.hand_in().unwrap().outdated);
    }

    #[test]
    fn edits_additions_and_deletions_in_subfolders_age_a_screen() {
        let folder = repository();
        let sub = folder.path().join("sub");
        fs::create_dir(&sub).unwrap();
        let file = sub.join("source\nwith space");
        let mut capture = Capture::new(folder.path(), "demo");
        let term = terminal("seen");
        for edit in ["create", "replace", "remove"] {
            capture.record(encode(&term), size());
            assert!(!capture.hand_in().unwrap().outdated);
            if edit == "remove" {
                fs::remove_file(&file).unwrap();
            } else {
                fs::write(&file, edit).unwrap();
            }
            assert!(capture.hand_in().unwrap().outdated, "{edit}");
        }
    }
}
