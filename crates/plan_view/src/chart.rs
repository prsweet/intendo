use std::ops::Range;

use gpui::{
    AnyElement, Bounds, Hsla, PathBuilder, PinchEvent, Pixels, Point, ScrollHandle, Size, canvas,
    point, px, size,
};
use ui::{ScrollAxes, Scrollbars, WithScrollbar as _, prelude::*};

use crate::PlanView;
use crate::cards::CardStyle;
use crate::layout::{Layout, Line, LineKind, Spot};

const ZOOM: Range<f32> = 0.35..1.5;
const ZOOM_STEP: f32 = 0.15;
/// Below this nobody can read a whole card, so each only says what it is.
const OVERVIEW_BELOW: f32 = 0.6;
/// How large that is on the screen, at the usual size of the interface.
const OVERVIEW_TEXT: f32 = 11.;
/// The chart does not make itself smaller than this: it is easier to scroll a little
/// than to read tiny text.
const FITTED_AT_LEAST: f32 = 0.7;
/// The rem size that a layout is made for.
const LAYOUT_REM: Pixels = px(16.);
const ARROW: Size<Pixels> = size(px(6.), px(3.5));

/// Which part of the chart is seen, and how large.
pub(crate) struct Chart {
    pub(crate) scroll: ScrollHandle,
    zoom: f32,
    /// The widths of the chart and of the plan that the zoom was chosen for, until
    /// the user chooses it. A chart finds its width only some frames after it first
    /// shows, and a plan grows as its steps are planned.
    fitted_to: Option<(Pixels, Pixels)>,
    is_zoomed_by_user: bool,
    /// Zooming by itself would move what the pointer is on.
    is_hovered: bool,
}

impl Default for Chart {
    fn default() -> Self {
        Self {
            scroll: ScrollHandle::new(),
            zoom: 1.,
            fitted_to: None,
            is_zoomed_by_user: false,
            is_hovered: false,
        }
    }
}

impl Chart {
    /// The size of the titles if the cards only show those.
    pub(crate) fn overview_text(&self) -> Option<Rems> {
        // The rem size is zoomed with the cards, which this takes back.
        (self.zoom < OVERVIEW_BELOW)
            .then(|| rems(OVERVIEW_TEXT / f32::from(LAYOUT_REM) / self.zoom))
    }

    pub(crate) fn percent(&self) -> String {
        format!("{:.0} %", self.zoom * 100.)
    }

    pub(crate) fn can_zoom_in(&self) -> bool {
        self.zoom < ZOOM.end
    }

    pub(crate) fn can_zoom_out(&self) -> bool {
        self.zoom > ZOOM.start
    }

    pub(crate) fn zoom_in(&mut self, layout: &Layout, rem_size: Pixels) {
        self.zoom_to(self.zoom + ZOOM_STEP, self.middle(), layout, rem_size);
    }

    pub(crate) fn zoom_out(&mut self, layout: &Layout, rem_size: Pixels) {
        self.zoom_to(self.zoom - ZOOM_STEP, self.middle(), layout, rem_size);
    }

    /// Two fingers on the trackpad: what is between them stays there.
    fn pinch(&mut self, event: &PinchEvent, layout: &Layout, rem_size: Pixels) {
        let between = event.position - self.scroll.bounds().origin;
        self.zoom_to(self.zoom * (1. + event.delta), between, layout, rem_size);
    }

    fn middle(&self) -> Point<Pixels> {
        let seen = self.scroll.bounds().size;
        point(seen.width / 2., seen.height / 2.)
    }

    /// What is at `still`, counted from the corner of what is seen, stays there as far
    /// as the chart can be scrolled.
    fn zoom_to(&mut self, zoom: f32, still: Point<Pixels>, layout: &Layout, rem_size: Pixels) {
        let zoom = zoom.clamp(ZOOM.start, ZOOM.end);
        let seen = self.scroll.bounds().size;
        let offset = still - (still - self.scroll.offset()) * (zoom / self.zoom);
        self.zoom = zoom;
        self.is_zoomed_by_user = true;
        let scale = self.scale(rem_size);
        let furthest = point(
            (seen.width - layout.size.width * scale).min(Pixels::ZERO),
            (seen.height - layout.size.height * scale).min(Pixels::ZERO),
        );
        self.scroll
            .set_offset(offset.max(&furthest).min(&Point::default()));
    }

    pub(crate) fn zoom_to_fit(&mut self, layout: &Layout, rem_size: Pixels) {
        self.is_zoomed_by_user = true;
        let seen = self.scroll.bounds().size;
        let whole = layout.size.map(|side| side * (rem_size / LAYOUT_REM));
        if whole.width > Pixels::ZERO && whole.height > Pixels::ZERO {
            let zoom = (seen.width / whole.width).min(seen.height / whole.height);
            self.zoom = zoom.clamp(ZOOM.start, 1.);
            self.scroll.set_offset(Point::default());
        }
    }

    /// Zooms out so that a plan opens with all of its width, as far as its cards can
    /// still be read.
    fn fit_width(&mut self, width: Pixels, layout: &Layout, rem_size: Pixels) {
        self.fitted_to = Some((width, layout.size.width));
        let whole = layout.size.width * (rem_size / LAYOUT_REM);
        if whole > Pixels::ZERO {
            self.zoom = (width / whole).clamp(FITTED_AT_LEAST, 1.);
        }
    }

    fn scale(&self, rem_size: Pixels) -> f32 {
        self.zoom * (rem_size / LAYOUT_REM)
    }

    /// Where a card of the layout is in the window.
    fn in_window(&self, card: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
        let start = self.scroll.bounds().origin + self.scroll.offset();
        scaled(card, start, scale)
    }

    /// Scrolls as little as it takes to see the whole card.
    pub(crate) fn reveal(&self, card: Bounds<Pixels>, rem_size: Pixels) {
        const MARGIN: Pixels = px(16.);
        let seen = self.scroll.bounds();
        let card = self.in_window(card, self.scale(rem_size));
        let missing = |start: Pixels, end: Pixels, first: Pixels, last: Pixels| {
            if start - MARGIN < first {
                first - (start - MARGIN)
            } else {
                (last - (end + MARGIN)).min(Pixels::ZERO)
            }
        };
        let by = point(
            missing(card.left(), card.right(), seen.left(), seen.right()),
            missing(card.top(), card.bottom(), seen.top(), seen.bottom()),
        );
        self.scroll.set_offset(self.scroll.offset() + by);
    }

    /// Scrolls so that what is under the pointer stays there, or else what is seen
    /// first.
    pub(crate) fn hold_still(
        &self,
        before: &Layout,
        after: &Layout,
        pointer: Point<Pixels>,
        rem_size: Pixels,
    ) {
        let seen = self.scroll.bounds();
        let scale = self.scale(rem_size);
        let both = before.cards.iter().filter_map(|(spot, card)| {
            let then = self.in_window(*card, scale);
            let now = self.in_window(after.bounds(spot)?, scale);
            then.intersects(&seen).then_some((then, now))
        });
        let both = both.collect::<Vec<_>>();
        let is_over_chart = seen.contains(&pointer);
        let hovered = both
            .iter()
            .find(|(then, _)| is_over_chart && then.contains(&pointer));
        if let Some((then, now)) = hovered.or(both.first()) {
            self.scroll
                .set_offset(self.scroll.offset() + then.origin - now.origin);
        }
    }
}

impl PlanView {
    pub(crate) fn render_chart(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let layout = self.layout.clone();
        let rem_size = window.rem_size();
        let scale = self.chart.scale(rem_size);
        let zoom = self.chart.zoom;
        let render_cards = cx.processor(|this, spots: Vec<Spot>, window, cx| {
            let style = CardStyle::new(this);
            spots
                .iter()
                .map(|spot| this.render_card(spot, &style, window, cx))
                .collect::<Vec<_>>()
        });
        let seen = self.chart.scroll.bounds().size;
        let offset = self.chart.scroll.offset();
        let reached = size(
            if offset.x < Pixels::ZERO {
                seen.width - offset.x
            } else {
                Pixels::ZERO
            },
            if offset.y < Pixels::ZERO {
                seen.height - offset.y
            } else {
                Pixels::ZERO
            },
        );
        let colors = cx.theme().colors();
        let line_color = colors.text_muted.opacity(0.68);
        let dot = colors.text_muted.opacity(0.23);
        let selected_line_color = colors.text_accent;
        let selected = self.selected.clone();
        let lines = layout.clone();
        let view = cx.entity();
        let auto_fit = !self.chart.is_zoomed_by_user;
        let fitted_to = self.chart.fitted_to;
        let plan_width = self.layout.size.width;
        let is_hovered = self.chart.is_hovered;
        let cards = canvas(
            move |bounds, window, cx| {
                let seen = window.content_mask().bounds;
                let stacked = seen.size.width < rem_size * 62.;
                if stacked != layout.stacked
                    || (auto_fit
                        && fitted_to != Some((seen.size.width, plan_width))
                        && (!is_hovered
                            || fitted_to.is_none_or(|(width, _)| width != seen.size.width)))
                {
                    view.update(cx, |view, cx| {
                        if view.layout.stacked != stacked
                            && let Some(tree) = &view.tree
                        {
                            view.layout = Layout::of(tree, stacked).into();
                        }
                        if auto_fit {
                            view.chart
                                .fit_width(seen.size.width, &view.layout, rem_size);
                        }
                        cx.notify();
                    });
                    window.request_animation_frame();
                }
                let (spots, places): (Vec<_>, Vec<_>) = layout
                    .cards
                    .iter()
                    .map(|(spot, card)| (spot.clone(), scaled(*card, bounds.origin, scale)))
                    .filter(|(_, card)| card.intersects(&seen))
                    .unzip();
                window.with_rem_size(Some(rem_size * zoom), |window| {
                    let mut cards = render_cards(spots, window, cx);
                    for (card, place) in cards.iter_mut().zip(places) {
                        card.prepaint_as_root(place.origin, place.size.into(), window, cx);
                    }
                    cards
                })
            },
            move |bounds, mut cards: Vec<AnyElement>, window, cx| {
                let seen = window.content_mask().bounds;
                let spacing = px(18.);
                let mut y = seen.top() + spacing / 2.;
                while y < seen.bottom() {
                    let mut x = seen.left() + spacing / 2.;
                    while x < seen.right() {
                        window.paint_quad(gpui::fill(
                            Bounds::new(point(x, y), size(px(1.5), px(1.5))),
                            dot,
                        ));
                        x += spacing;
                    }
                    y += spacing;
                }
                let is_selected = |line: &Line| {
                    let selected = selected.as_ref();
                    selected == Some(&line.from) || selected == Some(&line.to)
                };
                // Those of the selected card lie over the others.
                let (above, below): (Vec<_>, Vec<_>) =
                    lines.lines.iter().partition(|line| is_selected(line));
                for line in below {
                    paint_line(line, bounds.origin, scale, line_color, window);
                }
                for line in above {
                    paint_line(line, bounds.origin, scale, selected_line_color, window);
                }
                window.with_rem_size(Some(rem_size * zoom), |window| {
                    for card in &mut cards {
                        card.paint(window, cx);
                    }
                });
            },
        )
        .flex_shrink_0()
        // At least as far as it is scrolled, or holding a card still would be undone
        // where the chart is small.
        .w((self.layout.size.width * scale).max(reached.width))
        .h((self.layout.size.height * scale).max(reached.height));

        div()
            .id("plan-chart-frame")
            .debug_selector(|| "plan-chart".into())
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .on_hover(cx.listener(|this, is_hovered, _, cx| {
                this.chart.is_hovered = *is_hovered;
                cx.notify();
            }))
            .on_pinch(cx.listener(|this, event, window, cx| {
                this.chart.pinch(event, &this.layout, window.rem_size());
                cx.stop_propagation();
                cx.notify();
            }))
            .custom_scrollbars(
                Scrollbars::new(ScrollAxes::Both).tracked_scroll_handle(&self.chart.scroll),
                window,
                cx,
            )
            .child(
                div()
                    .id("plan-chart")
                    .flex()
                    .size_full()
                    .overflow_scroll()
                    .track_scroll(&self.chart.scroll)
                    .child(cards),
            )
    }
}

fn scaled(card: Bounds<Pixels>, start: Point<Pixels>, scale: f32) -> Bounds<Pixels> {
    Bounds::new(
        start + card.origin * scale,
        card.size.map(|side| side * scale),
    )
}

fn paint_line(line: &Line, start: Point<Pixels>, scale: f32, color: Hsla, window: &mut Window) {
    let points = line
        .points
        .iter()
        .map(|at| start + *at * scale)
        .collect::<Vec<_>>();
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return;
    };
    let around = points
        .iter()
        .fold(Bounds::from_corners(*first, *last), |around, at| {
            around.union(&Bounds::from_corners(*at, *at))
        });
    if !around
        .dilate(ARROW.height)
        .intersects(&window.content_mask().bounds)
    {
        return;
    }
    let mut path = PathBuilder::stroke(px(1.4));
    path.move_to(*first);
    for (from, to) in points.iter().zip(points.iter().skip(1)) {
        if from.x == to.x || from.y == to.y {
            path.line_to(*to);
        } else {
            let middle = (from.x + to.x) / 2.;
            path.cubic_bezier_to(*to, point(middle, from.y), point(middle, to.y));
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
    if line.kind == LineKind::ComesFirst {
        let arrow = ARROW.map(|side| side * scale);
        let mut path = PathBuilder::fill();
        path.move_to(*last);
        path.line_to(*last - point(arrow.width, arrow.height));
        path.line_to(*last - point(arrow.width, -arrow.height));
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}
