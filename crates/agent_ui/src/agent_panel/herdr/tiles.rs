//! How the agents of a page are laid out: where each tile is, which one is typed to
//! and which one is shown alone.

use std::{cell::Cell, rc::Rc};

use agent_grid::{Axis, DividerId, Grid, Side};
use gpui::{Point, Size};

use super::*;

const MIN_TILE_WIDTH: Pixels = px(200.);
const MIN_TILE_HEIGHT: Pixels = px(120.);
/// How much of a tile's shorter side counts as its edge when something is
/// dropped on it. Dropped on an edge a tile goes there, in the middle it swaps.
const DROP_EDGE: f32 = 0.25;

#[derive(Default)]
pub(super) struct Tiles {
    pub(super) grid: Grid<TerminalId>,
    /// Who is typed to on this page. On a branch that may be its manager, who is
    /// beside the grid.
    focused: Option<TerminalId>,
    /// Shown alone, with the others kept as they are behind it.
    pub(super) maximized: Option<TerminalId>,
    /// Where a terminal that is still starting was asked to go.
    pub(super) placements: HashMap<TerminalId, (TerminalId, Side)>,
    pub(super) drop_target: Option<(TerminalId, Option<Side>)>,
    pub(super) size: Rc<Cell<Size<Pixels>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SavedTiles {
    grid: Grid<String>,
    focused: Option<String>,
    maximized: Option<String>,
}

fn terminal_id(key: &String) -> Option<TerminalId> {
    TerminalId::from_key_string(key).log_err()
}

pub(super) struct DraggedDivider(pub(super) DividerId, pub(super) Axis);

impl Render for DraggedDivider {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

impl Tiles {
    pub(super) fn is_maximized(&self, terminal_id: TerminalId) -> bool {
        self.maximized == Some(terminal_id)
    }

    /// Where the tile that is being dragged would go if it is dropped here.
    pub(super) fn drop_side_on(&self, terminal_id: TerminalId) -> Option<Option<Side>> {
        let (target, side) = self.drop_target?;
        (target == terminal_id).then_some(side)
    }

    pub(super) fn to_save(&self) -> SavedTiles {
        SavedTiles {
            grid: self.grid.filter_map(|id| Some(id.to_key_string())),
            focused: self.focused.map(|id| id.to_key_string()),
            maximized: self.maximized.map(|id| id.to_key_string()),
        }
    }

    pub(super) fn restore(saved: &SavedTiles) -> Self {
        Self {
            grid: saved.grid.filter_map(terminal_id),
            focused: saved.focused.as_ref().and_then(terminal_id),
            maximized: saved.maximized.as_ref().and_then(terminal_id),
            ..Self::default()
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.grid.is_empty()
    }

    pub(super) fn terminal_ids(&self) -> Vec<TerminalId> {
        self.grid.tiles()
    }

    /// Whether this terminal is on screen when the grid is.
    pub(super) fn shows(&self, terminal_id: TerminalId) -> bool {
        match self.maximized {
            Some(maximized) => maximized == terminal_id,
            None => self.grid.contains(&terminal_id),
        }
    }

    pub(super) fn focus(&mut self, terminal_id: TerminalId) {
        self.focused = Some(terminal_id);
    }

    /// Who is typed to here, given who leads the branch if this is one.
    pub(super) fn focused(&self, leader: Option<TerminalId>) -> Option<TerminalId> {
        self.focused
            .filter(|focused| leader == Some(*focused) || self.shows(*focused))
            .or(self.maximized)
            .or_else(|| self.grid.tiles().first().copied())
    }

    /// Adds a terminal unless it is there. Those of the others keep their places.
    pub(super) fn add(&mut self, terminal_id: TerminalId, window: &Window) {
        if self.grid.contains(&terminal_id) {
            return;
        }
        let is_placed = self
            .placements
            .remove(&terminal_id)
            .is_some_and(|(target, side)| self.grid.add_beside(terminal_id, &target, side));
        if !is_placed {
            let mut size = self.size.get();
            if size.width <= px(0.) {
                size = window.viewport_size();
            }
            self.grid
                .add(terminal_id, size.width.into(), size.height.into());
        }
    }

    /// Adds a terminal unless it is there, and has it be seen.
    pub(super) fn reveal(&mut self, terminal_id: TerminalId, window: &Window) {
        if self.grid.contains(&terminal_id) {
            self.maximized = self.maximized.and(Some(terminal_id));
        } else {
            self.maximized = None;
            self.add(terminal_id, window);
        }
    }

    /// Takes a terminal off the grid. Returns the one to focus next.
    pub(super) fn remove(&mut self, terminal_id: TerminalId) -> Option<TerminalId> {
        self.placements.remove(&terminal_id);
        if self.maximized == Some(terminal_id) {
            self.maximized = None;
        }
        let next = self.grid.remove(&terminal_id);
        if self.focused == Some(terminal_id) {
            self.focused = next;
        }
        next
    }

    pub(super) fn move_divider(
        &mut self,
        divider: &DraggedDivider,
        position: Point<Pixels>,
    ) -> bool {
        let size = self.size.get();
        let (position, extent, min_size) = match divider.1 {
            Axis::Row => (position.x, size.width, MIN_TILE_WIDTH),
            Axis::Column => (position.y, size.height, MIN_TILE_HEIGHT),
        };
        extent > px(0.)
            && self
                .grid
                .move_divider(&divider.0, position / extent, min_size / extent)
    }

    pub(super) fn drop_tile(
        &mut self,
        dragged: TerminalId,
        target: TerminalId,
        side: Option<Side>,
    ) -> bool {
        match side {
            Some(side) => self.grid.move_beside(&dragged, &target, side),
            None => self.grid.swap(&dragged, &target),
        }
    }
}

pub(super) fn drop_side(position: Point<Pixels>, size: Size<Pixels>) -> Option<Side> {
    let edge = size.width.min(size.height) * DROP_EDGE;
    [
        (Side::Left, position.x),
        (Side::Right, size.width - position.x),
        (Side::Above, position.y),
        (Side::Below, size.height - position.y),
    ]
    .into_iter()
    .filter(|(_, distance)| *distance < edge)
    .min_by(|(_, a), (_, b)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
    .map(|(side, _)| side)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_stays_when_others_come_and_go() {
        let [first, second, third] = [(); 3].map(|_| TerminalId::new());
        let mut tiles = Tiles::default();
        for id in [first, second, third] {
            tiles.grid.add(id, 1200., 600.);
        }
        assert!(tiles.grid.swap(&first, &third));
        let order = tiles.terminal_ids();
        tiles.focus(second);
        assert_eq!(tiles.focused(None), Some(second));

        tiles.remove(second);
        assert!(!tiles.terminal_ids().contains(&second));
        assert_ne!(tiles.focused(None), Some(second));
        let others = order.into_iter().filter(|id| *id != second);
        assert_eq!(tiles.terminal_ids(), others.collect::<Vec<_>>());
    }

    #[test]
    fn whoever_leads_can_be_typed_to_beside_the_grid() {
        let [employee, leader] = [(); 2].map(|_| TerminalId::new());
        let mut tiles = Tiles::default();
        tiles.grid.add(employee, 1200., 600.);
        tiles.focus(leader);
        assert_eq!(tiles.focused(Some(leader)), Some(leader));
        assert_eq!(tiles.focused(None), Some(employee), "the leader is gone");
    }
}
