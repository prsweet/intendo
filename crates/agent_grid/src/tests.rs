use super::*;

const WIDE: (f32, f32) = (1800., 1000.);
const NARROW: (f32, f32) = (900., 1000.);

fn grid(count: u32, (width, height): (f32, f32)) -> Grid<u32> {
    let mut grid = Grid::default();
    for tile in 1..=count {
        grid.add(tile, width, height);
        assert_covers_everything(&grid);
    }
    grid
}

fn rect(grid: &Grid<u32>, tile: u32) -> Rect {
    grid.layout()
        .into_iter()
        .find(|(other, _)| *other == tile)
        .map(|(_, rect)| rect)
        .unwrap()
}

#[track_caller]
fn assert_close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.001, "{actual} != {expected}");
}

/// Tiles fill the grid and never overlap.
#[track_caller]
fn assert_covers_everything(grid: &Grid<u32>) {
    let layout = grid.layout();
    let area: f32 = layout
        .iter()
        .map(|(_, rect)| rect.width * rect.height)
        .sum();
    assert_close(area, 1.);
    for (index, (tile, a)) in layout.iter().enumerate() {
        for (other, b) in &layout[index + 1..] {
            let across = overlap(a.x, a.width, b.x, b.width);
            let down = overlap(a.y, a.height, b.y, b.height);
            assert!(across < 0.001 || down < 0.001, "{tile} and {other} overlap");
        }
    }
}

#[test]
fn new_tiles_become_equal_columns_while_they_fit() {
    let three = grid(3, WIDE);
    assert_eq!(three.tiles(), vec![1, 2, 3]);
    for tile in 1..=3 {
        assert_close(rect(&three, tile).width, 1. / 3.);
        assert_close(rect(&three, tile).height, 1.);
    }

    // A fourth column would be too narrow, so a tile is halved instead.
    let four = grid(4, WIDE);
    assert_close(rect(&four, 1).height, 0.5);
    assert_close(rect(&four, 4).height, 0.5);
    assert_close(rect(&four, 2).height, 1.);
}

#[test]
fn new_tiles_stack_in_a_narrow_window() {
    let two = grid(2, NARROW);
    assert_close(rect(&two, 1).width, 1.);
    assert_close(rect(&two, 1).height, 0.5);
    assert_close(rect(&two, 2).y, 0.5);
}

#[test]
fn adding_a_tile_twice_does_nothing() {
    let mut two = grid(2, WIDE);
    let before = two.clone();
    two.add(1, WIDE.0, WIDE.1);
    assert!(!two.add_beside(1, &2, Side::Left));
    assert_eq!(two, before);
}

#[test]
fn splits_go_on_the_asked_side() {
    for (side, first) in [
        (Side::Left, 2),
        (Side::Above, 2),
        (Side::Right, 1),
        (Side::Below, 1),
    ] {
        let mut grid = grid(1, WIDE);
        assert!(grid.add_beside(2, &1, side));
        assert_eq!(grid.tiles()[0], first, "{side:?}");
        assert_eq!(grid.neighbor(&1, side), Some(2));
        assert_covers_everything(&grid);
    }
}

#[test]
fn removing_gives_space_back_and_picks_the_next_tile() {
    let mut four = grid(4, WIDE);
    assert_eq!(four.remove(&4), Some(2));
    assert_close(rect(&four, 1).height, 1.);
    assert_covers_everything(&four);
    assert_eq!(
        four.remove(&3),
        Some(2),
        "the last tile falls back to the one before"
    );
    assert_eq!(four.remove(&9), None);
    assert_eq!(four.remove(&1), Some(2));
    assert_close(rect(&four, 2).width, 1.);
    assert_eq!(four.remove(&2), None);
    assert!(four.is_empty());
}

#[test]
fn moving_and_swapping() {
    let mut three = grid(3, WIDE);
    assert!(three.move_beside(&1, &3, Side::Below));
    assert_eq!(three.tiles(), vec![2, 3, 1]);
    assert_eq!(three.neighbor(&3, Side::Below), Some(1));
    assert_covers_everything(&three);

    assert!(three.swap(&2, &1));
    assert_eq!(three.tiles(), vec![1, 3, 2]);
    assert!(!three.swap(&2, &2));
    assert!(!three.move_beside(&2, &2, Side::Left));
    assert!(!three.move_beside(&9, &2, Side::Left));
}

#[test]
fn neighbors_prefer_the_longest_shared_edge() {
    // 1 | 2 over 3, with 3 much taller than 2.
    let mut grid = grid(1, WIDE);
    grid.add_beside(2, &1, Side::Right);
    grid.add_beside(3, &2, Side::Below);
    let stacked = grid
        .dividers()
        .into_iter()
        .find(|divider| divider.axis == Axis::Column)
        .unwrap();
    assert!(grid.move_divider(&stacked.id, 0.2, 0.1));
    assert_eq!(grid.neighbor(&1, Side::Right), Some(3));
    assert_eq!(grid.neighbor(&2, Side::Left), Some(1));
    assert_eq!(grid.neighbor(&2, Side::Below), Some(3));
    assert_eq!(grid.neighbor(&1, Side::Left), None);
    assert_eq!(grid.neighbor(&1, Side::Above), None);
}

#[test]
fn dragging_a_divider_moves_only_its_two_tiles() {
    let mut three = grid(3, WIDE);
    let dividers = three.dividers();
    assert_eq!(dividers.len(), 2);
    assert!(three.move_divider(&dividers[0].id, 0.5, 0.1));
    assert_close(rect(&three, 1).width, 0.5);
    assert_close(rect(&three, 2).width, 2. / 3. - 0.5);
    assert_close(rect(&three, 3).width, 1. / 3.);

    // Dragged past the end, the smaller tile keeps its minimum.
    assert!(three.move_divider(&dividers[0].id, 0.99, 0.1));
    assert_close(rect(&three, 2).width, 0.1);
    assert_covers_everything(&three);

    three.even_out();
    assert_close(rect(&three, 1).width, 1. / 3.);
}

#[test]
fn nested_dividers_use_grid_coordinates() {
    let mut grid = grid(2, WIDE);
    grid.add_beside(3, &2, Side::Below);
    let nested = grid
        .dividers()
        .into_iter()
        .find(|divider| divider.axis == Axis::Column)
        .unwrap();
    assert_close(nested.x, 0.5);
    assert_close(nested.length, 0.5);
    assert!(grid.move_divider(&nested.id, 0.75, 0.1));
    assert_close(rect(&grid, 3).y, 0.75);

    // The tile it belonged to is gone, so an old divider is ignored.
    grid.remove(&3);
    assert!(!grid.move_divider(&nested.id, 0.5, 0.1));
}

#[test]
fn layouts_survive_saving_and_lost_tiles() {
    let four = grid(4, WIDE);
    let saved = serde_json::to_string(&four.filter_map(|tile| Some(tile.to_string()))).unwrap();
    let loaded: Grid<String> = serde_json::from_str(&saved).unwrap();
    assert_eq!(loaded.filter_map(|tile| tile.parse().ok()), four);

    let fewer = loaded.filter_map(|tile| tile.parse().ok().filter(|tile| *tile != 1));
    assert_eq!(fewer.tiles(), vec![4, 2, 3]);
    assert_covers_everything(&fewer);
}

#[test]
fn damaged_sizes_are_repaired() {
    let damaged = r#"{"root":{"Split":{"axis":"Row","children":[
        {"size":0.0,"node":{"Tile":1}},{"size":-3.0,"node":{"Tile":2}}]}}}"#;
    let loaded: Grid<u32> = serde_json::from_str(damaged).unwrap();
    let repaired = loaded.filter_map(|tile| Some(*tile));
    assert_close(rect(&repaired, 1).width, 0.5);
    assert_covers_everything(&repaired);
}
