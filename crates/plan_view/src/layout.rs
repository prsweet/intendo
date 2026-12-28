use collections::HashMap;
use gpui::{Bounds, Pixels, Point, Size, point, px, size};

use crate::tree::{Place, Tree, TreeBranch};

pub(crate) const MANAGER_SIZE: Size<Pixels> = size(px(200.), px(32.));
const BRANCH_HEADING: Size<Pixels> = size(px(650.), px(40.));
pub(crate) const BRANCH_SIZE: Size<Pixels> = size(px(230.), px(98.));
pub(crate) const STEP_SIZE: Size<Pixels> = size(px(226.), px(98.));

const MARGIN: Pixels = px(16.);
const COLUMN_GAP: Pixels = px(32.);
/// Where the line of the project manager runs down, and how far branches are from
/// the left because of it.
const TRUNK: Pixels = px(12.);
const BESIDE_TRUNK: Pixels = px(24.);
const STEP_GAP: Pixels = px(12.);
const BRANCH_GAP: Pixels = px(18.);
/// How far a branch is moved in below the one it builds on.
const INDENT: Pixels = px(40.);
/// The height that a line takes which passes a column of steps.
const PASSING_LINE: Pixels = px(8.);

/// Something on the chart.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Spot {
    ProjectManager,
    At(Place),
    /// Where the steps of a branch will be that its manager has yet to plan.
    ToBePlanned(Place),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Where everything of a plan is, at a zoom of 100 %. It follows from the shape of
/// the plan and not from how it stands, so nothing moves while agents work.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Layout {
    pub(crate) stacked: bool,
    pub(crate) size: Size<Pixels>,
    pub(crate) cards: Vec<(Spot, Bounds<Pixels>)>,
    pub(crate) lines: Vec<Line>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Line {
    pub(crate) from: Spot,
    pub(crate) to: Spot,
    pub(crate) kind: LineKind,
    /// From its start to its end, through the gaps between cards.
    pub(crate) points: Vec<Point<Pixels>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LineKind {
    /// Leads to what belongs to something.
    Leads,
    /// Leads to what can only begin afterwards.
    ComesFirst,
}

impl Layout {
    pub(crate) fn of(tree: &Tree, stacked: bool) -> Self {
        let mut layout = Self {
            stacked,
            ..Self::default()
        };
        // It heads the branches instead of taking a column of its own, as width is
        // what a chart beside a terminal lacks.
        let manager = Bounds::new(point(MARGIN, MARGIN), MANAGER_SIZE);
        layout.cards.push((Spot::ProjectManager, manager));

        let mut top = manager.bottom() + STEP_GAP;
        for (branch, depth) in tree.in_order() {
            let left = MARGIN + BESIDE_TRUNK + INDENT * depth as f32;
            let bounds = Bounds::new(
                point(left, top),
                if stacked { BRANCH_HEADING } else { BRANCH_SIZE },
            );
            layout.add_lines_to_branch(tree, branch, bounds, manager);
            let spot = Spot::At(branch.place());
            layout.cards.push((spot, bounds));
            top = layout.add_steps(branch, bounds) + BRANCH_GAP;
        }
        let far = layout
            .cards
            .iter()
            .fold(Point::default(), |far, (_, card)| {
                far.max(&card.bottom_right())
            });
        layout.size = size(far.x + MARGIN, far.y + MARGIN);
        layout
    }

    pub(crate) fn bounds(&self, spot: &Spot) -> Option<Bounds<Pixels>> {
        let mut cards = self.cards.iter();
        cards.find(|(card, _)| card == spot).map(|(_, at)| *at)
    }

    /// Left and right go along the lines, up and down to the closest card.
    pub(crate) fn next(&self, from: &Spot, direction: Direction) -> Option<&Spot> {
        let start = self.bounds(from)?.center();
        let lines = self.lines.iter();
        let cards = self.cards.iter();
        let candidates = match direction {
            Direction::Left => lines
                .filter(|line| line.to == *from)
                .map(|line| &line.from)
                .collect::<Vec<_>>(),
            // A branch that builds on this one is below it, not to its right. The
            // project manager's are all below it.
            Direction::Right => {
                let edge = match from {
                    Spot::ProjectManager => Pixels::ZERO,
                    _ => self.bounds(from)?.right(),
                };
                lines
                    .filter(|line| line.from == *from)
                    .map(|line| &line.to)
                    .filter(|to| {
                        matches!(to, Spot::At(place) if place.step.is_some())
                            || self.bounds(to).is_some_and(|card| card.left() >= edge)
                    })
                    .collect()
            }
            Direction::Up => cards
                .filter(|(_, card)| card.center().y < start.y)
                .map(|(spot, _)| spot)
                .collect(),
            Direction::Down => cards
                .filter(|(_, card)| card.center().y > start.y)
                .map(|(spot, _)| spot)
                .collect(),
        };
        let distance = |spot: &Spot| {
            let center = self.bounds(spot).map_or(start, |card| card.center());
            (center.y - start.y).abs() + (center.x - start.x).abs() * 3.
        };
        candidates
            .into_iter()
            .filter(|spot| !matches!(spot, Spot::ToBePlanned(_)))
            .min_by(|left, right| distance(left).cmp(&distance(right)))
    }

    fn add_lines_to_branch(
        &mut self,
        tree: &Tree,
        branch: &TreeBranch,
        bounds: Bounds<Pixels>,
        manager: Bounds<Pixels>,
    ) {
        let end = left_middle(bounds);
        let to = Spot::At(branch.place());
        let mut is_first = true;
        for id in &branch.branch.after {
            let from = Spot::At(Place {
                branch: id.clone(),
                step: None,
            });
            let Some(before) = self.bounds(&from).filter(|_| tree.branch(id).is_some()) else {
                continue;
            };
            is_first = false;
            let start = point(before.left() + INDENT / 2., before.bottom());
            self.lines.push(Line {
                from,
                to: to.clone(),
                kind: LineKind::ComesFirst,
                points: vec![start, point(start.x, end.y), end],
            });
        }
        if is_first {
            let start = point(manager.left() + TRUNK, manager.bottom());
            self.lines.push(Line {
                from: Spot::ProjectManager,
                to,
                kind: LineKind::Leads,
                points: vec![start, point(start.x, end.y), end],
            });
        }
    }

    /// Returns where the branch ends at the bottom.
    fn add_steps(&mut self, branch: &TreeBranch, bounds: Bounds<Pixels>) -> Pixels {
        let start = if self.stacked {
            point(bounds.left() + INDENT / 2., bounds.bottom())
        } else {
            right_middle(bounds)
        };
        let first_row = if self.stacked {
            bounds.bottom() + STEP_GAP
        } else {
            bounds.top()
        };
        let middle = first_row + STEP_SIZE.height / 2.;
        let left_of =
            |column: usize| start.x + COLUMN_GAP + (STEP_SIZE.width + COLUMN_GAP) * column as f32;
        let leads_to = |card| {
            let end = left_middle(card);
            if self.stacked {
                vec![start, point(start.x, end.y), end]
            } else {
                vec![start, end]
            }
        };
        if branch.is_to_be_planned() {
            let size = if self.stacked {
                size(px(320.), px(44.))
            } else {
                STEP_SIZE
            };
            let card = Bounds::new(point(left_of(0), first_row), size);
            let spot = Spot::ToBePlanned(branch.place());
            self.lines.push(Line {
                from: Spot::At(branch.place()),
                to: spot.clone(),
                kind: LineKind::Leads,
                points: leads_to(card),
            });
            self.cards.push((spot, card));
            return card.bottom();
        }

        let before = steps_before(branch);
        let columns = columns(&before);
        let spots = branch
            .steps
            .iter()
            .map(|step| Spot::At(branch.place_of(step)))
            .collect::<Vec<_>>();
        // What each line has passed so far, by the steps that it connects.
        let mut lines = HashMap::<(usize, usize), Vec<Point<Pixels>>>::default();
        let mut cards = vec![Bounds::default(); spots.len()];
        let mut bottom = bounds.bottom();
        let column_count = columns.iter().max().map_or(0, |last| last + 1);
        for column in 0..column_count {
            let mut entries = Vec::new();
            for (step, before) in before.iter().enumerate() {
                let is_here = columns.get(step) == Some(&column);
                let is_later = columns.get(step).is_some_and(|other| *other > column);
                if is_here {
                    let heights = before.iter().filter_map(|earlier| {
                        let line = lines.get(&(*earlier, step))?;
                        line.last().map(|point| point.y)
                    });
                    let heights = heights.collect::<Vec<_>>();
                    let middle = match heights.len() {
                        0 => middle,
                        count => heights.into_iter().sum::<Pixels>() / count as f32,
                    };
                    entries.push((middle, STEP_SIZE.height, Entry::Card(step)));
                } else if is_later {
                    for earlier in before {
                        let line = lines.get(&(*earlier, step));
                        if let Some(last) = line.and_then(|line| line.last()) {
                            let entry = Entry::Passes(*earlier, step);
                            entries.push((last.y, PASSING_LINE, entry));
                        }
                    }
                }
            }
            entries.sort_by_key(|(middle, ..)| *middle);

            let left = left_of(column);
            let mut free_from = first_row;
            for (middle, height, entry) in entries {
                let top = (middle - height / 2.).max(free_from);
                free_from = top + height + STEP_GAP;
                match entry {
                    Entry::Card(step) => {
                        let card = Bounds::new(point(left, top), STEP_SIZE);
                        bottom = bottom.max(card.bottom());
                        for earlier in before.get(step).into_iter().flatten() {
                            let line = lines.entry((*earlier, step)).or_default();
                            line.push(left_middle(card));
                        }
                        for (later, before) in before.iter().enumerate() {
                            if before.contains(&step) {
                                lines.insert((step, later), vec![right_middle(card)]);
                            }
                        }
                        if let Some(place) = cards.get_mut(step) {
                            *place = card;
                        }
                    }
                    Entry::Passes(earlier, later) => {
                        let line = lines.entry((earlier, later)).or_default();
                        let middle = top + height / 2.;
                        line.push(point(left, middle));
                        line.push(point(left + STEP_SIZE.width, middle));
                    }
                }
            }
        }

        for (step, ((spot, card), before)) in spots.iter().zip(cards).zip(&before).enumerate() {
            if before.is_empty() {
                self.lines.push(Line {
                    from: Spot::At(branch.place()),
                    to: spot.clone(),
                    kind: LineKind::Leads,
                    points: leads_to(card),
                });
            }
            for earlier in before {
                if let Some(from) = spots.get(*earlier)
                    && let Some(points) = lines.remove(&(*earlier, step))
                {
                    self.lines.push(Line {
                        from: from.clone(),
                        to: spot.clone(),
                        kind: LineKind::ComesFirst,
                        points,
                    });
                }
            }
            self.cards.push((spot.clone(), card));
        }
        bottom
    }
}

enum Entry {
    Card(usize),
    /// The line from one step to another, which is further on.
    Passes(usize, usize),
}

fn left_middle(bounds: Bounds<Pixels>) -> Point<Pixels> {
    point(bounds.left(), bounds.center().y)
}

fn right_middle(bounds: Bounds<Pixels>) -> Point<Pixels> {
    point(bounds.right(), bounds.center().y)
}

/// For each step the steps that come before it, by their position.
fn steps_before(branch: &TreeBranch) -> Vec<Vec<usize>> {
    let positions = branch
        .steps
        .iter()
        .enumerate()
        .map(|(position, step)| (&step.step.draft.id, position))
        .collect::<HashMap<_, _>>();
    let steps = branch.steps.iter();
    steps
        .map(|step| {
            let before = step.comes_after();
            before
                .filter_map(|id| positions.get(id).copied())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Each step goes to the right of everything that comes before it.
fn columns(before: &[Vec<usize>]) -> Vec<usize> {
    let mut columns = vec![0; before.len()];
    // A plan has no circles, so this ends early. If it had one, it would still end.
    for _ in 0..before.len() {
        let mut has_moved = false;
        for (step, before) in before.iter().enumerate() {
            let earlier = before.iter().filter_map(|step| columns.get(*step));
            let column = earlier.max().map_or(0, |last| last + 1);
            if let Some(current) = columns.get_mut(step)
                && *current < column
            {
                *current = column;
                has_moved = true;
            }
        }
        if !has_moved {
            break;
        }
    }
    columns
}

#[cfg(test)]
mod tests {
    use agent_hub_client::{BranchDraft, BranchId, BranchState, StepId, StepState};

    use super::*;
    use crate::example::{branch, plan, writes};

    fn spot(place: &str) -> Spot {
        let (branch, step) = place
            .split_once('/')
            .map_or((place, None), |(branch, step)| {
                (branch, Some(StepId(step.into())))
            });
        Spot::At(Place {
            branch: BranchId(branch.into()),
            step,
        })
    }

    /// Steps are written as `test<add,docs`: the step and what comes before it.
    fn steps(id: &str, steps: &[&str]) -> BranchDraft {
        let steps = steps.iter().map(|step| {
            let (id, after) = step.split_once('<').unwrap_or((step, ""));
            let after = after.split(',').filter(|id| !id.is_empty());
            let mut step = writes(id);
            step.after = after.map(|id| StepId(id.into())).collect();
            step
        });
        branch(id, steps.collect())
    }

    fn after(mut branch: BranchDraft, before: &str) -> BranchDraft {
        branch.after = vec![BranchId(before.into())];
        branch
    }

    fn layout(branches: Vec<BranchDraft>) -> Layout {
        Layout::of(&Tree::of(&plan(branches), &[]), false)
    }

    fn assert_nothing_overlaps(layout: &Layout) {
        for (index, (spot, card)) in layout.cards.iter().enumerate() {
            for (other_spot, other) in layout.cards.iter().skip(index + 1) {
                assert!(!card.intersects(other), "{spot:?} and {other_spot:?}");
            }
            assert!(Bounds::new(Point::default(), layout.size).contains(&card.bottom_right()));
        }
    }

    #[test]
    fn branch_headings_leave_room_for_steps_and_keyboard_navigation() {
        let plan = plan(vec![
            steps("api", &["add", "docs<add", "test<add,docs", "alone"]),
            after(steps("web", &["page"]), "api"),
            steps("other", &[]),
        ]);
        let layout = Layout::of(&Tree::of(&plan, &[]), true);
        assert_nothing_overlaps(&layout);
        assert_eq!(
            layout.next(&spot("api"), Direction::Right),
            Some(&spot("api/add"))
        );
        assert_eq!(
            layout.next(&spot("web/page"), Direction::Left),
            Some(&spot("web"))
        );
    }

    #[test]
    fn a_step_is_right_of_everything_before_it() {
        let layout = layout(vec![steps(
            "api",
            &["add", "docs<add", "test<add,docs", "alone"],
        )]);
        let left = |place| layout.bounds(&spot(place)).unwrap().left();
        assert!(left("api") < left("api/add"));
        assert!(left("api/add") < left("api/docs"));
        assert!(left("api/docs") < left("api/test"));
        assert_eq!(left("api/alone"), left("api/add"));
        assert_nothing_overlaps(&layout);
    }

    #[test]
    fn a_line_does_not_run_behind_other_cards() {
        let layout = layout(vec![steps(
            "api",
            &["add", "docs<add", "more<docs", "test<add,more"],
        )]);
        let long = layout
            .lines
            .iter()
            .find(|line| line.from == spot("api/add") && line.to == spot("api/test"))
            .unwrap();
        assert_eq!(long.points.len(), 6);
        for passed in long.points.iter().skip(1).take(4) {
            for (_, card) in &layout.cards {
                assert!(!card.contains(passed));
            }
        }
    }

    #[test]
    fn a_branch_comes_right_below_the_one_it_builds_on() {
        let layout = layout(vec![
            after(steps("web", &["page"]), "api"),
            steps("api", &["add", "test"]),
            steps("docs", &["write"]),
        ]);
        let at = |place| layout.bounds(&spot(place)).unwrap();
        assert!(at("api").top() < at("web").top());
        assert!(at("web").top() < at("docs").top());
        assert_eq!(at("web").left(), at("api").left() + INDENT);
        assert_eq!(at("docs").left(), at("api").left());
        assert!(at("api/test").bottom() < at("web").top());
        assert_nothing_overlaps(&layout);

        let line_to = |place| {
            let mut lines = layout.lines.iter();
            let line = lines.find(|line| line.to == spot(place)).unwrap();
            (line.from.clone(), line.kind)
        };
        assert_eq!(line_to("web"), (spot("api"), LineKind::ComesFirst));
        assert_eq!(line_to("docs"), (Spot::ProjectManager, LineKind::Leads));
    }

    #[test]
    fn nothing_moves_while_agents_work() {
        let mut plan = plan(vec![
            steps("api", &["add", "test<add"]),
            steps("web", &["a"]),
        ]);
        let before = Layout::of(&Tree::of(&plan, &[]), false);
        plan.branches[0].state = BranchState::Working;
        plan.branches[0].steps[0].state = StepState::done("Added");
        plan.branches[1].steps[0].returned = 2;
        assert_eq!(Layout::of(&Tree::of(&plan, &[]), false), before);
    }

    #[test]
    fn a_branch_without_steps_says_that_they_will_come() {
        let layout = layout(vec![steps("api", &[])]);
        assert!(matches!(
            layout.cards.last(),
            Some((Spot::ToBePlanned(_), _))
        ));
        assert_nothing_overlaps(&layout);
    }

    #[test]
    fn a_circle_does_not_hang_or_lose_steps() {
        let layout = layout(vec![steps("api", &["a<b", "b<a", "c"])]);
        // The project manager, the branch and its steps.
        assert_eq!(layout.cards.len(), 5);
    }

    #[test]
    fn arrows_go_along_the_lines_and_between_branches() {
        let layout = layout(vec![
            steps("api", &["add", "test<add", "docs<add"]),
            steps("web", &["page"]),
        ]);
        let go = |from: &str, direction| layout.next(&spot(from), direction).cloned();
        assert_eq!(
            layout.next(&Spot::ProjectManager, Direction::Right),
            Some(&spot("api"))
        );
        assert_eq!(go("api", Direction::Right), Some(spot("api/add")));
        assert_eq!(go("api/add", Direction::Right), Some(spot("api/test")));
        assert_eq!(go("api/test", Direction::Down), Some(spot("api/docs")));
        assert_eq!(go("api/docs", Direction::Left), Some(spot("api/add")));
        assert_eq!(go("api", Direction::Down), Some(spot("web")));
        assert_eq!(go("web", Direction::Left), Some(Spot::ProjectManager));
        assert_eq!(go("web/page", Direction::Right), None);
    }

    #[test]
    fn the_biggest_plan_is_laid_out_without_overlaps() {
        let names = (0..20)
            .map(|step| match step {
                0..4 => format!("s{step}"),
                _ => format!("s{step}<s{},s{}", step - 4, step / 2 - 1),
            })
            .collect::<Vec<_>>();
        let names = names.iter().map(String::as_str).collect::<Vec<_>>();
        let branches = (0..12).map(|branch| steps(&format!("b{branch}"), &names));
        assert_nothing_overlaps(&layout(branches.collect()));
    }
}
