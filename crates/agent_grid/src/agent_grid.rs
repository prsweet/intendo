//! Where the agents sit in AI mode: a tree of splits, as in a tiling window
//! manager. This crate is only the geometry. Sizes are fractions of the grid, so
//! a layout means the same thing in any window.

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

/// The narrowest column that still fits an 80-column terminal at usual font
/// sizes. New agents get their own column while every column stays this wide.
const COMFORTABLE_COLUMN: f32 = 560.;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis {
    /// Tiles next to each other.
    Row,
    /// Tiles on top of each other.
    Column,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

impl Side {
    fn axis(self) -> Axis {
        match self {
            Side::Left | Side::Right => Axis::Row,
            Side::Above | Side::Below => Axis::Column,
        }
    }

    fn is_after(self) -> bool {
        matches!(self, Side::Right | Side::Below)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    const FULL: Rect = Rect {
        x: 0.,
        y: 0.,
        width: 1.,
        height: 1.,
    };

    fn slice(self, axis: Axis, start: f32, size: f32) -> Rect {
        match axis {
            Axis::Row => Rect {
                x: self.x + self.width * start,
                width: self.width * size,
                ..self
            },
            Axis::Column => Rect {
                y: self.y + self.height * start,
                height: self.height * size,
                ..self
            },
        }
    }
}

/// The line between two neighbours, which can be dragged.
#[derive(Debug, Clone, PartialEq)]
pub struct Divider {
    pub id: DividerId,
    pub axis: Axis,
    /// Where the line starts, and how long it is.
    pub x: f32,
    pub y: f32,
    pub length: f32,
}

/// Which split a divider belongs to, and the child before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DividerId {
    split: Vec<usize>,
    before: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum Node<T> {
    Tile(T),
    Split { axis: Axis, children: Vec<Child<T>> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Child<T> {
    /// Share of the split. The shares of one split add up to 1.
    size: f32,
    node: Node<T>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Grid<T> {
    root: Option<Node<T>>,
}

impl<T> Default for Grid<T> {
    fn default() -> Self {
        Self { root: None }
    }
}

impl<T: Clone + PartialEq> Grid<T> {
    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    /// Every tile, in reading order of the tree.
    pub fn tiles(&self) -> Vec<T> {
        self.layout().into_iter().map(|(tile, _)| tile).collect()
    }

    pub fn contains(&self, tile: &T) -> bool {
        self.root.as_ref().is_some_and(|root| root.contains(tile))
    }

    /// Adds a tile where there is most room, in a grid of `width` by `height`
    /// pixels: as another equal column while columns stay readable, and
    /// otherwise by halving the largest tile.
    pub fn add(&mut self, tile: T, width: f32, height: f32) {
        if self.contains(&tile) {
            return;
        }
        let Some(root) = self.root.as_mut() else {
            self.root = Some(Node::Tile(tile));
            return;
        };
        let columns = match root {
            Node::Tile(_) => Some(1),
            Node::Split {
                axis: Axis::Row,
                children,
            } if children
                .iter()
                .all(|child| matches!(child.node, Node::Tile(_))) =>
            {
                Some(children.len())
            }
            Node::Split { .. } => None,
        };
        if let Some(columns) = columns
            && width / (columns + 1) as f32 >= COMFORTABLE_COLUMN
        {
            match root {
                Node::Split { children, .. } => {
                    children.push(Child {
                        size: 1.,
                        node: Node::Tile(tile),
                    });
                    share_equally(children);
                }
                Node::Tile(first) => {
                    let first = first.clone();
                    *root = Node::pair(Axis::Row, Node::Tile(first), Node::Tile(tile));
                }
            }
            return;
        }
        let largest = self
            .layout()
            .into_iter()
            .map(|(tile, rect)| (tile, rect.width * width, rect.height * height))
            .reduce(|largest, candidate| {
                if candidate.1 * candidate.2 > largest.1 * largest.2 + 1. {
                    candidate
                } else {
                    largest
                }
            });
        if let Some((target, width, height)) = largest {
            let side = if width > height && width / 2. >= COMFORTABLE_COLUMN {
                Side::Right
            } else {
                Side::Below
            };
            self.add_beside(tile, &target, side);
        }
    }

    /// Splits `target` and puts `tile` on the given side of it. Does nothing if
    /// `target` is not in the grid or `tile` already is.
    pub fn add_beside(&mut self, tile: T, target: &T, side: Side) -> bool {
        if self.contains(&tile) {
            return false;
        }
        self.root
            .as_mut()
            .is_some_and(|root| root.add_beside(tile, target, side))
    }

    /// Takes a tile out and gives its space to its neighbours. Returns the tile
    /// to focus next, if any is left.
    pub fn remove(&mut self, tile: &T) -> Option<T> {
        let position = self.tiles().iter().position(|other| other == tile)?;
        self.root = self.root.take().and_then(|root| root.without(tile));
        let tiles = self.tiles();
        tiles
            .get(position.min(tiles.len().saturating_sub(1)))
            .cloned()
    }

    /// Moves a tile to one side of another.
    pub fn move_beside(&mut self, tile: &T, target: &T, side: Side) -> bool {
        if tile == target || !self.contains(tile) || !self.contains(target) {
            return false;
        }
        self.remove(tile);
        self.add_beside(tile.clone(), target, side)
    }

    pub fn swap(&mut self, first: &T, second: &T) -> bool {
        if first == second || !self.contains(first) || !self.contains(second) {
            return false;
        }
        if let Some(root) = self.root.as_mut() {
            root.for_each_tile_mut(&mut |tile| {
                if tile == first {
                    *tile = second.clone();
                } else if tile == second {
                    *tile = first.clone();
                }
            });
        }
        true
    }

    /// Gives neighbours in every split the same size.
    pub fn even_out(&mut self) {
        if let Some(root) = self.root.as_mut() {
            root.even_out();
        }
    }

    pub fn layout(&self) -> Vec<(T, Rect)> {
        let mut tiles = Vec::new();
        if let Some(root) = &self.root {
            root.layout(Rect::FULL, &mut tiles);
        }
        tiles
    }

    pub fn dividers(&self) -> Vec<Divider> {
        let mut dividers = Vec::new();
        if let Some(root) = &self.root {
            root.dividers(Rect::FULL, &mut Vec::new(), &mut dividers);
        }
        dividers
    }

    /// Moves a divider to `position` along its split's axis, as a fraction of
    /// the whole grid. Only the two tiles it separates change, and neither gets
    /// smaller than `min_size`, also a fraction of the grid.
    pub fn move_divider(&mut self, divider: &DividerId, position: f32, min_size: f32) -> bool {
        let Some((Node::Split { axis, children }, rect)) = self
            .root
            .as_mut()
            .and_then(|root| root.at_path(&divider.split, Rect::FULL))
        else {
            return false;
        };
        let (origin, extent) = match axis {
            Axis::Row => (rect.x, rect.width),
            Axis::Column => (rect.y, rect.height),
        };
        let before = divider.before;
        if before + 1 >= children.len() || extent <= 0. {
            return false;
        }
        let start: f32 = children[..before].iter().map(|child| child.size).sum();
        let both = children[before].size + children[before + 1].size;
        // Both tiles may already be too small, in a narrow window.
        let min_size = (min_size / extent).min(both / 2.);
        let size = ((position - origin) / extent - start).clamp(min_size, both - min_size);
        if !size.is_finite() || (size - children[before].size).abs() < f32::EPSILON {
            return false;
        }
        children[before].size = size;
        children[before + 1].size = both - size;
        true
    }

    /// The closest tile on one side of `tile`, preferring the one it shares
    /// most of its edge with.
    pub fn neighbor(&self, tile: &T, side: Side) -> Option<T> {
        const CLOSE: f32 = 0.0001;
        let layout = self.layout();
        let from = layout.iter().find(|(other, _)| other == tile)?.1;
        layout
            .into_iter()
            .filter_map(|(other, rect)| {
                let gap = match side {
                    Side::Left => from.x - (rect.x + rect.width),
                    Side::Right => rect.x - (from.x + from.width),
                    Side::Above => from.y - (rect.y + rect.height),
                    Side::Below => rect.y - (from.y + from.height),
                };
                let shared = match side.axis() {
                    Axis::Row => overlap(from.y, from.height, rect.y, rect.height),
                    Axis::Column => overlap(from.x, from.width, rect.x, rect.width),
                };
                (gap >= -CLOSE && shared > CLOSE && other != *tile).then_some((other, gap, shared))
            })
            .reduce(|best, candidate| {
                let closer = candidate.1 < best.1 - CLOSE;
                let as_close = (candidate.1 - best.1).abs() <= CLOSE;
                if closer || (as_close && candidate.2 > best.2 + CLOSE) {
                    candidate
                } else {
                    best
                }
            })
            .map(|(other, _, _)| other)
    }

    /// The same layout with other names for the tiles. Tiles that `map` has no
    /// name for are left out.
    pub fn filter_map<U: Clone + PartialEq>(&self, map: impl Fn(&T) -> Option<U>) -> Grid<U> {
        Grid {
            root: self.root.as_ref().and_then(|root| root.filter_map(&map)),
        }
    }
}

fn overlap(start: f32, size: f32, other_start: f32, other_size: f32) -> f32 {
    (start + size).min(other_start + other_size) - start.max(other_start)
}

fn share_equally<T>(children: &mut [Child<T>]) {
    let size = 1. / children.len() as f32;
    for child in children {
        child.size = size;
    }
}

/// Makes the sizes add up to 1 again, keeping their proportions. Also repairs
/// sizes read from a damaged file.
fn normalize<T>(children: &mut [Child<T>]) {
    let total: f32 = children.iter().map(|child| child.size).sum();
    let usable = children
        .iter()
        .all(|child| child.size.is_finite() && child.size > 0.);
    if !usable || !total.is_finite() || total <= 0. {
        share_equally(children);
        return;
    }
    for child in children {
        child.size /= total;
    }
}

impl<T: Clone + PartialEq> Node<T> {
    fn pair(axis: Axis, first: Node<T>, second: Node<T>) -> Self {
        Node::Split {
            axis,
            children: vec![
                Child {
                    size: 0.5,
                    node: first,
                },
                Child {
                    size: 0.5,
                    node: second,
                },
            ],
        }
    }

    fn contains(&self, tile: &T) -> bool {
        match self {
            Node::Tile(other) => other == tile,
            Node::Split { children, .. } => children.iter().any(|child| child.node.contains(tile)),
        }
    }

    fn add_beside(&mut self, tile: T, target: &T, side: Side) -> bool {
        match self {
            Node::Tile(other) if other == target => {
                let other = Node::Tile(other.clone());
                let tile = Node::Tile(tile);
                *self = if side.is_after() {
                    Node::pair(side.axis(), other, tile)
                } else {
                    Node::pair(side.axis(), tile, other)
                };
                true
            }
            Node::Tile(_) => false,
            Node::Split { axis, children } => {
                let Some(index) = children
                    .iter()
                    .position(|child| child.node.contains(target))
                else {
                    return false;
                };
                // Splitting along the same axis widens this split instead of
                // nesting another one in it.
                if *axis == side.axis() && matches!(children[index].node, Node::Tile(_)) {
                    let size = children[index].size / 2.;
                    children[index].size = size;
                    let position = if side.is_after() { index + 1 } else { index };
                    children.insert(
                        position,
                        Child {
                            size,
                            node: Node::Tile(tile),
                        },
                    );
                    true
                } else {
                    children[index].node.add_beside(tile, target, side)
                }
            }
        }
    }

    fn without(self, tile: &T) -> Option<Self> {
        match self {
            Node::Tile(other) => (other != *tile).then_some(Node::Tile(other)),
            Node::Split { axis, children } => Self::split(
                axis,
                children
                    .into_iter()
                    .filter_map(|child| {
                        let size = child.size;
                        let node = child.node.without(tile)?;
                        Some(Child { size, node })
                    })
                    .collect(),
            ),
        }
    }

    /// A split of whatever is left: nothing, the only child, or a real split
    /// without a split of the same axis directly inside it.
    fn split(axis: Axis, children: Vec<Child<T>>) -> Option<Self> {
        let mut flat = Vec::with_capacity(children.len());
        for child in children {
            match child.node {
                Node::Split {
                    axis: inner_axis,
                    children: mut inner,
                } if inner_axis == axis => {
                    normalize(&mut inner);
                    flat.extend(inner.into_iter().map(|inner| Child {
                        size: inner.size * child.size,
                        node: inner.node,
                    }));
                }
                node => flat.push(Child {
                    size: child.size,
                    node,
                }),
            }
        }
        if flat.len() <= 1 {
            return flat.pop().map(|child| child.node);
        }
        normalize(&mut flat);
        Some(Node::Split {
            axis,
            children: flat,
        })
    }

    fn filter_map<U: Clone + PartialEq>(&self, map: &impl Fn(&T) -> Option<U>) -> Option<Node<U>> {
        match self {
            Node::Tile(tile) => map(tile).map(Node::Tile),
            Node::Split { axis, children } => Node::split(
                *axis,
                children
                    .iter()
                    .filter_map(|child| {
                        Some(Child {
                            size: child.size,
                            node: child.node.filter_map(map)?,
                        })
                    })
                    .collect(),
            ),
        }
    }

    fn for_each_tile_mut(&mut self, visit: &mut impl FnMut(&mut T)) {
        match self {
            Node::Tile(tile) => visit(tile),
            Node::Split { children, .. } => {
                for child in children {
                    child.node.for_each_tile_mut(visit);
                }
            }
        }
    }

    fn even_out(&mut self) {
        if let Node::Split { children, .. } = self {
            share_equally(children);
            for child in children {
                child.node.even_out();
            }
        }
    }

    fn layout(&self, rect: Rect, tiles: &mut Vec<(T, Rect)>) {
        match self {
            Node::Tile(tile) => tiles.push((tile.clone(), rect)),
            Node::Split { axis, children } => {
                let mut start = 0.;
                for child in children {
                    child
                        .node
                        .layout(rect.slice(*axis, start, child.size), tiles);
                    start += child.size;
                }
            }
        }
    }

    fn dividers(&self, rect: Rect, path: &mut Vec<usize>, dividers: &mut Vec<Divider>) {
        let Node::Split { axis, children } = self else {
            return;
        };
        let mut start = 0.;
        for (index, child) in children.iter().enumerate() {
            let child_rect = rect.slice(*axis, start, child.size);
            path.push(index);
            child.node.dividers(child_rect, path, dividers);
            path.pop();
            start += child.size;
            if index + 1 < children.len() {
                let (x, y, length) = match axis {
                    Axis::Row => (child_rect.x + child_rect.width, rect.y, rect.height),
                    Axis::Column => (rect.x, child_rect.y + child_rect.height, rect.width),
                };
                dividers.push(Divider {
                    id: DividerId {
                        split: path.clone(),
                        before: index,
                    },
                    axis: *axis,
                    x,
                    y,
                    length,
                });
            }
        }
    }

    fn at_path(&mut self, path: &[usize], rect: Rect) -> Option<(&mut Node<T>, Rect)> {
        let Some((&index, rest)) = path.split_first() else {
            return Some((self, rect));
        };
        let Node::Split { axis, children } = self else {
            return None;
        };
        let start: f32 = children.get(..index)?.iter().map(|child| child.size).sum();
        let child = children.get_mut(index)?;
        let rect = rect.slice(*axis, start, child.size);
        child.node.at_path(rest, rect)
    }
}
