//! A split only groups existing PTYs for presentation. The flat tab store
//! remains the owner of every session, including hidden and zoomed siblings.
use crate::{chrome::strip::Rect, pane::PaneId};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub(crate) const HEADER: f32 = 30.;
pub(crate) const GAP: f32 = 6.;
pub(crate) const PAD: [f32; 2] = [12., 8.];
pub(crate) const MAX: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis {
    Right,
    Below,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Node {
    Pane(PaneId),
    Pair {
        axis: Axis,
        share: u16,
        children: Box<[Node; 2]>,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    root: Node,
    pub(crate) focus: PaneId,
    pub(crate) zoom: bool,
}
#[derive(Default, Debug, Clone)]
pub(crate) struct Layout {
    pub panes: Vec<(PaneId, Rect)>,
    pub dividers: Vec<Divider>,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Divider {
    pub path: u8,
    pub area: Rect,
    pub axis: Axis,
    pub bar: Rect,
    share: u16,
    low: f32,
    high: f32,
}
impl Axis {
    pub fn horizontal(self) -> bool {
        self == Self::Right
    }
    fn size(self, r: Rect) -> f32 {
        if self.horizontal() { r.w } else { r.h }
    }
    fn pos(self, r: Rect) -> f32 {
        if self.horizontal() { r.x } else { r.y }
    }
    fn slice(self, mut r: Rect, offset: f32, len: f32) -> Rect {
        if self.horizontal() {
            r.x += offset;
            r.w = len;
        } else {
            r.y += offset;
            r.h = len;
        }
        r
    }
}
impl Divider {
    pub fn position(self, p: (f32, f32)) -> f32 {
        let x = if self.axis.horizontal() { p.0 } else { p.1 };
        (x - self.axis.pos(self.area) - GAP * 0.5).clamp(self.low, self.high)
    }
    pub fn ratio(self, p: (f32, f32)) -> u16 {
        self.ratio_for(self.position(p))
    }
    fn ratio_for(self, length: f32) -> u16 {
        ((length / (self.axis.size(self.area) - GAP).max(1.) * 1000.).round() as u16).clamp(1, 999)
    }
    fn nudge(self, step: f32) -> Option<(u8, u16)> {
        // The painted bar is rounded to pixels. Using that position as
        // the starting point makes opposite keystrokes drift off centre.
        let length = (self.axis.size(self.area) - GAP) * f32::from(self.share) / 1000.;
        let current = length.clamp(self.low, self.high);
        let target = (current + step).clamp(self.low, self.high);
        let ratio = self.ratio_for(target);
        (ratio != self.ratio_for(current)).then_some((self.path, ratio))
    }
    pub fn guide(self, p: (f32, f32)) -> Rect {
        self.axis.slice(self.area, self.position(p), GAP)
    }
}
impl Node {
    fn ids(&self, out: &mut Vec<PaneId>) {
        match self {
            Self::Pane(id) => out.push(*id),
            Self::Pair { children, .. } => {
                for child in children.iter() {
                    child.ids(out)
                }
            }
        }
    }
    fn first(&self) -> PaneId {
        match self {
            Self::Pane(id) => *id,
            Self::Pair { children, .. } => children[0].first(),
        }
    }
    fn contains(&self, id: PaneId) -> bool {
        match self {
            Self::Pane(p) => *p == id,
            Self::Pair { children, .. } => children.iter().any(|n| n.contains(id)),
        }
    }
    fn pair(axis: Axis, a: Self, b: Self) -> Self {
        Self::Pair {
            axis,
            share: 500,
            children: Box::new([a, b]),
        }
    }
    fn add(&mut self, id: PaneId, next: PaneId, axis: Axis) -> bool {
        match self {
            Self::Pane(p) if *p == id => {
                *self = Self::pair(axis, Self::Pane(id), Self::Pane(next));
                true
            }
            Self::Pane(_) => false,
            Self::Pair { children, .. } => children.iter_mut().any(|n| n.add(id, next, axis)),
        }
    }
    fn remove(&mut self, id: PaneId) -> Option<PaneId> {
        let Self::Pair { children, .. } = self else {
            return None;
        };
        for i in 0..2 {
            if children[i] == Self::Pane(id) {
                *self = children[1 - i].clone();
                return Some(self.first());
            }
            if let Some(next) = children[i].remove(id) {
                return Some(next);
            }
        }
        None
    }
    fn remap(&mut self, map: &HashMap<PaneId, PaneId>) -> Option<()> {
        match self {
            Self::Pane(id) => *id = *map.get(id)?,
            Self::Pair { children, .. } => {
                for n in children.iter_mut() {
                    n.remap(map)?
                }
            }
        }
        Some(())
    }
    fn valid(&self, depth: usize) -> bool {
        match self {
            Self::Pane(_) => true,
            Self::Pair {
                share, children, ..
            } => {
                depth < MAX - 1
                    && (1..1000).contains(share)
                    && children.iter().all(|n| n.valid(depth + 1))
            }
        }
    }
    fn resize(&mut self, path: u8, target: Option<(u8, u16)>) {
        if let Self::Pair {
            share, children, ..
        } = self
        {
            if let Some((key, value)) = target {
                if key == path {
                    *share = value.clamp(1, 999)
                }
            } else {
                *share = 500
            }
            children[0].resize(path * 2, target);
            children[1].resize(path * 2 + 1, target);
        }
    }
    fn minimum(&self, axis: Axis, leaf: f32) -> f32 {
        match self {
            Self::Pane(_) => leaf,
            Self::Pair {
                axis: dir,
                children,
                ..
            } => {
                let a = children[0].minimum(axis, leaf);
                let b = children[1].minimum(axis, leaf);
                if *dir == axis { a + b + GAP } else { a.max(b) }
            }
        }
    }
    fn place(&self, area: Rect, min: [f32; 2], path: u8, out: &mut Layout) {
        match self {
            Self::Pane(id) => out.panes.push((*id, area)),
            Self::Pair {
                axis,
                share,
                children,
            } => {
                let leaf = min[usize::from(!axis.horizontal())];
                let available = (axis.size(area) - GAP).max(0.);
                let a = children[0].minimum(*axis, leaf);
                let b = children[1].minimum(*axis, leaf);
                let (low, high) = if available >= a + b {
                    (a, available - b)
                } else {
                    (0., available)
                };
                let x = (available * f32::from(*share) / 1000.)
                    .round()
                    .clamp(low, high);
                out.dividers.push(Divider {
                    path,
                    area,
                    axis: *axis,
                    share: *share,
                    bar: axis.slice(area, x, GAP),
                    low,
                    high,
                });
                children[0].place(axis.slice(area, 0., x), min, path * 2, out);
                children[1].place(
                    axis.slice(area, x + GAP, available - x),
                    min,
                    path * 2 + 1,
                    out,
                );
            }
        }
    }
}
impl Group {
    pub(crate) fn single(focus: PaneId) -> Self {
        Self {
            root: Node::Pane(focus),
            focus,
            zoom: false,
        }
    }
    pub(crate) fn team(ids: &[PaneId], axis: Axis) -> Self {
        let node = |slice: &[PaneId]| {
            if slice.len() == 1 {
                Node::Pane(slice[0])
            } else {
                Node::pair(Axis::Below, Node::Pane(slice[0]), Node::Pane(slice[1]))
            }
        };
        let mid = ids.len().div_ceil(2);
        Self {
            root: Node::pair(axis, node(&ids[..mid]), node(&ids[mid..])),
            focus: ids[0],
            zoom: false,
        }
    }
    pub(crate) fn add(&mut self, id: PaneId, next: PaneId, axis: Axis) -> bool {
        if self.ids().len() == MAX || self.contains(next) || !self.root.add(id, next, axis) {
            return false;
        }
        self.focus = next;
        self.zoom = false;
        true
    }
    pub(crate) fn ids(&self) -> Vec<PaneId> {
        let mut v = Vec::with_capacity(MAX);
        self.root.ids(&mut v);
        v
    }
    pub(crate) fn first(&self) -> PaneId {
        self.root.first()
    }
    pub(crate) fn contains(&self, id: PaneId) -> bool {
        self.root.contains(id)
    }
    pub(crate) fn remove(&mut self, id: PaneId) -> Option<PaneId> {
        let next = self.root.remove(id)?;
        if id == self.focus {
            self.focus = next
        }
        Some(self.focus)
    }
    pub(crate) fn swap(&mut self, a: PaneId, b: PaneId) {
        let mut ids: HashMap<_, _> = self.ids().into_iter().map(|p| (p, p)).collect();
        if ids.contains_key(&a) && ids.contains_key(&b) {
            ids.insert(a, b);
            ids.insert(b, a);
            let _ = self.root.remap(&ids);
        }
    }
    pub(crate) fn resize(&mut self, divider: Option<(u8, u16)>) {
        self.root.resize(1, divider)
    }
    pub(crate) fn fits(&self, area: Rect, min: [f32; 2]) -> bool {
        area.w >= self.root.minimum(Axis::Right, min[0])
            && area.h >= self.root.minimum(Axis::Below, min[1])
    }
    pub(crate) fn layout(&self, area: Rect, min: [f32; 2]) -> Layout {
        let mut out = Layout::default();
        self.root.place(area, min, 1, &mut out);
        out
    }
    pub(crate) fn restored(&self, map: &HashMap<PaneId, PaneId>) -> Option<Self> {
        let mut result = self.clone();
        result.root.remap(map)?;
        result.focus = *map.get(&self.focus)?;
        Some(result)
    }
    pub(crate) fn read(
        value: &serde_json::Value,
        tabs: &[crate::agent::sessions::TabSnap],
    ) -> Option<Vec<Self>> {
        if value.get("version")?.as_u64() != Some(1) {
            return None;
        }
        let list = value.get("groups")?.as_array()?;
        if list.len() > tabs.len() / 2 {
            return None;
        }
        let mut available = HashSet::new();
        for tab in tabs {
            if !available.insert(PaneId(tab.id?)) {
                return None;
            }
        }
        let mut out = vec![];
        for item in list {
            let g: Self = serde_json::from_value(item.clone()).ok()?;
            if !g.root.valid(0) || !g.contains(g.focus) {
                return None;
            }
            let ids = g.ids();
            if !(2..=MAX).contains(&ids.len()) || !ids.iter().all(|id| available.remove(id)) {
                return None;
            }
            out.push(g);
        }
        Some(out)
    }
}
impl Layout {
    pub(crate) fn rect(&self, id: PaneId) -> Option<Rect> {
        self.panes.iter().find(|(p, _)| *p == id).map(|p| p.1)
    }

    /// Move the innermost divider on this axis, whichever side has focus.
    /// Dividers are placed parent first, so reversing the traversal finds
    /// the same divider for opposite arrows even in a row of three panes.
    pub(crate) fn nudge(
        &self,
        id: PaneId,
        direction: Direction,
        cell: [f32; 2],
    ) -> Option<(u8, u16)> {
        let (x, y) = self.rect(id)?.centre();
        // Two columns and one row are roughly the same screen distance.
        let (axis, step) = match direction {
            Direction::Left => (Axis::Right, -2. * cell[0]),
            Direction::Right => (Axis::Right, 2. * cell[0]),
            Direction::Up => (Axis::Below, -cell[1]),
            Direction::Down => (Axis::Below, cell[1]),
        };
        self.dividers
            .iter()
            .rev()
            .find(|d| d.axis == axis && d.area.contains(x, y))?
            .nudge(step)
    }

    pub(crate) fn neighbour(&self, id: PaneId, d: Direction) -> Option<PaneId> {
        let r = self.rect(id)?;
        let transform = |r: Rect| {
            let x = r.x + r.w / 2.;
            let y = r.y + r.h / 2.;
            match d {
                Direction::Left => (-x, y),
                Direction::Right => (x, y),
                Direction::Up => (-y, x),
                Direction::Down => (y, x),
            }
        };
        let (x, y) = transform(r);
        self.panes
            .iter()
            .filter_map(|(p, other)| {
                let (a, b) = transform(*other);
                let vertical = matches!(d, Direction::Up | Direction::Down);
                let limit = if vertical {
                    r.h + other.h
                } else {
                    r.w + other.w
                };
                (a - x >= limit / 2. && *p != id).then_some((*p, (a - x) + (b - y).abs() * 2.))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|v| v.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Axis::{Below, Right};
    const AREA: Rect = Rect {
        x: 0.,
        y: 46.,
        w: 1280.,
        h: 732.,
    };
    const MIN: [f32; 2] = [344., 172.];
    const IDS: [PaneId; 4] = [PaneId(1), PaneId(2), PaneId(3), PaneId(4)];

    #[test]
    fn split_both_columns_and_navigate_by_position() {
        let [a, b, c, d] = IDS;
        let mut g = Group::single(a);
        assert!(g.add(a, c, Right));
        assert!(g.add(c, d, Below));
        assert!(g.add(a, b, Below));
        assert_eq!(g.ids(), IDS);
        assert_eq!(g.focus, b);
        let grid = g.layout(AREA, MIN);
        assert_eq!(grid.neighbour(d, Direction::Left), Some(b));
        assert_eq!(grid.neighbour(b, Direction::Right), Some(d));
        assert_eq!(grid.neighbour(c, Direction::Down), Some(d));
        assert_eq!(grid.neighbour(b, Direction::Up), Some(a));
        assert_eq!(grid.neighbour(a, Direction::Left), None);
        assert_eq!(grid.dividers.len(), 3);
        let before = g.clone();
        assert!(!g.add(a, PaneId(5), Right));
        assert_eq!(g, before);
    }
    #[test]
    fn tiny_windows_recover_the_same_grid_without_losing_sessions() {
        let mut g = Group::team(&IDS, Right);
        g.resize(Some((1, 628)));
        let saved = g.clone();
        for (w, h) in [
            (0., 0.),
            (400., 400.),
            (693., 800.),
            (800., 349.),
            (694., 350.),
            (1280., 732.),
        ] {
            let area = Rect { w, h, ..AREA };
            assert_eq!(g.fits(area, MIN), w >= 694. && h >= 350.);
            let grid = g.layout(area, MIN);
            assert_eq!(grid.panes.len(), 4);
            for &(id, r) in &grid.panes {
                assert!(r.w >= 0. && r.h >= 0.);
                if g.fits(area, MIN) {
                    assert!(r.w >= MIN[0] && r.h >= MIN[1]);
                    assert!(r.right() <= area.right() && r.y + r.h <= area.y + area.h);
                    for &(other, s) in &grid.panes {
                        assert!(
                            id == other
                                || r.right() <= s.x
                                || s.right() <= r.x
                                || r.y + r.h <= s.y
                                || s.y + s.h <= r.y
                        );
                    }
                }
            }
        }
        assert_eq!(g, saved);
    }
    #[test]
    fn divider_preview_is_inert_and_release_only_changes_its_subtree() {
        let mut g = Group::team(&IDS, Right);
        let before = g.clone();
        let layout = g.layout(AREA, MIN);
        let d = layout.dividers[1];
        let end = (0., 9999.);
        let guide = d.guide(end);
        assert_eq!(AREA.h + AREA.y - guide.y - GAP, MIN[1]);
        assert_eq!(g, before);
        g.resize(Some((d.path, d.ratio(end))));
        let changed = g.layout(AREA, MIN);
        assert_eq!(
            changed.rect(IDS[2]).unwrap().h,
            layout.rect(IDS[2]).unwrap().h
        );
        assert!(changed.rect(IDS[0]).unwrap().h > layout.rect(IDS[0]).unwrap().h);
        g.resize(None);
        assert_eq!(g, before);
    }
    #[test]
    fn arrow_steps_move_the_divider_and_keep_both_focus_and_other_column() {
        let [a, b, c, d] = IDS;
        let mut group = Group::team(&IDS, Right);
        group.focus = d;
        let before = group.clone();
        let start = group.layout(AREA, MIN);
        let cell = [8., 18.];
        let change = start.nudge(d, Direction::Up, cell).unwrap();
        assert_eq!(start.nudge(c, Direction::Up, cell), Some(change));
        group.resize(Some(change));
        let grid = group.layout(AREA, MIN);
        assert_eq!(grid.rect(a), start.rect(a));
        assert_eq!(grid.rect(b), start.rect(b));
        assert_eq!(grid.rect(c).unwrap().h, start.rect(c).unwrap().h - 18.);
        assert_eq!(grid.rect(d).unwrap().h, start.rect(d).unwrap().h + 18.);
        group.resize(Some(grid.nudge(d, Direction::Down, cell).unwrap()));
        assert_eq!(group.layout(AREA, MIN).panes, start.panes);

        let change = start.nudge(d, Direction::Left, cell).unwrap();
        assert_eq!(start.nudge(a, Direction::Left, cell), Some(change));
        group.resize(Some(change));
        let grid = group.layout(AREA, MIN);
        // Saved ratios are in thousandths, so check the terminal columns.
        let cols = |r: Rect| ((r.w - 2. * PAD[0]) / cell[0]).floor() as usize;
        assert_eq!(
            cols(grid.rect(d).unwrap()),
            cols(start.rect(d).unwrap()) + 2
        );
        assert_eq!(group.focus, d);
        group.resize(Some(grid.nudge(d, Direction::Right, cell).unwrap()));
        assert_eq!(group, before);
    }

    #[test]
    fn repeated_arrows_respect_minimums_and_can_reverse_from_the_limit() {
        let [a, b, ..] = IDS;
        let mut group = Group::team(&[a, b], Right);
        let cell = [8., 18.];
        for direction in [Direction::Right, Direction::Left] {
            for _ in 0..100 {
                let grid = group.layout(AREA, MIN);
                assert!(grid.nudge(a, Direction::Down, cell).is_none());
                if let Some(change) = grid.nudge(a, direction, cell) {
                    group.resize(Some(change));
                }
            }
            let grid = group.layout(AREA, MIN);
            assert!(grid.nudge(a, direction, cell).is_none());
            assert!(grid.panes.iter().all(|(_, r)| r.w >= MIN[0]));
            let smaller = if direction == Direction::Right { b } else { a };
            assert!(grid.rect(smaller).unwrap().w <= MIN[0] + 1.);
        }
    }

    #[test]
    fn reversing_an_arrow_in_the_middle_of_three_keeps_the_same_divider() {
        let [a, b, c, ..] = IDS;
        let mut group = Group::team(&[a, b], Right);
        assert!(group.add(b, c, Right));
        let area = Rect { w: 1800., ..AREA };
        let grid = group.layout(area, MIN);
        let cell = [8., 18.];
        let left = grid.nudge(b, Direction::Left, cell).unwrap();
        let right = grid.nudge(b, Direction::Right, cell).unwrap();
        assert_eq!(left.0, right.0);
        assert_ne!(left.0, grid.nudge(a, Direction::Left, cell).unwrap().0);
        group.resize(Some(left));
        assert_eq!(group.layout(area, MIN).rect(a), grid.rect(a));
    }

    #[test]
    fn swapping_and_closing_keep_focus_until_its_leaf_is_removed() {
        let [a, b, c, d] = IDS;
        let mut g = Group::team(&IDS, Right);
        g.swap(a, d);
        assert_eq!(g.ids(), [d, b, c, a]);
        assert_eq!(g.remove(b), Some(a));
        assert_eq!(g.remove(a), Some(c));
        assert_eq!(g.remove(c), Some(d));
        assert_eq!(g, Group::single(d));
    }
    #[test]
    fn restore_uses_session_identity_and_rejects_failed_spawns() {
        let mut g = Group::team(&IDS, Right);
        g.zoom = true;
        g.focus = IDS[2];
        let mut map = HashMap::from([
            (IDS[1], PaneId(10)),
            (IDS[2], PaneId(11)),
            (IDS[0], PaneId(12)),
        ]);
        assert!(g.restored(&map).is_none());
        map.insert(IDS[3], PaneId(13));
        let restored = g.restored(&map).unwrap();
        assert_eq!(restored.focus, PaneId(11));
        assert!(restored.zoom);
        assert_eq!(
            restored.ids(),
            [PaneId(12), PaneId(10), PaneId(11), PaneId(13)]
        );
    }
}
