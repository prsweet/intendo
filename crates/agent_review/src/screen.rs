//! What a program shows, as text and as a picture. The picture is drawn from the letters
//! in the terminal, so that it takes no permission to look at the user's screen, and has
//! nothing of theirs in it but this program.

use std::fmt::Write as _;
use std::ops::Range;
use std::sync::Arc;

use agent_hub_client::TerminalScreen;
use anyhow::{Context as _, Result};
use gpui::{
    App, AppContext as _, Bounds, DevicePixels, Hsla, IntoElement, Pixels, Point, Rgba,
    Styled as _, SvgRenderer, SvgSize, Window, canvas, outline, point, px, size,
};
use settings::{IntoGpui as _, Settings as _};
use terminal::terminal_settings::{AlternateScroll, TerminalSettings};
use terminal::{
    Color, Content, MouseInputMode, TerminalBounds, TerminalBuilder, is_app_chosen_exact_color,
    is_default_background_color,
};
use terminal_view::terminal_element::{TerminalElement, convert_color};
use theme::{ActiveTheme as _, Theme};
use theme_settings::ThemeSettings;
use ui::utils::ensure_minimum_contrast;
use util::paths::PathStyle;

/// Of one letter in the picture. What it is on the user's screen doesn't matter.
const WIDTH: f32 = 8.4;
const HEIGHT: f32 = 18.;
const FONT_SIZE: f32 = 14.;
/// From the top of a line to the foot of its letters.
const BASELINE: f32 = 13.5;
/// An agent pays for every pixel, and reads no better from more of them.
const MAX_WIDTH: f32 = 1400.;

pub(crate) struct Screen {
    rows: usize,
    columns: usize,
    letters: Vec<Letter>,
    background: Rgba,
}

struct Letter {
    row: usize,
    column: usize,
    text: String,
    color: Rgba,
    background: Option<Rgba>,
    is_bold: bool,
}

/// What of a screen the user means. Whole letters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Marked {
    pub rows: Range<usize>,
    pub columns: Range<usize>,
}

impl Marked {
    /// What is between two points of the window. A click means its whole line.
    pub fn between(one: Point<Pixels>, other: Point<Pixels>, screen: &TerminalBounds) -> Self {
        let rows = screen.num_lines().max(1);
        let columns = screen.num_columns().max(1);
        let place = |point: Point<Pixels>| {
            let from_corner = point - screen.bounds.origin;
            let row = (from_corner.y / screen.line_height).max(0.) as usize;
            let column = (from_corner.x / screen.cell_width).max(0.) as usize;
            (row.min(rows - 1), column.min(columns - 1))
        };
        let (from, to) = (place(one.min(&other)), place(one.max(&other)));
        let columns = match from == to {
            true => 0..columns,
            false => from.1..to.1 + 1,
        };
        Self {
            rows: from.0..to.0 + 1,
            columns,
        }
    }

    pub fn all(screen: &TerminalBounds) -> Self {
        Self {
            rows: 0..screen.num_lines(),
            columns: 0..screen.num_columns(),
        }
    }

    /// Where that is in the window.
    pub fn bounds(&self, screen: &TerminalBounds) -> Bounds<Pixels> {
        let at = |row: usize, column: usize| {
            screen.bounds.origin
                + point(
                    screen.cell_width * column as f32,
                    screen.line_height * row as f32,
                )
        };
        Bounds::from_corners(
            at(self.rows.start, self.columns.start),
            at(self.rows.end, self.columns.end),
        )
    }
}

impl Screen {
    pub fn replay(saved: &TerminalScreen, window: &mut Window, cx: &mut App) -> Screen {
        let bounds = TerminalBounds::new(
            px(18.),
            px(8.),
            Bounds {
                origin: Default::default(),
                size: size(px(8. * saved.columns as f32), px(18. * saved.rows as f32)),
            },
        );
        let terminal = cx.new(|cx| {
            TerminalBuilder::new_display_only_with_bounds(
                Default::default(),
                AlternateScroll::On,
                Some(0),
                0,
                cx.background_executor(),
                PathStyle::local(),
                bounds,
            )
            .subscribe(cx)
        });
        terminal.update(cx, |term, cx| {
            term.write_output(saved.ansi.as_bytes(), cx);
            term.sync(MouseInputMode::ReportToTerminal, window, cx);
            Screen::of(term.last_content(), cx)
        })
    }

    pub fn of(content: &Content, cx: &App) -> Self {
        let theme = cx.theme();
        let minimum_contrast = TerminalSettings::get_global(cx).minimum_contrast;
        let letters = content.cells.iter().filter_map(|cell| {
            let row = cell.point.line + content.display_offset as i32;
            let (mut color, mut background) = (cell.foreground(), cell.background());
            if cell.is_inverse() {
                std::mem::swap(&mut color, &mut background);
            }
            let is_filled = !is_default_background_color(background);
            let has_letter = !cell.character().is_whitespace() && !cell.is_wide_char_spacer();
            if !is_filled && !has_letter {
                return None;
            }
            let mut text = String::new();
            if has_letter {
                text.push(cell.character());
                text.extend(cell.zerowidth().into_iter().flatten());
            }
            let mut color = readable(cell.character(), color, background, minimum_contrast, theme);
            if cell.is_dim() {
                color.a *= 0.7;
            }
            Some(Letter {
                row: usize::try_from(row).ok()?,
                column: cell.point.column,
                text,
                color: color.into(),
                background: is_filled.then(|| convert_color(&background, theme).into()),
                is_bold: cell.is_bold(),
            })
        });
        Self {
            rows: content.screen_lines,
            columns: content.columns,
            letters: letters.collect(),
            background: theme.colors().terminal_background.into(),
        }
    }

    /// All of the lines if there is nothing in what is marked, as what is around it says
    /// where that is.
    pub fn text(&self, marked: &Marked) -> String {
        let text = self.text_in(&marked.rows, &marked.columns);
        match text.trim().is_empty() {
            true => self.text_in(&marked.rows, &(0..self.columns)),
            false => text,
        }
    }

    fn text_in(&self, rows: &Range<usize>, columns: &Range<usize>) -> String {
        let mut lines = vec![String::new(); rows.len()];
        let letters = self.letters.iter();
        for letter in letters.filter(|it| rows.contains(&it.row) && columns.contains(&it.column)) {
            let line = &mut lines[letter.row - rows.start];
            let before = letter.column - columns.start;
            let missing = before.saturating_sub(line.chars().count());
            line.extend(std::iter::repeat_n(' ', missing));
            line.push_str(&letter.text);
        }
        let lines = lines.iter().map(|line| line.trim_end());
        let lines = lines.collect::<Vec<_>>().join("\n");
        lines.trim_matches('\n').to_owned()
    }

    fn svg(&self, font: &str, selection: Option<(&Marked, Rgba)>) -> Result<String> {
        let (width, height) = (self.columns as f32 * WIDTH, self.rows as f32 * HEIGHT);
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\">\
             <rect width=\"{width}\" height=\"{height}\" {}/>",
            painted(self.background)
        );
        for letter in &self.letters {
            if let Some(background) = letter.background {
                let (x, y) = (letter.column as f32 * WIDTH, letter.row as f32 * HEIGHT);
                let painted = painted(background);
                // A little wider, or there would be a line between two of them.
                let width = WIDTH + 0.5;
                write!(
                    svg,
                    "<rect x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{HEIGHT}\" {painted}/>"
                )?;
            }
        }
        write!(
            svg,
            "<g font-family=\"{}\" font-size=\"{FONT_SIZE}\">",
            escaped(font)
        )?;
        for letter in self.letters.iter().filter(|it| !it.text.is_empty()) {
            let x = letter.column as f32 * WIDTH;
            let y = letter.row as f32 * HEIGHT + BASELINE;
            let weight = if letter.is_bold {
                " font-weight=\"bold\""
            } else {
                ""
            };
            let (painted, text) = (painted(letter.color), escaped(&letter.text));
            write!(
                svg,
                "<text x=\"{x}\" y=\"{y}\"{weight} {painted}>{text}</text>"
            )?;
        }
        let Some((marked, mark)) = selection else {
            svg.push_str("</g></svg>");
            return Ok(svg);
        };
        let (x, y) = (
            marked.columns.start as f32 * WIDTH - 2.,
            marked.rows.start as f32 * HEIGHT - 2.,
        );
        let width = marked.columns.len() as f32 * WIDTH + 4.;
        let height = marked.rows.len() as f32 * HEIGHT + 4.;
        write!(
            svg,
            "</g><rect x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{height}\" \
             fill=\"none\" stroke-width=\"2\" stroke=\"{}\"/></svg>",
            hex(mark)
        )?;
        Ok(svg)
    }

    pub fn image(
        &self,
        font: &str,
        renderer: &SvgRenderer,
        selection: Option<(&Marked, Rgba)>,
    ) -> Result<Arc<gpui::RenderImage>> {
        let svg = self.svg(font, selection)?;
        let parsed = renderer.parse_svg(svg.as_bytes());
        let parsed = parsed.context("reading the drawn screen")?;
        let (width, height) = (self.columns as f32 * WIDTH, self.rows as f32 * HEIGHT);
        let scale = if selection.is_some() {
            (MAX_WIDTH / width).min(1.5)
        } else {
            (2880. / width.max(height)).min(4.)
        };
        let pixels = |length: f32| DevicePixels((length * scale).round() as i32);
        let size = SvgSize::ExactSize(size(pixels(width), pixels(height)));
        renderer
            .render_parsed(&parsed, size)
            .context("drawing the screen")
    }

    /// A PNG file.
    pub fn picture(
        &self,
        marked: &Marked,
        font: &str,
        mark: Rgba,
        renderer: &SvgRenderer,
    ) -> Result<Vec<u8>> {
        let image = self.image(font, renderer, Some((marked, mark)))?;
        let (width, height) = (image.size(0).width.0, image.size(0).height.0);
        let mut bytes = image.as_bytes(0).context("nothing was drawn")?.to_vec();
        for pixel in bytes.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let image = image::RgbaImage::from_raw(width as u32, height as u32, bytes)
            .context("the drawn screen has another size")?;
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png)?;
        Ok(png.into_inner())
    }
}

/// Around what is marked.
pub(crate) fn frame(area: Bounds<Pixels>, cx: &App) -> impl IntoElement + use<> {
    let color = cx.theme().colors().text_accent;
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let around = area.dilate(px(3.));
            window.paint_quad(outline(around, color, gpui::BorderStyle::Solid));
        },
    )
    .absolute()
    .size_full()
}

/// The one that the user reads terminals in.
pub(crate) fn font(cx: &App) -> String {
    let its_own = TerminalSettings::get_global(cx).font_family.clone();
    match its_own {
        Some(family) => family.into_gpui().to_string(),
        None => ThemeSettings::get_global(cx).buffer_font.family.to_string(),
    }
}

/// As a terminal shows it: a colour of the theme never disappears in another one. What the
/// program chose exactly stays as bad as it is, since that is for the user to see.
fn readable(
    character: char,
    color: Color,
    background: Color,
    minimum_contrast: f32,
    theme: &Theme,
) -> Hsla {
    let chosen = is_app_chosen_exact_color(color);
    let color = convert_color(&color, theme);
    if chosen || minimum_contrast <= 0. || TerminalElement::is_decorative_character(character) {
        return color;
    }
    ensure_minimum_contrast(color, convert_color(&background, theme), minimum_contrast)
}

fn painted(color: Rgba) -> String {
    format!("fill=\"{}\" fill-opacity=\"{:.2}\"", hex(color), color.a)
}

fn hex(color: Rgba) -> String {
    let part = |part: f32| (part.clamp(0., 1.) * 255.).round() as u8;
    let (red, green, blue) = (part(color.r), part(color.g), part(color.b));
    format!("#{red:02x}{green:02x}{blue:02x}")
}

fn escaped(text: &str) -> String {
    let text = text.replace('&', "&amp;").replace('<', "&lt;");
    text.replace('"', "&quot;")
}

/// The fewest letters that say something about where a text is from.
const FEWEST_LETTERS: usize = 5;

/// Which file has the longest words in a row that are on the screen too, and in which of
/// its lines. What a program fills in, such as numbers, is in none.
pub(crate) fn written_in<'a>(
    text: &str,
    files: impl Iterator<Item = &'a str> + Clone,
) -> Option<(usize, u32)> {
    let runs = text.lines().flat_map(|line| {
        let is_word = |letter: char| letter.is_alphabetic() || "'’-_".contains(letter);
        line.split(move |letter: char| !is_word(letter) && letter != ' ')
    });
    let mut phrases = runs.flat_map(phrases_of).collect::<Vec<_>>();
    phrases.sort_by_key(|phrase| std::cmp::Reverse(phrase.chars().count()));
    phrases.dedup();
    phrases.into_iter().find_map(|phrase| {
        files.clone().enumerate().find_map(|(index, contents)| {
            let before = contents.get(..contents.find(phrase)?)?;
            Some((index, before.matches('\n').count() as u32))
        })
    })
}

/// All words of it that follow each other, in every length.
fn phrases_of(run: &str) -> Vec<&str> {
    let words = run.split(' ').filter(|word| !word.is_empty());
    let at = |word: &str| word.as_ptr() as usize - run.as_ptr() as usize;
    let words = words.map(|word| at(word)..at(word) + word.len());
    let words = words.collect::<Vec<_>>();
    let phrases = words.iter().enumerate().flat_map(|(index, first)| {
        let last = words.iter().skip(index);
        last.filter_map(|last| run.get(first.start..last.end))
    });
    let phrases = phrases.filter(|phrase| phrase.chars().count() >= FEWEST_LETTERS);
    phrases.collect()
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::*;

    fn screen(lines: &[&str]) -> Screen {
        let letters = lines.iter().enumerate().flat_map(|(row, line)| {
            let letters = line.chars().enumerate().filter(|(_, it)| *it != ' ');
            letters.map(move |(column, letter)| Letter {
                row,
                column,
                text: letter.into(),
                color: Rgba::default(),
                background: None,
                is_bold: false,
            })
        });
        Screen {
            rows: lines.len(),
            columns: 40,
            letters: letters.collect(),
            background: Rgba::default(),
        }
    }

    #[gpui::test]
    fn saved_screen_keeps_decorations_and_exact_colours_but_lifts_text(
        cx: &mut gpui::TestAppContext,
    ) {
        use terminal::{NamedColor, Rgb};
        use ui::utils::apca_contrast;

        cx.update(|cx| {
            let settings = settings::SettingsStore::test(cx);
            cx.set_global(settings);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
            let theme = cx.theme();
            let on_itself = |color| {
                let drawn = readable('A', color, color, 45., theme);
                apca_contrast(drawn, convert_color(&color, theme)).abs()
            };
            assert!(on_itself(Color::Named(NamedColor::Blue)) >= 45.);
            assert!(on_itself(Color::Indexed(15)) >= 45.);
            assert_eq!(on_itself(Color::Spec(Rgb { r: 9, g: 9, b: 90 })), 0.);
        });
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let screen = Screen::replay(
                &TerminalScreen {
                    command: "demo".into(),
                    columns: 10,
                    rows: 2,
                    ansi: "\x1b[34;44m▶A".into(),
                    changes: Default::default(),
                },
                window,
                cx,
            );
            let [icon, letter] = screen.letters.as_slice() else {
                panic!("expected two letters")
            };
            assert_eq!(Some(icon.color), icon.background);
            assert_ne!(Some(letter.color), letter.background);
        });
    }

    #[test]
    fn what_is_marked_reads_as_it_stands_there() {
        let screen = screen(&["Session of ada", "  30 days  left", "", "Renew?"]);
        let marked = |rows, columns| Marked { rows, columns };
        assert_eq!(
            screen.text(&marked(0..2, 0..40)),
            "Session of ada\n  30 days  left"
        );
        assert_eq!(screen.text(&marked(1..2, 5..9)), "days");
        // Nothing is there, and that is what the user means.
        assert_eq!(screen.text(&marked(3..4, 20..30)), "Renew?");
    }

    #[test]
    fn a_click_means_the_line_and_a_drag_what_is_between() {
        let bounds = Bounds::new(point(px(100.), px(50.)), size(px(400.), px(200.)));
        let screen = TerminalBounds::new(px(20.), px(10.), bounds);
        let at = |x, y| point(px(x), px(y));
        let line = Marked::between(at(133., 95.), at(133., 95.), &screen);
        assert_eq!((line.rows, line.columns), (2..3, 0..40));
        // From the bottom right, and further than there is something.
        let area = Marked::between(at(900., 95.), at(133., 55.), &screen);
        assert_eq!((area.rows.clone(), area.columns.clone()), (0..3, 3..40));
        let shown = area.bounds(&screen);
        assert_eq!(shown.origin, at(130., 50.));
        assert_eq!(shown.bottom_right(), at(500., 110.));
    }

    #[test]
    fn words_on_the_screen_lead_to_their_file() {
        let files = [
            "fn days() {}\n",
            "fn show() {\n    println!(\"{} days left\", days());\n}\n",
        ];
        let found = |text| written_in(text, files.iter().copied());
        assert_eq!(found("│ 30 days left │"), Some((1, 1)));
        assert_eq!(found("30 d"), None);
        assert_eq!(found("println"), Some((1, 1)));
    }
}
