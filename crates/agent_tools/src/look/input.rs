//! What a step sends to the program, as the terminal of a user would.

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use anyhow::{Result, bail};

use super::Step;

/// Finds what is wrong whatever is on the screen.
pub(super) fn check(step: &Step) -> Result<()> {
    if step.click.is_some() && step.hover.is_some() {
        bail!("Click or hover in one step, not both.");
    }
    keys(&step.keys, false)?;
    Ok(())
}

pub(super) fn is_empty(step: &Step) -> bool {
    step.click.is_none() && step.hover.is_none() && step.text.is_empty() && step.keys.is_empty()
}

pub(super) fn bytes(terminal: &Term<impl EventListener>, step: &Step) -> Result<Vec<u8>> {
    let mut bytes = match (&step.click, &step.hover) {
        (Some(place), _) => mouse(terminal, place, true)?,
        (None, Some(place)) => mouse(terminal, place, false)?,
        (None, None) => Vec::new(),
    };
    bytes.extend(step.text.as_bytes());
    let application_cursor = terminal.mode().contains(TermMode::APP_CURSOR);
    bytes.extend(keys(&step.keys, application_cursor)?);
    Ok(bytes)
}

fn mouse(terminal: &Term<impl EventListener>, place: &str, clicks: bool) -> Result<Vec<u8>> {
    const LEFT: u8 = 0;
    const MOVES: u8 = 35;
    let mode = terminal.mode();
    let hears_moves = mode.contains(TermMode::MOUSE_MOTION);
    if clicks && !mode.intersects(TermMode::MOUSE_MODE) {
        bail!("The program doesn't listen to the mouse, use keys.");
    }
    if !clicks && !hears_moves {
        bail!("The program doesn't listen to where the mouse is.");
    }
    let (column, line) = find(terminal, place)?;
    let mut bytes = Vec::new();
    let mut send = |button: u8, is_release: bool| -> Result<()> {
        if mode.contains(TermMode::SGR_MOUSE) {
            let end = if is_release { 'm' } else { 'M' };
            bytes.extend(format!("\x1b[<{button};{column};{line}{end}").bytes());
            return Ok(());
        }
        // The older way says neither which button is released nor what is far away.
        let button = if is_release { 3 } else { button };
        let (Ok(column), Ok(line)) = (u8::try_from(column + 32), u8::try_from(line + 32)) else {
            bail!("The program can't hear a mouse that far away. Make the screen smaller.");
        };
        bytes.extend([0x1b, b'[', b'M', button + 32, column, line]);
        Ok(())
    };
    if hears_moves {
        send(MOVES, false)?;
    }
    if clicks {
        send(LEFT, false)?;
        send(LEFT, true)?;
    }
    Ok(bytes)
}

/// The column and line of a place, both from 1.
fn find(terminal: &Term<impl EventListener>, place: &str) -> Result<(usize, usize)> {
    if let Some((column, line)) = place.split_once(',')
        && let (Ok(column), Ok(line)) = (column.trim().parse(), line.trim().parse())
    {
        let (columns, lines) = (terminal.columns(), terminal.screen_lines());
        if !(1..=columns).contains(&column) || !(1..=lines).contains(&line) {
            bail!("{place} is not on the screen, which has {columns} columns and {lines} lines.");
        }
        return Ok((column, line));
    }
    if place.trim().is_empty() {
        bail!("Say which words to click, or a cell such as \"12,5\".");
    }
    let mut lines = vec![(String::new(), Vec::new()); terminal.screen_lines()];
    for cell in terminal.grid().display_iter() {
        if !cell.flags.contains(Flags::WIDE_CHAR_SPACER)
            && let Ok(line) = usize::try_from(cell.point.line.0)
            && let Some((words, columns)) = lines.get_mut(line)
        {
            columns.push((words.len(), cell.point.column.0 + 1));
            // Nobody can click what they can't see.
            if cell.flags.contains(Flags::HIDDEN) {
                words.push(' ');
            } else {
                words.push(cell.c);
                words.extend(cell.zerowidth().unwrap_or_default());
            }
        }
    }
    let mut found = Vec::new();
    for (line, (words, columns)) in lines.iter().enumerate() {
        for (start, _) in words.match_indices(place) {
            let middle = start + place.len() / 2;
            let cell = columns.iter().rev().find(|(at, _)| *at <= middle);
            found.extend(cell.map(|(_, column)| (*column, line + 1)));
        }
    }
    match found.as_slice() {
        [] => bail!("{place:?} is not on the screen."),
        [cell] => Ok(*cell),
        cells => {
            let cells = cells.iter().take(6);
            let cells = cells.map(|(column, line)| format!("\"{column},{line}\""));
            let cells = cells.collect::<Vec<_>>().join(", ");
            bail!("{place:?} is on the screen more than once. Say which: {cells}.")
        }
    }
}

fn keys(names: &[String], application_cursor: bool) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    for key in names {
        let name = key.to_ascii_lowercase();
        let mut parts = name.split('+').collect::<Vec<_>>();
        let last = parts.pop().unwrap_or_default();
        let mut modifier = 0;
        for part in parts {
            modifier |= match part {
                "shift" => 1,
                "alt" => 2,
                "ctrl" | "control" => 4,
                _ => bail!("Unknown modifier in {key}. Use ctrl, alt or shift."),
            };
        }
        let shift = modifier & 1 != 0;
        let alt = modifier & 2 != 0;
        let control = modifier & 4 != 0;
        let modifier = modifier + 1;
        let special = match last {
            "up" => "A",
            "down" => "B",
            "right" => "C",
            "left" => "D",
            "home" => "H",
            "end" => "F",
            "insert" => "2~",
            "del" | "delete" => "3~",
            "pageup" | "pgup" => "5~",
            "pagedown" | "pgdn" => "6~",
            "f1" => "P",
            "f2" => "Q",
            "f3" => "R",
            "f4" => "S",
            "f5" => "15~",
            "f6" => "17~",
            "f7" => "18~",
            "f8" => "19~",
            "f9" => "20~",
            "f10" => "21~",
            "f11" => "23~",
            "f12" => "24~",
            _ => "",
        };
        if !special.is_empty() {
            let sequence = if let Some(number) = special.strip_suffix('~') {
                if modifier == 1 {
                    format!("\x1b[{special}")
                } else {
                    format!("\x1b[{number};{modifier}~")
                }
            } else if modifier != 1 {
                format!("\x1b[1;{modifier}{special}")
            } else if application_cursor || last.starts_with('f') {
                format!("\x1bO{special}")
            } else {
                format!("\x1b[{special}")
            };
            bytes.extend(sequence.bytes());
            continue;
        }
        if alt {
            bytes.push(0x1b);
        }
        let code = match last {
            "enter" | "return" => b'\r',
            "esc" | "escape" => 0x1b,
            "tab" if shift => {
                bytes.extend(b"\x1b[Z");
                continue;
            }
            "tab" => b'\t',
            "backspace" => 0x7f,
            "space" => b' ',
            "backslash" => b'\\',
            _ => match last.as_bytes() {
                [byte] if byte.is_ascii_graphic() => *byte,
                _ => bail!(
                    "Unknown key {key:?}. Try enter, esc, up or ctrl+c, or send words as text."
                ),
            },
        };
        bytes.push(if control {
            code & 0x1f
        } else if shift {
            code.to_ascii_uppercase()
        } else {
            code
        });
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::{Config, test::TermSize};
    use alacritty_terminal::vte::ansi::Processor;

    use super::*;

    fn terminal(bytes: &str) -> Term<VoidListener> {
        let mut terminal = Term::new(Config::default(), &TermSize::new(300, 9), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut terminal, bytes.as_bytes());
        terminal
    }

    fn click(place: &str) -> Step {
        Step {
            click: Some(place.into()),
            ..Step::default()
        }
    }

    #[test]
    fn key_names_use_terminal_cursor_mode() {
        let names = ["enter", "esc", "up", "ctrl+c", "alt+x", "shift+tab", "f5"].map(String::from);
        assert_eq!(
            keys(&names, false).unwrap(),
            b"\r\x1b\x1b[A\x03\x1bx\x1b[Z\x1b[15~"
        );
        assert_eq!(keys(&["up".into()], true).unwrap(), b"\x1bOA");
    }

    #[test]
    fn a_place_is_words_that_are_there_once_or_a_cell() {
        let terminal = terminal("Yes No\r\n東京 No\r\nCafe\u{301} [ok]");
        assert_eq!(find(&terminal, "Yes").unwrap(), (2, 1));
        assert_eq!(find(&terminal, "東京").unwrap(), (3, 2));
        assert_eq!(find(&terminal, "[ok]").unwrap(), (8, 3));
        assert_eq!(find(&terminal, "300, 9").unwrap(), (300, 9));
        let refused = |place| find(&terminal, place).unwrap_err().to_string();
        assert!(refused("No").ends_with("Say which: \"6,1\", \"7,2\"."));
        assert!(refused("301,9").contains("300 columns and 9 lines"));
        assert!(refused("0,1").contains("not on the screen"));
        assert!(refused("Maybe").contains("not on the screen"));
        assert!(refused(" ").contains("Say which words"));
        let secret = self::terminal("\x1b[8m[Delete]\x1b[0m [Run]");
        assert!(find(&secret, "[Delete]").is_err());
        assert_eq!(find(&secret, "[Run]").unwrap(), (12, 1));
    }

    #[test]
    fn a_program_hears_the_mouse_only_as_it_asked_for_it() {
        let sent = |asked: &str, step: &Step| bytes(&terminal(asked), step);
        assert!(sent("", &click("9,2")).is_err());
        // Clicks only, in the older way, which ends at column 223.
        let old = "\x1b[?1000h";
        assert_eq!(sent(old, &click("9,2")).unwrap(), b"\x1b[M )\"\x1b[M#)\"");
        assert!(sent(old, &click("224,2")).is_err());
        let hover = Step {
            hover: Some("9,2".into()),
            ..Step::default()
        };
        assert!(sent(old, &hover).is_err());
        let new = "\x1b[?1003h\x1b[?1006h";
        assert_eq!(sent(new, &hover).unwrap(), b"\x1b[<35;9;2M");
        let typed = Step {
            text: "a".into(),
            keys: vec!["enter".into()],
            ..click("224,2")
        };
        assert_eq!(
            sent("\x1b[?1000h\x1b[?1006h", &typed).unwrap(),
            b"\x1b[<0;224;2M\x1b[<0;224;2ma\r"
        );
    }
}
