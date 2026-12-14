//! Dragging tabs: the state machine (pure) and the decisions around it.
//! Coordinates are logical px, local to the window the drag started in.

use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::window::WindowId;

use super::strip::{StripLayout, StripMetrics};

/// A press moves at least this far before it's a drag.
pub const DRAG_THRESHOLD: f32 = 4.0;
/// How far outside the strip (above, below or beside the window) the
/// pointer goes before the tab detaches.
pub const DETACH_DISTANCE: f32 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragState {
    Idle,
    /// `grab_dx`: the pointer's distance from the tab's left edge.
    Pressed { tab: usize, at: (f32, f32), grab_dx: f32 },
    /// `x`: the pointer.
    Reordering { tab: usize, x: f32, grab: (f32, f32) },
    /// `grab`: where in the strip the pointer held the tab (x from the
    /// tab's left edge, y from the top). `pinned`: the tab can't come home
    /// (its window is the one moving).
    Detached { tab: usize, grab: (f32, f32), pinned: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragEffect {
    None,
    Click(usize),
    /// Move tab `from` so it ends up at index `to`.
    Reorder { from: usize, to: usize },
    Detach { tab: usize },
    /// A detached tab came back over its own strip.
    Reattach { tab: usize },
    Drop { tab: usize, at: (f32, f32) },
    Cancel,
}

pub struct DragMachine {
    state: DragState,
}

impl Default for DragMachine {
    fn default() -> Self {
        DragMachine { state: DragState::Idle }
    }
}

impl DragMachine {
    pub fn state(&self) -> DragState {
        self.state
    }

    pub fn is_idle(&self) -> bool {
        self.state == DragState::Idle
    }

    /// A press on tab `tab`, whose left edge is at `tab_x`.
    pub fn press(&mut self, tab: usize, x: f32, y: f32, tab_x: f32) {
        self.state = DragState::Pressed { tab, at: (x, y), grab_dx: x - tab_x };
    }

    pub fn motion(&mut self, x: f32, y: f32, layout: &StripLayout) -> DragEffect {
        let inside = in_band(x, y, layout);
        match self.state {
            DragState::Idle => DragEffect::None,
            DragState::Pressed { tab, at, grab_dx } => {
                if (x - at.0).hypot(y - at.1) < DRAG_THRESHOLD {
                    DragEffect::None
                } else if inside && layout.tabs.len() > 1 {
                    // There's nothing to reorder in a one-tab window.
                    self.state = DragState::Reordering { tab, x, grab: (grab_dx, at.1) };
                    DragEffect::None
                } else {
                    self.state = DragState::Detached { tab, grab: (grab_dx, at.1), pinned: false };
                    DragEffect::Detach { tab }
                }
            },
            DragState::Reordering { tab, grab, .. } => {
                if inside {
                    self.state = DragState::Reordering { tab, x, grab };
                    DragEffect::None
                } else {
                    self.state = DragState::Detached { tab, grab, pinned: false };
                    DragEffect::Detach { tab }
                }
            },
            DragState::Detached { tab, grab, pinned } => {
                if inside && !pinned {
                    self.state = DragState::Reordering { tab, x, grab };
                    DragEffect::Reattach { tab }
                } else {
                    DragEffect::None
                }
            },
        }
    }

    pub fn release(&mut self, x: f32, y: f32, layout: &StripLayout) -> DragEffect {
        let state = std::mem::replace(&mut self.state, DragState::Idle);
        match state {
            DragState::Idle => DragEffect::None,
            DragState::Pressed { tab, .. } => DragEffect::Click(tab),
            DragState::Reordering { tab, grab, .. } => {
                DragEffect::Reorder { from: tab, to: reorder_index(layout, tab, x - grab.0) }
            },
            DragState::Detached { tab, grab, pinned } => {
                if in_band(x, y, layout) && !pinned {
                    DragEffect::Reorder { from: tab, to: reorder_index(layout, tab, x - grab.0) }
                } else {
                    DragEffect::Drop { tab, at: (x, y) }
                }
            },
        }
    }

    pub fn escape(&mut self) -> DragEffect {
        match std::mem::replace(&mut self.state, DragState::Idle) {
            DragState::Idle => DragEffect::None,
            _ => DragEffect::Cancel,
        }
    }

    /// While detached, stop the tab coming home: its window is moving with
    /// the pointer, so the pointer never leaves that window's strip.
    pub fn pin(&mut self) {
        if let DragState::Detached { pinned, .. } = &mut self.state {
            *pinned = true;
        }
    }
}

/// The band a dragged tab stays attached within: the strip, plus
/// DETACH_DISTANCE above, below and to each side.
fn in_band(x: f32, y: f32, layout: &StripLayout) -> bool {
    let d = DETACH_DISTANCE;
    (-d..=StripMetrics::HEIGHT + d).contains(&y) && (-d..=layout.drag_area.w + d).contains(&x)
}

/// Where the dragged tab `tab` lands when its left edge is at `left`: it
/// takes the slot of any tab whose centre it reaches.
pub fn reorder_index(layout: &StripLayout, tab: usize, left: f32) -> usize {
    let Some(dragged) = layout.tabs.get(tab) else { return 0 };
    let centre = left + dragged.rect.w / 2.0;
    layout
        .tabs
        .iter()
        .enumerate()
        .filter(|&(i, t)| {
            let c = t.rect.centre().0;
            // Ties go to the slot being covered: past it when moving right,
            // not yet past it when moving left.
            (i < tab && c < centre) || (i > tab && c <= centre)
        })
        .count()
        .clamp(layout.visible.start, layout.visible.end.saturating_sub(1))
}

/// Tab order for drawing a reorder in progress: `tab` moved to `to`.
pub fn display_order(n: usize, tab: usize, to: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).filter(|&i| i != tab).collect();
    if tab < n {
        order.insert(to.min(order.len()), tab);
    }
    order
}

/// What detaching does, given the window's tab count and whether windows
/// can be positioned (not on Wayland).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetachPlan {
    /// Take the tab into a new window that follows the pointer.
    NewWindow,
    /// The only tab: move this window with the pointer.
    MoveWindow,
    /// Wayland: open a new window at release, placed by the compositor.
    OnRelease,
    /// Wayland, only tab: nothing.
    Nothing,
}

pub fn detach_plan(n_tabs: usize, can_position: bool) -> DetachPlan {
    match (n_tabs, can_position) {
        (0, _) => DetachPlan::Nothing,
        (1, true) => DetachPlan::MoveWindow,
        (1, false) => DetachPlan::Nothing,
        (_, true) => DetachPlan::NewWindow,
        (_, false) => DetachPlan::OnRelease,
    }
}

/// The first window (most recently focused first) whose strip contains
/// `global`, with the point's x in that window, logical px.
pub fn drop_target(
    global: PhysicalPosition<f64>,
    strips: &[(WindowId, PhysicalPosition<i32>, PhysicalSize<u32>, f32)],
) -> Option<(WindowId, f32)> {
    // Prefer a real strip under the pointer before checking the extra
    // vertical margin that allows for a small miss on release.
    [0.0, 10.0].into_iter().find_map(|margin| {
        strips.iter().find_map(|&(id, origin, size, scale)| {
            let scale = scale as f64;
            let x = (global.x - origin.x as f64) / scale;
            let y = (global.y - origin.y as f64) / scale;
            let inside = (0.0..size.width as f64 / scale).contains(&x)
                && (-margin..StripMetrics::HEIGHT as f64 + margin).contains(&y);
            inside.then_some((id, x as f32))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrome::strip::{Platform, layout_strip};

    fn layout() -> StripLayout {
        layout_strip(1360.0, 4, 0, None, Platform::MacOs, Default::default())
    }

    fn centre(l: &StripLayout, i: usize) -> (f32, f32) {
        l.tabs[i].rect.centre()
    }

    /// Press tab `i` at its centre.
    fn pressed(l: &StripLayout, i: usize) -> DragMachine {
        let mut m = DragMachine::default();
        let (x, y) = centre(l, i);
        m.press(i, x, y, l.tabs[i].rect.x);
        m
    }

    const OUT_Y: f32 = StripMetrics::HEIGHT + DETACH_DISTANCE + 50.0;

    #[test]
    fn small_motion_is_a_click() {
        let l = layout();
        let mut m = pressed(&l, 1);
        let (x, y) = centre(&l, 1);
        assert_eq!(m.motion(x + 2.0, y, &l), DragEffect::None);
        assert_eq!(m.release(x + 2.0, y, &l), DragEffect::Click(1));
        assert!(m.is_idle());
    }

    #[test]
    fn horizontal_drag_reorders() {
        let l = layout();
        let mut m = pressed(&l, 0);
        let (x2, y) = centre(&l, 2);
        m.motion(x2 - 50.0, y, &l);
        assert!(matches!(m.state(), DragState::Reordering { tab: 0, .. }));
        m.motion(x2, y, &l);
        assert_eq!(m.release(x2, y, &l), DragEffect::Reorder { from: 0, to: 2 });
        assert!(m.is_idle());
    }

    #[test]
    fn dragging_left_reorders_too() {
        let l = layout();
        let mut m = pressed(&l, 3);
        let (x1, y) = centre(&l, 1);
        m.motion(x1, y, &l);
        assert_eq!(m.release(x1, y, &l), DragEffect::Reorder { from: 3, to: 1 });
    }

    #[test]
    fn drop_on_own_strip_reorders() {
        let l = layout();
        let mut m = pressed(&l, 0);
        let (x, y) = centre(&l, 0);
        assert_eq!(m.motion(x, OUT_Y, &l), DragEffect::Detach { tab: 0 });
        assert_eq!(m.motion(x + 10.0, y, &l), DragEffect::Reattach { tab: 0 });
        assert!(matches!(m.state(), DragState::Reordering { tab: 0, .. }));
        assert!(matches!(m.release(x + 10.0, y, &l), DragEffect::Reorder { from: 0, .. }));
    }

    #[test]
    fn leaving_the_band_detaches_once() {
        let l = layout();
        let mut m = pressed(&l, 1);
        let (x, y) = centre(&l, 1);
        m.motion(x + 20.0, y, &l);
        assert_eq!(m.motion(x + 20.0, -DETACH_DISTANCE - 5.0, &l), DragEffect::Detach { tab: 1 });
        assert_eq!(m.motion(x + 40.0, -DETACH_DISTANCE - 50.0, &l), DragEffect::None);
        assert_eq!(m.motion(x + 60.0, OUT_Y, &l), DragEffect::None);
        assert!(matches!(m.state(), DragState::Detached { tab: 1, .. }));
        // Inside the band but within DETACH_DISTANCE: still reordering, not detached.
        let mut m = pressed(&l, 1);
        assert_eq!(m.motion(x, StripMetrics::HEIGHT + DETACH_DISTANCE - 1.0, &l), DragEffect::None);
        assert!(matches!(m.state(), DragState::Reordering { .. }));
    }

    #[test]
    fn dragging_off_the_side_detaches() {
        let l = layout();
        let mut m = pressed(&l, 3);
        let (_, y) = centre(&l, 3);
        assert_eq!(m.motion(l.drag_area.w + DETACH_DISTANCE + 1.0, y, &l), DragEffect::Detach { tab: 3 });
    }

    #[test]
    fn release_while_detached_drops() {
        let l = layout();
        let mut m = pressed(&l, 2);
        let (x, _) = centre(&l, 2);
        m.motion(x, OUT_Y, &l);
        assert_eq!(m.release(x + 5.0, OUT_Y, &l), DragEffect::Drop { tab: 2, at: (x + 5.0, OUT_Y) });
        assert!(m.is_idle());
    }

    #[test]
    fn detached_remembers_the_grab() {
        let l = layout();
        let mut m = DragMachine::default();
        let tab = l.tabs[1].rect;
        m.press(1, tab.x + 30.0, 20.0, tab.x);
        m.motion(tab.x + 30.0, OUT_Y, &l);
        assert_eq!(m.state(), DragState::Detached { tab: 1, grab: (30.0, 20.0), pinned: false });
    }

    #[test]
    fn pinned_detach_never_reattaches() {
        let l = layout();
        let mut m = pressed(&l, 0);
        let (x, y) = centre(&l, 0);
        m.motion(x, OUT_Y, &l);
        m.pin();
        assert_eq!(m.motion(x, y, &l), DragEffect::None);
        assert_eq!(m.release(x, y, &l), DragEffect::Drop { tab: 0, at: (x, y) });
    }

    #[test]
    fn escape_cancels() {
        let l = layout();
        let (x, y) = centre(&l, 0);
        let mut m = pressed(&l, 0);
        m.motion(x + 50.0, y, &l);
        assert_eq!(m.escape(), DragEffect::Cancel);
        assert!(m.is_idle());
        let mut m = pressed(&l, 0);
        m.motion(x, OUT_Y, &l);
        assert_eq!(m.escape(), DragEffect::Cancel);
        assert!(m.is_idle());
        assert_eq!(DragMachine::default().escape(), DragEffect::None);
        // After a cancel, motion and release do nothing.
        assert_eq!(m.motion(x, y, &l), DragEffect::None);
        assert_eq!(m.release(x, y, &l), DragEffect::None);
    }

    #[test]
    fn display_order_moves_one_tab() {
        assert_eq!(display_order(4, 0, 2), vec![1, 2, 0, 3]);
        assert_eq!(display_order(4, 3, 1), vec![0, 3, 1, 2]);
        assert_eq!(display_order(3, 1, 1), vec![0, 1, 2]);
    }

    #[test]
    fn a_lone_tab_can_drag_straight_across_to_an_aligned_window() {
        let l = layout_strip(1200.0, 1, 0, None, Platform::MacOs, Default::default());
        let mut m = pressed(&l, 0);
        let (x, y) = centre(&l, 0);
        assert_eq!(m.motion(x + 1.0, y, &l), DragEffect::None);
        assert_eq!(m.motion(x + 10.0, y, &l), DragEffect::Detach { tab: 0 });
        m.pin();
        assert_eq!(m.release(x + 100.0, y, &l), DragEffect::Drop { tab: 0, at: (x + 100.0, y) });
    }

    #[test]
    fn a_slow_tear_off_keeps_the_original_vertical_grab() {
        let l = layout();
        let mut m = DragMachine::default();
        let left = l.tabs[1].rect.x;
        m.press(1, left + 25.0, 14.0, left);
        for _ in 0..2 {
            m.motion(left + 35.0, 32.0, &l);
            m.motion(left + 45.0, OUT_Y, &l);
            assert_eq!(m.state(), DragState::Detached { tab: 1, grab: (25.0, 14.0), pinned: false });
            m.motion(left + 45.0, 24.0, &l);
        }
    }

    #[test]
    fn near_misses_can_dock_but_an_exact_strip_hit_wins() {
        let (a, b) = (WindowId::from(1), WindowId::from(2));
        let size = PhysicalSize::new(1600, 1000);
        let strips = [(a, PhysicalPosition::new(0, 0), size, 2.0),
                      (b, PhysicalPosition::new(0, 84), size, 2.0)];
        let p = PhysicalPosition::new(310.0, 102.0);
        assert_eq!(drop_target(p, &strips[..1]), Some((a, 155.0)));
        assert_eq!(drop_target(p, &strips), Some((b, 155.0)));
        assert_eq!(drop_target(PhysicalPosition::new(310.0, 138.0), &strips[..1]), None);
    }

    #[test]
    fn single_tab_drag_moves_window() {
        assert_eq!(detach_plan(1, true), DetachPlan::MoveWindow);
        assert_eq!(detach_plan(3, true), DetachPlan::NewWindow);
        assert_eq!(detach_plan(3, false), DetachPlan::OnRelease);
        assert_eq!(detach_plan(1, false), DetachPlan::Nothing);
    }

    #[test]
    fn drop_target_picks_first_matching_strip() {
        let (a, b) = (WindowId::from(1), WindowId::from(2));
        let size = PhysicalSize::new(2000, 1200);
        // Scale 2: strips are 92 physical px tall. B overlaps A, offset by 100.
        let strips = [
            (a, PhysicalPosition::new(0, 0), size, 2.0),
            (b, PhysicalPosition::new(100, 50), size, 2.0),
        ];
        assert_eq!(drop_target(PhysicalPosition::new(300.0, 60.0), &strips), Some((a, 150.0)));
        let reversed = [strips[1], strips[0]];
        assert_eq!(drop_target(PhysicalPosition::new(300.0, 60.0), &reversed), Some((b, 100.0)));
        assert_eq!(drop_target(PhysicalPosition::new(300.0, 600.0), &strips), None);
        assert_eq!(drop_target(PhysicalPosition::new(-5.0, 10.0), &strips), None);
    }
}
