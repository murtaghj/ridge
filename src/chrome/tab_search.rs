//! Search the open tabs of one window, including folded and off-strip panes.

use super::strip::{Rect, StripMetrics};
use crate::pane::PaneId;
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;
use winit::dpi::LogicalSize;

pub const ROW_H: f32 = 46.0;
const MARGIN: f32 = 8.0;
const HEADER: f32 = 78.0;
const PAD: f32 = 6.0;
const MAX_ROWS: usize = 8;
const RECENT_LIMIT: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabFilter {
    #[default]
    All,
    Recent,
}

impl TabFilter {
    pub fn other(self) -> Self {
        match self {
            Self::All => Self::Recent,
            Self::Recent => Self::All,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabRow {
    pub id: PaneId,
    pub title: String,
    pub agent: String,
    pub shared: Option<usize>,
    pub folder: String,
    pub last_interaction: Option<Instant>,
}

impl TabRow {
    /// Age of the last user action and the next time its label changes.
    pub(super) fn interaction_age(&self, now: Instant) -> Option<(String, Instant)> {
        let last = self.last_interaction?;
        let secs = now.saturating_duration_since(last).as_secs();
        let pair = |n, unit, rest, sub| {
            if rest == 0 { format!("{n}{unit} ago") } else { format!("{n}{unit} {rest}{sub} ago") }
        };
        let (label, step) = match secs {
            0..5 => ("Just now".to_string(), 5),
            // Give all sub-minute labels a shared tick even when the
            // underlying interactions happened a fraction of a second apart.
            5..60 => return Some((format!("{secs}s ago"), now + Duration::from_secs(1))),
            60..3600 => (format!("{}m ago", secs / 60), 60),
            3600..86400 => (pair(secs / 3600, 'h', (secs / 60) % 60, 'm'), 60),
            _ => (pair(secs / 86400, 'd', (secs / 3600) % 24, 'h'), 3600),
        };
        Some((label, last + Duration::from_secs((secs / step + 1) * step)))
    }

    fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let mut text = format!("{} {} {}", self.title, self.agent, self.folder).to_lowercase();
        if self.shared.is_some() { text.push_str(" shared checkout"); }
        query.split_whitespace().all(|term| text.contains(term))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchAction {
    Updates,
    Select(PaneId),
    Filter(TabFilter),
    Dismiss,
    Clear,
}

#[derive(Default)]
pub struct TabSearch {
    pub(crate) update_page: Option<super::updates::Page>,
    pub(crate) update_available: bool,
    pub query: String,
    pub tabs: Vec<TabRow>,
    pub results: Vec<usize>,
    pub selected: usize,
    pub scope: TabFilter,
    pub total: usize,
    pub(super) active: Option<PaneId>,
    /// Earliest change among the rows in the last frame.
    pub(crate) age_wake: Option<Instant>,
    first: usize,
    pressed: Option<SearchAction>,
}

fn capacity(height: f32) -> usize {
    let room = height - StripMetrics::HEIGHT - MARGIN * 2.0 - HEADER - PAD;
    ((room / ROW_H) as usize).clamp(1, MAX_ROWS)
}

impl TabSearch {
    pub fn refresh(&mut self, tabs: Vec<TabRow>, active: PaneId, height: f32) {
        if self.tabs != tabs || self.active != Some(active) {
            self.active = Some(active);
            let keep = self.picked().unwrap_or(active);
            self.tabs = tabs;
            self.filter();
            self.selected = self.results.iter().position(|&i| self.tabs[i].id == keep).unwrap_or(0);
        }
        self.reveal(height);
    }

    pub(crate) fn take_age_wake(&mut self, now: Instant) -> bool {
        self.age_wake.take_if(|due| *due <= now).is_some()
    }

    pub fn set_scope(&mut self, scope: TabFilter, height: f32) {
        if self.scope == scope { return; }
        self.scope = scope;
        self.pressed = None;
        self.filter();
        self.reveal(height);
    }

    fn filter(&mut self) {
        self.results.clear();
        self.results.extend(0..self.tabs.len());
        if self.scope == TabFilter::Recent {
            // Limit before searching so a query can only narrow this list.
            self.results.retain(|&i| self.tabs[i].last_interaction.is_some());
            self.results.sort_by_key(|&i| std::cmp::Reverse(self.tabs[i].last_interaction));
            self.results.truncate(RECENT_LIMIT);
        }
        self.total = self.results.len();
        let query = self.query.to_lowercase();
        self.results.retain(|&i| self.tabs[i].matches(&query));
        // With no query, Enter in Recent jumps back to the last other tab.
        // Keep this true after clearing the query too.
        let current = |&i: &usize| Some(self.tabs[i].id) == self.active;
        self.selected = match (self.scope, self.query.is_empty()) {
            (TabFilter::Recent, true) => self.results.iter().position(|i| !current(i)).unwrap_or(0),
            (TabFilter::All, true) => self.results.iter().position(current).unwrap_or(0),
            _ => 0,
        };
        self.first = 0;
    }

    pub fn type_text(&mut self, text: &str) {
        let room = crate::input::find::QUERY_MAX.saturating_sub(self.query.chars().count());
        let before = self.query.len();
        self.query.extend(text.chars().filter(|c| !c.is_control()).take(room));
        if self.query.len() != before {
            self.filter();
        }
    }

    pub fn backspace(&mut self) {
        if let Some((at, _)) = self.query.grapheme_indices(true).next_back() {
            self.query.truncate(at);
            self.filter();
        }
    }

    pub fn clear(&mut self) {
        self.query.clear();
        self.filter();
    }

    pub fn picked(&self) -> Option<PaneId> {
        self.results.get(self.selected).map(|&i| self.tabs[i].id)
    }

    fn reveal(&mut self, height: f32) {
        let n = capacity(height);
        self.first = self
            .first
            .min(self.selected)
            .min(self.results.len().saturating_sub(n))
            .max((self.selected + 1).saturating_sub(n));
    }

    pub fn step(&mut self, delta: isize, height: f32) {
        self.selected = self.selected.saturating_add_signed(delta).min(self.results.len().saturating_sub(1));
        self.reveal(height);
    }

    pub fn scroll(&mut self, delta: isize, height: f32) {
        let n = capacity(height);
        self.first = self.first.saturating_add_signed(delta).min(self.results.len().saturating_sub(n));
        self.selected = self.selected.clamp(self.first, self.first + n - 1);
    }

    pub fn click(&mut self, layout: &SearchLayout, (x, y): (f32, f32), pressed: bool) -> Option<SearchAction> {
        let action = if !layout.panel.contains(x, y) {
            Some(SearchAction::Dismiss)
        } else if layout.updates().is_some_and(|r| r.contains(x,y)) {
            Some(SearchAction::Updates)
        } else if layout.clear.is_some_and(|r| r.contains(x, y)) {
            Some(SearchAction::Clear)
        } else if layout.all.contains(x, y) {
            Some(SearchAction::Filter(TabFilter::All))
        } else if layout.recent.contains(x, y) {
            Some(SearchAction::Filter(TabFilter::Recent))
        } else {
            layout.hit(x, y).and_then(|at| {
                self.selected = at;
                self.picked().map(SearchAction::Select)
            })
        };
        if pressed {
            self.pressed = action;
            None
        } else {
            self.pressed.take().filter(|pressed| Some(*pressed) == action)
        }
    }

    pub fn layout(&self, size: LogicalSize<f32>, anchor: f32) -> SearchLayout {
        let w = (size.width - MARGIN * 2.0).clamp(0.0, 400.0);
        let x = (anchor.min(size.width - MARGIN) - w).max(MARGIN);
        let y = StripMetrics::HEIGHT + MARGIN;
        let n = capacity(size.height).min(self.results.len());
        let first = self.first.min(self.results.len() - n);
        let h = HEADER + PAD + ROW_H * n.max(1) as f32;
        let panel = Rect { x, y, w, h };
        let clear = (!self.query.is_empty()).then_some(Rect { x: panel.right() - 36.0, y: y + 10.0, w: 28.0, h: 28.0 });
        let filter_w = (w - 24.0).clamp(0.0, 124.0);
        let all = Rect { x: x + 12.0, y: y + 43.0, w: (filter_w * 0.4).round(), h: 28.0 };
        let recent = Rect { x: all.right(), w: filter_w - all.w, ..all };
        let rows = (0..n)
            .map(|i| {
                (
                    first + i,
                    Rect { x: x + PAD, y: y + HEADER + i as f32 * ROW_H, w: (w - 2.0 * PAD).max(0.0), h: ROW_H },
                )
            })
            .collect();
        let thumb = (n < self.results.len()).then(|| {
            let track = ROW_H * n as f32;
            let h = (track * n as f32 / self.results.len() as f32).max(14.0);
            let offset = (track - h) * first as f32 / (self.results.len() - n) as f32;
            Rect { x: panel.right() - 5.0, y: y + HEADER + offset, w: 3.0, h }
        });
        SearchLayout { panel, all, recent, rows, clear, thumb }
    }
}

pub struct SearchLayout {
    pub panel: Rect,
    pub all: Rect,
    pub recent: Rect,
    pub rows: Vec<(usize, Rect)>,
    pub clear: Option<Rect>,
    pub thumb: Option<Rect>,
}

impl SearchLayout {
    pub fn updates(&self) -> Option<Rect> {
        let w = (self.panel.right() - self.recent.right() - 20.0).min(132.0);
        (w >= 64.0).then_some(Rect { x: self.panel.right() - w - 12.0, w, ..self.recent })
    }

    pub fn empty_row(&self) -> Rect {
        Rect { y: self.panel.y + HEADER, h: ROW_H, ..self.panel }
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.rows.iter().find(|(_, r)| r.contains(x, y)).map(|&(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs() -> Vec<TabRow> {
        (1..=60)
            .map(|n| TabRow {
                id: PaneId(n),
                title: format!("Build {n}"),
                shared: None,
                last_interaction: None,
                agent: if n % 2 == 0 { "Codex" } else { "Claude Code" }.into(),
                folder: format!("~/work/project-{:02}", n % 3),
            })
            .collect()
    }

    #[test]
    fn a_shared_checkout_is_searchable_together_with_provider_and_folder() {
        let mut rows = tabs();
        rows[1].shared = Some(2);
        assert!(rows[1].matches("shared codex project-02"));
        assert!(!rows[1].matches("shared claude"));
        assert!(!rows[0].matches("shared"));
    }

    #[test]
    fn interaction_ages_count_only_visited_tabs_and_change_at_the_next_boundary() {
        let start = Instant::now();
        let mut row = tabs().remove(0);
        assert_eq!(row.interaction_age(start), None);
        row.last_interaction = Some(start);
        for (secs, label, next) in [
            (0, "Just now", 5), (4, "Just now", 5), (5, "5s ago", 6), (59, "59s ago", 60),
            (60, "1m ago", 120), (119, "1m ago", 120), (3599, "59m ago", 3600),
            (3600, "1h ago", 3660), (3663, "1h 1m ago", 3720), (86399, "23h 59m ago", 86400),
            (86400, "1d ago", 90000), (90200, "1d 1h ago", 93600),
        ] {
            let (text, due) = row.interaction_age(start + Duration::from_secs(secs)).unwrap();
            assert_eq!(text, label);
            assert_eq!(due, start + Duration::from_secs(next));
        }
    }

    #[test]
    fn search_filters_have_their_own_click_targets_above_the_results() {
        let size = LogicalSize::new(320.0, 200.0);
        let mut menu = TabSearch::default();
        menu.refresh(tabs(), PaneId(1), size.height);
        let layout = menu.layout(size, 220.0);
        let point = (layout.panel.x + 96.0, layout.panel.y + 58.0);
        assert_eq!(layout.hit(point.0, point.1), None, "the filter must not activate a tab");
        assert_eq!(menu.click(&layout, point, true), None);
        assert_eq!(menu.click(&layout, point, false), Some(SearchAction::Filter(TabFilter::Recent)));
        assert_eq!(menu.click(&layout, point, true), None);
        assert_eq!(menu.click(&layout, layout.all.centre(), false), None);
        assert_eq!(menu.click(&layout, layout.all.centre(), true), None);
        assert_eq!(menu.click(&layout, layout.all.centre(), false), Some(SearchAction::Filter(TabFilter::All)));
        let updates = layout.updates().unwrap();
        assert!(updates.x > layout.recent.right());
        assert_eq!(menu.click(&layout, updates.centre(), true), None);
        assert_eq!(menu.click(&layout, updates.centre(), false), Some(SearchAction::Updates));
        assert_eq!(menu.click(&layout, layout.all.centre(), true), None);
        assert_eq!(menu.click(&layout, updates.centre(), false), None);
        assert!(layout.recent.y + layout.recent.h <= layout.rows[0].1.y);
        assert!(layout.panel.y + layout.panel.h <= size.height - MARGIN);
    }

    #[test]
    fn recent_is_newest_first_and_search_only_narrows_the_last_eight_open_tabs() {
        let mut rows = tabs();
        let now = Instant::now();
        for (k, id) in [1, 3, 6, 2, 8, 12, 7, 10, 21, 6].into_iter().enumerate() {
            rows[id - 1].last_interaction = Some(now + Duration::from_secs(k as u64));
        }
        let mut menu = TabSearch::default();
        menu.refresh(rows.clone(), PaneId(6), 500.0);
        let ids = |m: &TabSearch| m.results.iter().map(|&i| m.tabs[i].id.0).collect::<Vec<_>>();
        menu.set_scope(TabFilter::Recent, 500.0);
        assert_eq!(ids(&menu), [6, 21, 10, 7, 12, 8, 2, 3]);
        assert_eq!(menu.picked(), Some(PaneId(21)));
        menu.type_text("codex");
        assert_eq!(ids(&menu), [6, 10, 12, 8, 2]);
        assert_eq!(menu.total, 8);
        menu.clear();
        assert_eq!(menu.picked(), Some(PaneId(21)), "clearing a query restores the jump back");
        menu.type_text("codex 40");
        assert!(menu.results.is_empty());
        menu.set_scope(menu.scope.other(), 500.0);
        assert_eq!(menu.query, "codex 40");
        assert_eq!(ids(&menu), [40]);
        menu.clear();
        assert_eq!(menu.results, (0..60).collect::<Vec<_>>());
        menu.set_scope(TabFilter::Recent, 500.0);
        rows.reverse();
        rows.retain(|t| t.id != PaneId(10));
        rows[0].title = "New background output".into();
        menu.refresh(rows, PaneId(6), 500.0);
        assert_eq!(ids(&menu), [6, 21, 7, 12, 8, 2, 3, 1]);
        assert_eq!(menu.picked(), Some(PaneId(21)));
    }

    #[test]
    fn recent_shows_only_visited_tabs_and_keeps_the_selection_visible_in_a_small_window() {
        let mut menu = TabSearch::default();
        let size = LogicalSize::new(320.0, 200.0);
        let mut rows = tabs();
        let now = Instant::now();
        rows[0].last_interaction = Some(now);
        rows[2].last_interaction = Some(now + Duration::from_secs(1));
        menu.refresh(rows.clone(), PaneId(3), size.height);
        menu.set_scope(TabFilter::Recent, size.height);
        assert_eq!(menu.results, [2, 0]);
        assert_eq!(menu.layout(size, 220.0).rows[0].0, menu.selected);
        rows.remove(0);
        menu.refresh(rows, PaneId(3), size.height);
        assert_eq!(menu.picked(), Some(PaneId(3)));
        assert_eq!(menu.total, 1);
        menu.set_scope(TabFilter::All, size.height);
        assert_eq!(menu.picked(), Some(PaneId(3)));
    }

    #[test]
    fn search_combines_name_provider_and_path_in_any_order() {
        let mut menu = TabSearch::default();
        menu.refresh(tabs(), PaneId(59), 450.0);
        assert_eq!(menu.picked(), Some(PaneId(59)));
        menu.type_text("CODEX project-02 bui");
        assert_eq!(menu.results.len(), 10);
        assert_eq!(menu.picked(), Some(PaneId(2)));
        menu.step(1, 450.0);
        assert_eq!(menu.picked(), Some(PaneId(8)));
        menu.type_text("xxx");
        assert_eq!(menu.picked(), None);
        assert!(menu.layout(LogicalSize::new(620.0, 450.0), 530.0).rows.is_empty());
        menu.clear();
        assert_eq!(menu.results.len(), 60);
        menu.type_text("Build 59");
        assert_eq!(menu.picked(), Some(PaneId(59)));
    }

    #[test]
    fn search_reveals_selection_and_resolves_by_pane_after_reordering() {
        let mut menu = TabSearch::default();
        for size in [LogicalSize::new(1280.0, 800.0), LogicalSize::new(320.0, 200.0)] {
            menu.refresh(tabs(), PaneId(55), size.height);
            menu.step(isize::MAX, size.height);
            let layout = menu.layout(size, size.width - 90.0);
            assert!(layout.panel.x >= MARGIN && layout.panel.right() <= size.width - MARGIN);
            assert!(layout.panel.y + layout.panel.h <= size.height - MARGIN);
            assert!(layout.thumb.is_some());
            let (x, y) = layout.rows.last().unwrap().1.centre();
            assert_eq!(layout.hit(x, y), Some(59));
            menu.scroll(-10, size.height);
            assert_eq!(menu.picked(), Some(PaneId(50)));
            let mut changed = tabs();
            changed.remove(0);
            menu.refresh(changed, PaneId(55), size.height);
            assert_eq!(menu.picked(), Some(PaneId(50)));
        }
    }

    #[test]
    fn clicking_a_row_selects_only_that_pane_on_release() {
        let size = LogicalSize::new(640.0, 500.0);
        let mut menu = TabSearch::default();
        menu.refresh(tabs(), PaneId(1), size.height);
        let layout = menu.layout(size, 550.0);
        let point = layout.rows[2].1.centre();
        assert_eq!(menu.click(&layout, point, true), None);
        let mut changed = tabs();
        changed.remove(2);
        menu.refresh(changed, PaneId(1), size.height);
        let layout = menu.layout(size, 550.0);
        assert_eq!(menu.click(&layout, point, false), None, "that pane closed");
        assert_eq!(menu.click(&layout, point, true), None);
        assert_eq!(menu.click(&layout, point, false), Some(SearchAction::Select(PaneId(4))));
        assert_eq!(menu.click(&layout, (2.0, 2.0), true), None);
        assert_eq!(menu.click(&layout, (2.0, 2.0), false), Some(SearchAction::Dismiss));
    }

    #[test]
    fn input_handles_composed_characters_and_ignores_controls() {
        let mut menu = TabSearch::default();
        menu.type_text("Ridge\n\t👩‍💻");
        menu.backspace();
        assert_eq!(menu.query, "Ridge");
    }
}
