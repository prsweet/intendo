use agent_hub_client::Standing;
use gpui::{UniformListScrollHandle, uniform_list};
use ui::{Tooltip, prelude::*};

use crate::layout::{Direction, Spot};
use crate::tree::{Place, Tree};
use crate::{PlanView, StandingIcon};

/// The same plan, sorted by how far everything is.
#[derive(Default)]
pub(crate) struct Board {
    columns: [Column; 5],
    /// While the pointer is over it, nothing changes its place.
    is_hovered: bool,
}

#[derive(Default)]
struct Column {
    places: Vec<Place>,
    scroll: UniformListScrollHandle,
}

const TITLES: [&str; 5] = ["Waiting", "Working", "Needs you", "Review", "Done"];

fn column_of(standing: Standing) -> usize {
    match standing {
        Standing::Waiting => 0,
        Standing::Working | Standing::Checking => 1,
        Standing::NeedsYou | Standing::Failed => 2,
        Standing::InReview | Standing::Ready => 3,
        Standing::Found | Standing::Done | Standing::Dropped => 4,
    }
}

impl Board {
    pub(crate) fn update(&mut self, tree: &Tree) {
        let mut sorted = <[Vec<Place>; 5]>::default();
        for (place, standing) in entries(tree) {
            if self.is_hovered && self.columns.iter().any(|it| it.places.contains(&place)) {
                continue;
            }
            if let Some(column) = sorted.get_mut(column_of(standing)) {
                column.push(place);
            }
        }
        for (column, places) in self.columns.iter_mut().zip(sorted) {
            if self.is_hovered {
                column.places.retain(|place| tree.has(place));
                column.places.extend(places);
            } else {
                column.places = places;
            }
        }
    }

    /// Up and down in a column, left and right to the next one with something in it.
    pub(crate) fn next(&self, from: &Spot, direction: Direction) -> Option<Spot> {
        let Spot::At(from) = from else {
            return None;
        };
        let (column, row) = self
            .columns
            .iter()
            .enumerate()
            .find_map(|(index, column)| {
                let row = column.places.iter().position(|place| place == from)?;
                Some((index, row))
            })?;
        let closest = |column: &Column| {
            let last = column.places.len().checked_sub(1)?;
            column.places.get(row.min(last)).cloned()
        };
        let place = match direction {
            Direction::Up => self.place(column, row.checked_sub(1)?),
            Direction::Down => self.place(column, row + 1),
            Direction::Left => {
                let before = self.columns.iter().take(column);
                before.rev().find_map(closest)
            }
            Direction::Right => {
                let mut after = self.columns.iter().skip(column + 1);
                after.find_map(closest)
            }
        };
        place.map(Spot::At)
    }

    pub(crate) fn first(&self) -> Option<Spot> {
        let mut columns = self.columns.iter();
        let first = columns.find_map(|column| column.places.first())?;
        Some(Spot::At(first.clone()))
    }

    pub(crate) fn reveal(&self, spot: &Spot) {
        for column in &self.columns {
            let row = column
                .places
                .iter()
                .position(|place| Spot::At(place.clone()) == *spot);
            if let Some(row) = row {
                let strategy = gpui::ScrollStrategy::Nearest;
                column.scroll.scroll_to_item(row, strategy);
            }
        }
    }

    fn place(&self, column: usize, row: usize) -> Option<Place> {
        self.columns.get(column)?.places.get(row).cloned()
    }
}

/// Every step, and every branch that is somewhere none of its steps is.
fn entries(tree: &Tree) -> Vec<(Place, Standing)> {
    let mut entries = Vec::new();
    for branch in &tree.branches {
        let says_more = branch
            .steps
            .iter()
            .all(|step| column_of(step.standing) != column_of(branch.standing));
        if says_more {
            entries.push((branch.place(), branch.standing));
        }
        let steps = branch.steps.iter();
        entries.extend(steps.map(|step| (branch.place_of(step), step.standing)));
    }
    entries
}

impl PlanView {
    pub(crate) fn render_board(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().colors().border_variant;
        let columns = self.board.columns.iter().zip(TITLES).enumerate();
        let columns = columns.map(|(index, (column, title))| {
            let count = column.places.len();
            let render = cx.processor(move |this, rows: std::ops::Range<usize>, _, cx| {
                rows.filter_map(|row| {
                    let place = this.board.place(index, row)?;
                    this.render_board_card(&place, cx)
                })
                .collect::<Vec<_>>()
            });
            v_flex()
                .flex_1()
                .h_full()
                .min_w(rems(12.))
                .when(index > 0, |this| this.border_l_1().border_color(border))
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .px_3()
                        .py_2()
                        .gap_2()
                        .child(Label::new(title).size(LabelSize::Small))
                        .child(
                            Label::new(count.to_string())
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                )
                .child(
                    uniform_list(("board-column", index), count, render)
                        .flex_1()
                        .track_scroll(&column.scroll),
                )
        });
        h_flex()
            .id("plan-board")
            .debug_selector(|| "plan-board".into())
            .flex_1()
            .min_h_0()
            .w_full()
            .items_start()
            .overflow_x_scroll()
            .on_hover(cx.listener(|this, is_hovered, _, cx| {
                this.board.is_hovered = *is_hovered;
                if !is_hovered && let Some(tree) = &this.tree {
                    this.board.update(tree);
                    cx.notify();
                }
            }))
            .children(columns)
    }

    fn render_board_card(
        &self,
        place: &Place,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (branch, step) = self.find(place)?;
        let (title, standing, below) = match step {
            Some(step) => {
                let title = &step.step.draft.title;
                (title, step.standing, branch.branch.title.clone())
            }
            None => (&branch.branch.title, branch.standing, "Branch".into()),
        };
        let title = SharedString::from(title.clone());
        let is_selected = self.selected.as_ref() == Some(&Spot::At(place.clone()));
        let colors = cx.theme().colors();
        let selector = format!("board {place}");
        let card = v_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .px_2()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(match is_selected {
                true => colors.border_focused,
                false => colors.border,
            })
            .bg(colors.elevated_surface_background)
            .cursor_pointer()
            .child(
                h_flex()
                    .gap_1p5()
                    .child(div().flex_shrink_0().child(StandingIcon::new(standing)))
                    .child(div().min_w_0().child(Label::new(title.clone()).truncate())),
            )
            .child(
                Label::new(below)
                    .size(LabelSize::Small)
                    .color(Color::Muted)
                    .truncate(),
            )
            .tooltip(Tooltip::text(title))
            .on_click(self.opens(place, cx));
        Some(div().w_full().px_2().pb_2().child(card))
    }
}
