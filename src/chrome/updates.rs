//! The updates page lives in the tab picker so it is reachable without a native menu.
use super::strip::Rect;
use winit::keyboard::{Key, NamedKey};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    Check,
    Notes,
    Toggle,
    Back,
    Close,
}

#[derive(Default)]
pub(crate) struct Page {
    pub focus: Option<Action>,
    pressed: Option<Action>,
}

pub(crate) struct Layout {
    pub panel: Rect,
    pub back: Rect,
    pub daily: Rect,
    pub check: Rect,
    pub notes: Rect,
}

impl Layout {
    pub fn new(anchor: Rect) -> Self {
        let panel = Rect { h: 178.0, ..anchor };
        let left = panel.x + 14.0;
        let width = (panel.w - 28.0).max(0.0);
        let back = Rect {
            x: left - 6.0,
            y: panel.y + 9.0,
            w: 62.0,
            h: 28.0,
        };
        let daily = Rect {
            x: left,
            y: panel.y + 81.0,
            w: width,
            h: 33.0,
        };
        let check = Rect {
            x: left,
            y: panel.y + 129.0,
            w: ((width - 10.0) / 2.0).max(0.0),
            h: 34.0,
        };
        let notes = Rect {
            x: check.right() + 10.0,
            ..check
        };
        Self {
            panel,
            back,
            daily,
            check,
            notes,
        }
    }
    fn hit(&self, point: (f32, f32)) -> Option<Action> {
        let (x, y) = point;
        if !self.panel.contains(x, y) {
            return Some(Action::Close);
        }
        [
            (self.back, Action::Back),
            (self.daily, Action::Toggle),
            (self.notes, Action::Notes),
            (self.check, Action::Check),
        ]
        .into_iter()
        .find_map(|(r, a)| r.contains(x, y).then_some(a))
    }
}

impl Page {
    pub fn click(&mut self, layout: &Layout, point: (f32, f32), down: bool) -> Option<Action> {
        let hit = layout.hit(point);
        if down {
            self.pressed = hit;
            self.focus = None;
            None
        } else {
            self.pressed.take().filter(|a| Some(*a) == hit)
        }
    }

    pub fn key(&mut self, key: &Key, shift: bool, can_toggle: bool) -> Option<Action> {
        match key {
            Key::Named(NamedKey::Escape) => Some(Action::Close),
            Key::Named(NamedKey::ArrowLeft | NamedKey::Backspace) => Some(Action::Back),
            Key::Named(NamedKey::Enter | NamedKey::Space) => {
                Some(self.focus.unwrap_or(Action::Check))
            }
            Key::Named(NamedKey::Tab) => {
                let all = [Action::Check, Action::Notes, Action::Back, Action::Toggle];
                let choices = &all[..if can_toggle { 4 } else { 3 }];
                let n = choices.len();
                let index = choices.iter().position(|a| Some(*a) == self.focus);
                let next = if shift {
                    (index.unwrap_or(0) + n - 1) % n
                } else {
                    index.map_or(0, |i| (i + 1) % n)
                };
                self.focus = Some(choices[next]);
                None
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_require_a_press_and_release_on_the_same_control() {
        let mut page = Page::default();
        for w in [224.0, 320.0, 400.0] {
            let layout = Layout::new(Rect {
                x: 10.0,
                y: 30.0,
                w,
                h: 90.0,
            });
            let check = layout.check.centre();
            let notes = layout.notes.centre();
            assert!(layout.notes.right() < layout.panel.right());
            assert_eq!(page.click(&layout, notes, false), None);
            assert_eq!(page.click(&layout, check, true), None);
            assert_eq!(page.click(&layout, notes, false), None);
            for (rect, action) in [
                (layout.check, Action::Check),
                (layout.back, Action::Back),
                (layout.notes, Action::Notes),
                (layout.daily, Action::Toggle),
            ] {
                assert_eq!(page.click(&layout, rect.centre(), true), None);
                assert_eq!(page.click(&layout, rect.centre(), false), Some(action));
            }
        }
    }

    #[test]
    fn keyboard_navigation_skips_disabled_daily_switch() {
        let mut page = Page::default();
        let tab = Key::Named(NamedKey::Tab);
        assert_eq!(
            page.key(&Key::Named(NamedKey::Enter), false, false),
            Some(Action::Check)
        );
        page.key(&tab, true, false);
        assert_eq!(page.focus, Some(Action::Back));
        page.key(&tab, false, false);
        assert_eq!(page.focus, Some(Action::Check));
        page.key(&tab, true, true);
        assert_eq!(
            page.key(&Key::Named(NamedKey::Space), false, true),
            Some(Action::Toggle)
        );
        assert_eq!(
            page.key(&Key::Named(NamedKey::Escape), false, true),
            Some(Action::Close)
        );
    }
}
