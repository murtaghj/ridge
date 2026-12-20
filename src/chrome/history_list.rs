//! The earlier-runs picker: a table of the runs Ridge remembers, newest
//! first, each with the tabs it had. A run reopens whole; a tab reopens
//! alone. Pure: the window owns the state, `draw` paints it.

use crate::agent::sessions::{HistoryEntry, tab_label, when};
use crate::chrome::strip::{Rect, StripMetrics};
use winit::dpi::LogicalSize;

/// What was chosen to reopen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Every window and tab of the run at this place in the history.
    Run(usize),
    /// One tab of it, into the window the picker is in.
    Tab { run: usize, window: usize, tab: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// A run: when it was saved and how much it held.
    Run { run: usize, when: String, summary: String },
    /// One of its tabs: its name, and what it was doing.
    Tab { pick: Pick, name: String, doing: Option<String> },
}

impl Item {
    pub fn pick(&self) -> Pick {
        match self {
            Item::Run { run, .. } => Pick::Run(*run),
            Item::Tab { pick, .. } => *pick,
        }
    }
}

/// The table's rows for `history` (newest first), read at `now` in the
/// local time `east` seconds from UTC.
pub fn items(history: &[HistoryEntry], now: u64, east: i64) -> Vec<Item> {
    let count = |n: usize, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
    let mut items = Vec::new();
    for (run, entry) in history.iter().enumerate() {
        let windows = &entry.snapshot.windows;
        let tabs: usize = windows.iter().map(|w| w.tabs.len()).sum();
        let sessions = count(tabs, if windows.iter().any(|w| !w.splits.is_empty()) { "pane" } else { "tab" });
        let summary = if windows.len() > 1 { format!("{}, {sessions}", count(windows.len(), "window")) } else { sessions };
        items.push(Item::Run { run, when: when(entry.saved_at, now, east), summary });
        for (window, snap) in windows.iter().enumerate() {
            for (tab, saved) in snap.tabs.iter().enumerate() {
                let (name, doing) = tab_label(saved);
                items.push(Item::Tab { pick: Pick::Tab { run, window, tab }, name, doing });
            }
        }
    }
    items
}

pub struct HistoryMetrics;

impl HistoryMetrics {
    pub const WIDTH: f32 = 560.0;
    pub const PAD: f32 = 12.0;
    pub const TITLE_H: f32 = 34.0;
    pub const RUN_H: f32 = 30.0;
    pub const TAB_H: f32 = 24.0;
    /// Space above every run but the first.
    pub const RUN_GAP: f32 = 8.0;
    pub const HINT_H: f32 = 28.0;
    pub const TOP: f32 = 24.0;
    pub const RADIUS: f32 = 12.0;
    /// Where a tab's name starts, under its run.
    pub const TAB_X: f32 = 20.0;
}

/// The open picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryMenu {
    pub items: Vec<Item>,
    pub selected: Option<usize>,
    /// The first item shown: how far the table is scrolled.
    pub first: usize,
}

impl HistoryMenu {
    /// Open on the newest run.
    pub fn new(items: Vec<Item>) -> HistoryMenu {
        let selected = (!items.is_empty()).then_some(0);
        HistoryMenu { items, selected, first: 0 }
    }

    /// The table as it is drawn in a window of `size`, scrolled as it is.
    pub fn layout(&self, size: LogicalSize<f32>) -> HistoryLayout {
        layout(size, &self.items, self.first)
    }

    /// Scroll so the selected row is among those shown.
    pub fn reveal(&mut self, size: LogicalSize<f32>) {
        let Some(at) = self.selected else { return };
        if at < self.first {
            self.first = at;
        }
        while self.first < at && self.first + layout(size, &self.items, self.first).rows.len() <= at {
            self.first += 1;
        }
    }

    /// Keep the table in range (no room left empty under its last row) and
    /// the selection, which Enter reopens, on a row that shows. Call after
    /// anything that moves the table or changes its size.
    pub fn clamp_to_view(&mut self, size: LogicalSize<f32>) {
        self.first = self.first.min(self.items.len().saturating_sub(1));
        while self.first > 0 && layout(size, &self.items, self.first - 1).hidden == 0 {
            self.first -= 1;
        }
        let shown = self.layout(size).rows.len();
        if let Some(at) = self.selected {
            self.selected = Some(at.clamp(self.first, (self.first + shown).saturating_sub(1).max(self.first)));
        }
    }

    /// Scroll `by` rows (down when positive), never past either end.
    pub fn scroll(&mut self, by: i32, size: LogicalSize<f32>) {
        self.first = (self.first as i64 + i64::from(by)).max(0) as usize;
        self.clamp_to_view(size);
    }

    /// Move the selection by `delta` rows, stopping at the ends.
    pub fn move_selection(&mut self, delta: i32) {
        let Some(at) = self.selected else { return };
        let last = self.items.len().saturating_sub(1) as i64;
        self.selected = Some((at as i64 + i64::from(delta)).clamp(0, last) as usize);
    }

    pub fn picked(&self) -> Option<Pick> {
        self.items.get(self.selected?).map(Item::pick)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HistoryLayout {
    pub panel: Rect,
    pub title: Rect,
    /// The first item shown: those before it are scrolled away.
    pub first: usize,
    /// One per item shown, in order, from `first`.
    pub rows: Vec<Rect>,
    /// Items below, that did not fit.
    pub hidden: usize,
    pub hint: Rect,
}

/// The picker centred under the strip in a window of `size`, scrolled so
/// that item `first` is the first shown.
pub fn layout(size: LogicalSize<f32>, items: &[Item], first: usize) -> HistoryLayout {
    type M = HistoryMetrics;
    let w = M::WIDTH.min(size.width);
    let x = ((size.width - w) / 2.0).max(0.0);
    // Under the strip where there is room, higher in a short window.
    let y = (StripMetrics::HEIGHT + M::TOP).min((size.height - (2.0 * M::PAD + M::TITLE_H + M::RUN_H + M::HINT_H)).max(0.0));
    let inner = Rect { x: x + M::PAD, y: y + M::PAD, w: w - 2.0 * M::PAD, h: 0.0 };
    let title = Rect { h: M::TITLE_H, ..inner };
    // What the rows may fill: down to the hint, inside the window.
    let limit = size.height - M::PAD - M::HINT_H - M::PAD;
    let mut top = title.y + title.h;
    let mut rows = Vec::new();
    let first = first.min(items.len().saturating_sub(1));
    let items = &items[first.min(items.len())..];
    for (i, item) in items.iter().enumerate() {
        let (h, gap) = match item {
            Item::Run { .. } => (M::RUN_H, if i == 0 { 0.0 } else { M::RUN_GAP }),
            Item::Tab { .. } => (M::TAB_H, 0.0),
        };
        if top + gap + h > limit && !rows.is_empty() {
            break;
        }
        rows.push(Rect { y: top + gap, h, ..inner });
        top += gap + h;
    }
    let hint = Rect { y: top, h: M::HINT_H, ..inner };
    let panel = Rect { x, y, w, h: hint.y + hint.h + M::PAD - y };
    HistoryLayout { panel, title, first, hidden: items.len() - rows.len(), rows, hint }
}

/// The item at (x, y), if any: its place among all the items.
pub fn hit(layout: &HistoryLayout, x: f32, y: f32) -> Option<usize> {
    layout.rows.iter().position(|r| r.contains(x, y)).map(|i| layout.first + i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::sessions::{SavedSession, Snapshot, TabSnap, WindowSnap};

    type M = HistoryMetrics;

    fn tab(agent: Option<&str>, cwd: &str, title: Option<&str>) -> TabSnap {
        TabSnap {
            cwd: Some(cwd.into()),
            agent: agent.map(|a| SavedSession::capture(a, None, cwd.into(), &[])),
            title: title.map(str::to_string),
            ..Default::default()
        }
    }

    fn history() -> Vec<HistoryEntry> {
        let now = 1_796_891_400;
        let first = Snapshot {
            windows: vec![
                WindowSnap { tabs: vec![tab(Some("claude"), "/u/ridge", Some("Fix the strip")), tab(None, "/u/notes", None)], active: 0, ..Default::default() },
                WindowSnap { tabs: vec![tab(Some("codex"), "/u/api", None)], active: 0, ..Default::default() },
            ],
        };
        let second = Snapshot { windows: vec![WindowSnap { tabs: vec![tab(Some("claude"), "/u/atlas", None)], active: 0, ..Default::default() }] };
        vec![HistoryEntry { saved_at: now - 600, snapshot: first }, HistoryEntry { saved_at: now - 2 * 86_400, snapshot: second }]
    }

    fn rows() -> Vec<Item> {
        items(&history(), 1_796_891_400, 0)
    }

    #[test]
    fn each_run_is_a_row_with_its_tabs_under_it() {
        let rows = rows();
        assert_eq!(rows.len(), 6, "two runs, three tabs and one");
        assert_eq!(rows[0], Item::Run { run: 0, when: "Today 08:20".into(), summary: "2 windows, 3 tabs".into() });
        assert_eq!(rows[1], Item::Tab { pick: Pick::Tab { run: 0, window: 0, tab: 0 }, name: "claude — ridge".into(), doing: Some("Fix the strip".into()) });
        assert_eq!(rows[2].pick(), Pick::Tab { run: 0, window: 0, tab: 1 });
        assert_eq!(rows[3], Item::Tab { pick: Pick::Tab { run: 0, window: 1, tab: 0 }, name: "codex — api".into(), doing: None });
        assert_eq!(rows[4], Item::Run { run: 1, when: "8 Dec 08:30".into(), summary: "1 tab".into() });
        assert!(items(&[], 0, 0).is_empty());
    }

    #[test]
    fn the_selection_starts_on_the_newest_run_and_stops_at_the_ends() {
        let mut menu = HistoryMenu::new(rows());
        assert_eq!(menu.picked(), Some(Pick::Run(0)));
        menu.move_selection(-1);
        assert_eq!(menu.selected, Some(0));
        menu.move_selection(2);
        assert_eq!(menu.picked(), Some(Pick::Tab { run: 0, window: 0, tab: 1 }));
        menu.move_selection(99);
        assert_eq!(menu.selected, Some(5));
        let mut empty = HistoryMenu::new(Vec::new());
        empty.move_selection(1);
        assert_eq!((empty.selected, empty.picked()), (None, None));
    }

    #[test]
    fn the_table_is_centred_and_its_rows_stack() {
        let rows = rows();
        let l = layout(LogicalSize::new(1200.0, 800.0), &rows, 0);
        assert_eq!((l.panel.w, l.panel.x), (M::WIDTH, (1200.0 - M::WIDTH) / 2.0));
        assert_eq!(l.panel.y, StripMetrics::HEIGHT + M::TOP);
        assert_eq!((l.rows.len(), l.hidden), (6, 0));
        assert_eq!((l.rows[0].h, l.rows[1].h), (M::RUN_H, M::TAB_H));
        assert!(l.title.y + l.title.h <= l.rows[0].y);
        for pair in l.rows.windows(2) {
            assert!(pair[0].y + pair[0].h <= pair[1].y);
        }
        assert_eq!(l.rows[4].y, l.rows[3].y + M::TAB_H + M::RUN_GAP, "a gap above the next run");
        assert!(l.rows[5].y + l.rows[5].h <= l.hint.y && l.hint.y + l.hint.h <= l.panel.y + l.panel.h);
        assert!(l.rows.iter().all(|r| r.x >= l.panel.x && r.right() <= l.panel.right()));
        let (x, y) = l.rows[3].centre();
        assert_eq!(hit(&l, x, y), Some(3));
        assert_eq!(hit(&l, l.title.x + 4.0, l.title.y + 4.0), None);
    }

    #[test]
    fn a_short_or_narrow_window_still_holds_the_table() {
        let rows = rows();
        let l = layout(LogicalSize::new(400.0, 260.0), &rows, 0);
        assert!(l.panel.x >= 0.0 && l.panel.right() <= 400.0);
        assert!(l.panel.y + l.panel.h <= 260.0, "{:?}", l.panel);
        assert!(l.hidden > 0 && l.rows.len() + l.hidden == rows.len());
        assert!(!l.rows.is_empty());
    }

    /// A five-tab run, then a fifteen-tab one: 22 entries.
    fn long_history() -> Vec<Item> {
        let run = |run: usize, tabs: usize| {
            let mut items = vec![Item::Run { run, when: "Today 08:20".into(), summary: format!("{tabs} tabs") }];
            items.extend((0..tabs).map(|tab| Item::Tab { pick: Pick::Tab { run, window: 0, tab }, name: format!("shell {tab}"), doing: None }));
            items
        };
        [run(0, 5), run(1, 15)].concat()
    }

    /// R1-09: in a window the size of half a laptop screen, every entry
    /// can be scrolled to, and the one Enter would reopen always shows.
    #[test]
    fn a_short_window_scrolls_to_every_entry_and_keeps_the_selection_in_view() {
        let size = LogicalSize::new(1002.0, 427.0);
        let items = long_history();
        let mut menu = HistoryMenu::new(items.clone());
        let shows = |menu: &HistoryMenu, at: usize| {
            let l = menu.layout(size);
            at >= l.first && at < l.first + l.rows.len()
        };
        let l = menu.layout(size);
        assert!(l.hidden > 0 && l.first == 0);
        // Down, all the way: the selected entry is always one of those shown,
        // and the row under the pointer there is that entry.
        for _ in 0..items.len() + 3 {
            menu.move_selection(1);
            menu.reveal(size);
            let (l, at) = (menu.layout(size), menu.selected.unwrap());
            assert!(shows(&menu, at), "{at} is shown");
            let (x, y) = l.rows[at - l.first].centre();
            assert_eq!(hit(&l, x, y), Some(at));
            assert!(l.hint.y + l.hint.h <= l.panel.y + l.panel.h && l.panel.y + l.panel.h <= size.height, "the hint stays, inside the window");
        }
        assert_eq!(menu.picked(), items.last().map(Item::pick));
        assert_eq!(menu.layout(size).hidden, 0);
        for _ in 0..items.len() {
            menu.move_selection(-1);
            menu.reveal(size);
            assert!(shows(&menu, menu.selected.unwrap()));
        }
        assert_eq!((menu.first, menu.selected), (0, Some(0)));
        // The wheel shows every entry in turn, never runs past the end, and
        // the selection keeps to what shows.
        let mut seen = vec![false; items.len()];
        for _ in 0..items.len() {
            let l = menu.layout(size);
            seen[l.first..l.first + l.rows.len()].iter_mut().for_each(|s| *s = true);
            assert!(shows(&menu, menu.selected.unwrap()));
            menu.scroll(1, size);
        }
        assert!(seen.iter().all(|&s| s), "{seen:?}");
        let end = menu.first;
        assert_eq!(menu.layout(size).hidden, 0);
        menu.scroll(5, size);
        assert_eq!(menu.first, end, "no further than the last entry");
        menu.scroll(-100, size);
        assert_eq!(menu.first, 0);
        // The window gets shorter: the selection comes back into view.
        menu.selected = Some(8);
        menu.reveal(size);
        let short = LogicalSize::new(1002.0, 300.0);
        menu.clamp_to_view(short);
        let l = menu.layout(short);
        let at = menu.selected.unwrap();
        assert!(at >= l.first && at < l.first + l.rows.len());
        // Taller again: no empty room left under the last entry.
        menu.scroll(100, short);
        menu.clamp_to_view(LogicalSize::new(1002.0, 2000.0));
        assert_eq!(menu.first, 0);
        // A click above the first entry shown is on none of them.
        let l = menu.layout(size);
        assert_eq!(hit(&l, l.title.x + 4.0, l.title.y + 4.0), None);
    }
}
