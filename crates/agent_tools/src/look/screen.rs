use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

const STYLES: usize = 8;
const EXAMPLES: usize = 3;

#[derive(Default, PartialEq, Eq)]
pub(super) struct Screen {
    /// What is written on it, and after that in which colours.
    pub words: String,
    written: usize,
    cells: u64,
}

impl Screen {
    pub fn is_written_like(&self, other: &Self) -> bool {
        self.words.get(..self.written) == other.words.get(..other.written)
    }
}

pub(super) fn describe(terminal: &Term<impl EventListener>) -> Screen {
    let mut cells = DefaultHasher::new();
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut groups = HashMap::<Style, Examples>::new();
    let mut backgrounds = HashMap::<[u8; 3], usize>::new();
    let mut run = String::new();
    let mut style = None;
    let mut number = 1;
    for cell in terminal.grid().display_iter() {
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let row = cell.point.line.0 + 1;
        let next = Style::of(&cell, terminal.colors());
        if let Some(style) = next {
            *backgrounds.entry(style.paper).or_default() += 1;
        }
        if style != next || row != number {
            record(&mut groups, style, &mut run, number);
            style = next;
        }
        if row != number {
            lines.push(line.trim_end().to_owned());
            line.clear();
            number = row;
        }
        let begin = line.len();
        if cell.flags.contains(Flags::HIDDEN) {
            line.push(' ');
            if cell.flags.contains(Flags::WIDE_CHAR) {
                line.push(' ');
            }
        } else {
            line.push(cell.c);
            line.extend(cell.zerowidth().unwrap_or_default());
        }
        // Two controls can trade colours beyond the first few examples of each.
        if let Some(word) = line.get(begin..) {
            word.hash(&mut cells);
            style.hash(&mut cells);
            if style.is_some() {
                run.push_str(word);
            }
        }
    }
    record(&mut groups, style, &mut run, number);
    lines.push(line.trim_end().to_owned());
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }

    let written = lines.join("\n").len();

    let mut groups = groups.into_iter().collect::<Vec<_>>();
    // An unreadable control can be the last thing on an otherwise colourful screen.
    groups.sort_by_key(|(style, examples)| {
        (
            style.contrast() >= 3.,
            backgrounds.get(&style.paper).copied().unwrap_or_default(),
            examples.order,
        )
    });
    for (style, examples) in groups.iter().take(STYLES) {
        let mut words = examples.words.join(", ");
        if examples.count > EXAMPLES {
            words.push_str(&format!(" and {} more", examples.count - EXAMPLES));
        }
        lines.push(format!("{}: {words}", style.label()));
    }
    if groups.len() > STYLES {
        lines.push(format!("{} more styles", groups.len() - STYLES));
    }
    Screen {
        words: lines.join("\n"),
        written,
        cells: cells.finish(),
    }
}

#[derive(Default)]
struct Examples {
    order: usize,
    words: Vec<String>,
    count: usize,
}

fn record(
    groups: &mut HashMap<Style, Examples>,
    style: Option<Style>,
    run: &mut String,
    line: i32,
) {
    let words = run.trim();
    if let Some(style) = style
        // Borders have no text that needs to be readable.
        && words.chars().any(|c| !c.is_whitespace() && !('\u{2500}'..='\u{257f}').contains(&c))
    {
        let order = groups.len();
        let examples = groups.entry(style).or_insert_with(|| Examples {
            order,
            ..Examples::default()
        });
        examples.count += 1;
        if examples.words.len() < EXAMPLES {
            let mut short = words.chars().take(42).collect::<String>();
            if short.len() < words.len() {
                short.push('…');
            }
            examples.words.push(format!("{short:?} (line {line})"));
        }
    }
    run.clear();
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Style {
    ink: [u8; 3],
    paper: [u8; 3],
    flags: Flags,
}

impl Style {
    fn of(cell: &Cell, colors: &Colors) -> Option<Self> {
        let flags = cell.flags
            & (Flags::BOLD | Flags::ITALIC | Flags::ALL_UNDERLINES | Flags::STRIKEOUT | Flags::DIM);
        if flags.is_empty()
            && !cell.flags.contains(Flags::INVERSE)
            && cell.fg == Color::Named(NamedColor::Foreground)
            && cell.bg == Color::Named(NamedColor::Background)
            && colors[NamedColor::Foreground].is_none()
            && colors[NamedColor::Background].is_none()
        {
            return None;
        }
        let mut ink = resolve(cell.fg, colors);
        let mut paper = resolve(cell.bg, colors);
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut ink, &mut paper);
        }
        if flags.contains(Flags::DIM) {
            ink = ink.map(|channel| (f64::from(channel) * 0.66) as u8);
        }
        Some(Self { ink, paper, flags })
    }

    fn contrast(self) -> f64 {
        rgb(self.ink).contrast(rgb(self.paper))
    }

    fn label(self) -> String {
        let mut label = String::new();
        for (flag, word) in [
            (Flags::BOLD, "bold "),
            (Flags::ITALIC, "italic "),
            (Flags::ALL_UNDERLINES, "underlined "),
            (Flags::STRIKEOUT, "struck out "),
            (Flags::DIM, "dim "),
        ] {
            if self.flags.intersects(flag) {
                label.push_str(word);
            }
        }
        label.push_str(&format!("{} on {}", name(self.ink), name(self.paper)));
        let contrast = self.contrast();
        // The colour names alone can make two legible colours sound too similar.
        let warning = if contrast < 3. { "hard to read, " } else { "" };
        label.push_str(&format!(" ({warning}contrast {contrast:.2}:1)"));
        label
    }
}

fn rgb([r, g, b]: [u8; 3]) -> Rgb {
    Rgb { r, g, b }
}

pub(super) fn resolve(color: Color, colors: &Colors) -> [u8; 3] {
    let value = match color {
        Color::Spec(value) => value,
        Color::Named(name) => colors[name].unwrap_or_else(|| palette(name as usize)),
        Color::Indexed(index) => {
            colors[usize::from(index)].unwrap_or_else(|| palette(usize::from(index)))
        }
    };
    [value.r, value.g, value.b]
}

// This terminal has no editor theme. Use the xterm palette also when the program
// asks the terminal for its colours.
pub(super) fn palette(index: usize) -> Rgb {
    const ANSI: [[u8; 3]; 16] = [
        [0, 0, 0],
        [205, 0, 0],
        [0, 205, 0],
        [205, 205, 0],
        [0, 0, 238],
        [205, 0, 205],
        [0, 205, 205],
        [229, 229, 229],
        [127, 127, 127],
        [255, 0, 0],
        [0, 255, 0],
        [255, 255, 0],
        [92, 92, 255],
        [255, 0, 255],
        [0, 255, 255],
        [255, 255, 255],
    ];
    if let Some(value) = ANSI.get(index) {
        return rgb(*value);
    }
    let channel = |step: usize| if step == 0 { 0 } else { 55 + 40 * step as u8 };
    rgb(match index {
        16..=231 => {
            let offset = index - 16;
            [
                channel(offset / 36),
                channel(offset / 6 % 6),
                channel(offset % 6),
            ]
        }
        232..=255 => [8 + 10 * (index - 232) as u8; 3],
        257 => [0; 3],
        _ => [255; 3],
    })
}

fn name([red, green, blue]: [u8; 3]) -> String {
    let high = red.max(green).max(blue);
    let low = red.min(green).min(blue);
    if high - low < 20 {
        return match high {
            0..=22 => "black",
            23..=85 => "dark grey",
            86..=169 => "grey",
            170..=227 => "light grey",
            _ => "white",
        }
        .into();
    }
    let difference = |a, b| (f64::from(a) - f64::from(b)) / f64::from(high - low);
    let hue = if high == red {
        difference(green, blue).rem_euclid(6.)
    } else if high == green {
        2. + difference(blue, red)
    } else {
        4. + difference(red, green)
    };
    let colour = match (hue * 60.) as u16 {
        16..=44 => "orange",
        45..=74 => "yellow",
        75..=160 => "green",
        161..=196 => "cyan",
        197..=255 => "blue",
        256..=314 => "purple",
        _ if low > 105 || hue > 5.4 => "pink",
        _ => "red",
    };
    let shade = if high < 120 {
        "dark "
    } else if low > 145 && colour != "pink" {
        "light "
    } else {
        ""
    };
    format!("{shade}{colour}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::{
        event::VoidListener,
        term::{Config, test::TermSize},
        vte::ansi::Processor,
    };

    fn screen(bytes: &str) -> String {
        let mut terminal = Term::new(Config::default(), &TermSize::new(80, 18), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut terminal, bytes.as_bytes());
        describe(&terminal).words
    }

    #[test]
    fn wide_letters_take_two_columns_and_combining_marks_stay_with_the_letter() {
        let clean = screen("東京   Passed\r\nCafe\u{301}   Passed");
        assert_eq!(clean, "東京   Passed\nCafe\u{301}   Passed");
        let shifted = screen("東京     Passed\r\nCafe\u{301}   Passed");
        assert_eq!(shifted, "東京     Passed\nCafe\u{301}   Passed");
    }

    #[test]
    fn a_clipped_footer_ends_at_column_eighty() {
        let footer = screen("\x1b[?7l\x1b[18;75H[q] Qu");
        assert_eq!(
            footer,
            format!("{}{}[q] Qu", "\n".repeat(17), " ".repeat(74))
        );
    }

    #[test]
    fn only_the_dark_button_is_hard_to_read() {
        let button = |ink| {
            screen(&format!(
                "\x1b[15;3H\x1b[38;2;{ink};48;2;16;29;72m[ ▶ Run ]\x1b[0m"
            ))
        };
        let clean = button("255;255;255");
        assert!(
            clean.contains("white on dark blue (contrast 16.")
                && clean.ends_with("\"[ ▶ Run ]\" (line 15)"),
            "{clean}"
        );
        assert!(!clean.contains("hard to read"));
        let dark = button("0;0;0");
        assert!(
            dark.contains("black on dark blue (hard to read, contrast 1."),
            "{dark}"
        );
    }

    #[test]
    fn borders_are_visible_without_a_contrast_warning_for_the_decoration() {
        let words = screen("\x1b[30;44m────\x1b[0m\r\nOK");
        assert_eq!(words, "────\nOK");
    }

    #[test]
    fn the_last_unreadable_label_survives_both_limits() {
        let mut styles = (1..=12)
            .map(|i| format!("\x1b[38;5;{i}mword "))
            .collect::<String>();
        styles.push_str("\x1b[30;40mhidden\r\nhidden\r\nhidden\r\nhidden");
        let words = screen(&styles);
        assert!(words.contains("black on black (hard to read"), "{words}");
        assert!(words.contains("and 1 more"));
        assert!(words.ends_with("5 more styles"));
    }
}
