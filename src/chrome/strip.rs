//! Tab strip geometry in logical pixels. Layout and hit-testing are
//! tested without a window.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Linux,
}

impl Platform {
    pub fn current() -> Platform {
        if cfg!(target_os = "macos") { Platform::MacOs } else { Platform::Linux }
    }
}

pub struct StripMetrics;

impl StripMetrics {
    pub const HEIGHT: f32 = 46.0;
    pub const TAB_H: f32 = 36.0;
    pub const TAB_MAX_W: f32 = 224.0;
    // Keep two digits visible beside the icon at 15 tabs in 1280 px.
    // Linux reserves more width for the active title and window buttons.
    pub const TAB_PAD_L: f32 = if cfg!(target_os = "macos") { 14.0 } else { 12.0 };
    pub const TAB_PAD_R: f32 = 8.0;
    pub const GAP: f32 = 10.0;
    // The wider Linux title needs two extra pixels on a crowded strip.
    const TIGHT_GAP: f32 = if cfg!(target_os = "macos") { 7.0 } else { 6.0 };
    pub const ICON: f32 = 14.0;
    pub const CLOSE: f32 = 20.0;
    pub const PLUS: f32 = 28.0;
    pub const PLUS_GAP: f32 = 8.0;
    pub const PAD_R: f32 = 10.0;
    pub const MAC_TABS_X: f32 = 90.0;
    pub const LINUX_TABS_X: f32 = 10.0;
    pub const WIN_BTN: f32 = 28.0;
    pub const WIN_BTN_GAP: f32 = 4.0;
    pub const RADIUS: f32 = 10.0;
    pub const PILL_H: f32 = 30.0;
    pub const AWAKE_W: f32 = 36.0;
    /// Fits the inbox and the widest count, so tabs never shift as requests arrive.
    pub const INBOX_W: f32 = 60.0;
    pub const TITLE_PX: f32 = 13.0;
    pub const SEPARATOR_H: f32 = 16.0;
    /// Below this tab width only the icon (or, on the active tab, the ×) shows.
    // Keep 16 px for two digits on a narrow inactive tab.
    pub const HIDE_TITLE_BELOW: f32 = Self::TAB_PAD_L + Self::ICON + Self::TIGHT_GAP + 16.0 + Self::TAB_PAD_R;
    /// Below this width inactive tabs lose their ×.
    pub const HIDE_INACTIVE_CLOSE_BELOW: f32 = 92.0;
    /// Below this width even the active tab loses its ×.
    pub const HIDE_ACTIVE_CLOSE_BELOW: f32 = 44.0;
    /// How many characters of its title the tab you are in keeps room
    /// for, however crowded the strip.
    pub const ACTIVE_TITLE_CHARS: usize = 12;
    /// A title character's width at `TITLE_PX`, erring wide. Measured in
    /// the macOS UI font at the active tab's weight: ordinary titles set
    /// 5-6 px a character, all capitals 7.4, and a title cut in the middle
    /// spends 8 px more on its ellipsis; this leaves room for twelve
    /// capitals and the ellipsis (the test
    /// `twelve_characters_of_real_titles_fit_the_room_kept_for_them`).
    /// Linux can fall back to DejaVu Sans Bold, which needs more room
    /// for the same twelve capitals and its full-em ellipsis.
    pub const TITLE_CHAR_W: f32 = if cfg!(target_os = "macos") { 8.5 } else { 11.5 };
    /// The narrowest a tab gets while there is room to spare: its glyph,
    /// with a little room each side.
    pub const MIN_TAB_W: f32 = 28.0;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn centre(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TabSlot {
    pub rect: Rect,
    pub(crate) has_chip: bool,
    /// `None` on a narrow active tab, which shows its × instead.
    pub icon: Option<Rect>,
    pub title: Option<Rect>,
    pub close: Option<Rect>,
}

impl TabSlot {
    /// The same slot moved `dx` px sideways.
    pub fn shifted(&self, dx: f32) -> TabSlot {
        let mv = |r: Rect| Rect { x: r.x + dx, ..r };
        TabSlot { has_chip: self.has_chip, rect: mv(self.rect), icon: self.icon.map(mv), title: self.title.map(mv), close: self.close.map(mv) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowButton {
    Minimise,
    Maximise,
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StripLayout {
    pub tabs: Vec<TabSlot>,
    /// The range of tab indices reachable on this strip, including folded members.
    pub visible: std::ops::Range<usize>,
    pub separators: Vec<Rect>,
    pub plus: Rect,
    pub search: Rect,
    pub window_buttons: Vec<(WindowButton, Rect)>,
    pub drag_area: Rect,
    /// The keep-awake button.
    pub awake: Rect,
    /// Both the inbox and the count open Needs You.
    pub count: Rect,
    pub waiting: usize,
}

/// What the strip shows besides tabs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StripExtras {
    /// In macOS full screen the traffic lights live in the system bar.
    pub fullscreen: bool,
    /// Panes waiting for the user.
    pub waiting: usize,
    /// The tabs folded away into their team's lead: bit `i` for tab `i`.
    pub hidden: u128,
    /// Only allocated for windows with more than 128 sessions.
    pub hidden_tail: Vec<bool>,
    /// Room for team leads' chips, in front of their tabs.
    pub pills: Pills,
}

impl StripExtras {
    pub fn hides(&self, tab: usize) -> bool {
        if tab < 128 { self.hidden >> tab & 1 == 1 } else { self.hidden_tail.get(tab - 128).copied().unwrap_or(false) }
    }
}

/// How a team member's state shows in its folded lead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
    Idle,
    Working,
    Waiting,
    Done,
    Failed,
}

/// A tab's place in a team.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TeamMark {
    #[default]
    None,
    Member,
    /// The lead, with its members' states, oldest first.
    Lead { members: Vec<Dot>, folded: bool, hue: u8 },
}

/// The most members a folded lead shows a dot for.
pub const DOTS_MAX: usize = 6;

/// What a lead's chip says while its team is unfolded: how many of the
/// team need the user, or just how many there are.
pub fn chip_label(members: &[Dot]) -> String {
    let needs = members.iter().filter(|d| matches!(d, Dot::Waiting | Dot::Failed)).count();
    if needs > 0 { format!("{needs} of {}", members.len()) } else { members.len().to_string() }
}

/// A folded lead's dots: their size and the room each takes.
pub const DOT: f32 = 7.0;
pub const DOT_STEP: f32 = 11.0;
/// The arrow that unfolds, after the dots.
pub const CHIP_ARROW: f32 = 12.0;
/// Between a folded lead's pill and its dots.
pub const DOTS_GAP: f32 = 6.0;

/// How wide a pill saying `label` is.
pub fn pill_width(label: &str) -> f32 {
    2.0 * CHIP_PAD + 6.5 * label.len() as f32
}
const CHIP_PAD: f32 = 7.0;

/// How wide a lead's chip is.
pub fn chip_width(mark: &TeamMark) -> f32 {
    match mark {
        TeamMark::Lead { members, folded, .. } => {
            let dots = if *folded { DOTS_GAP + members.len().min(DOTS_MAX) as f32 * DOT_STEP } else { 0.0 };
            (pill_width(&chip_label(members)) + dots).ceil()
        },
        _ => 0.0,
    }
}

/// The gap between a lead's chip and its tab.
pub const CHIP_GAP: f32 = 6.0;

/// Where a lead's chip goes: in front of its tab, in room the layout
/// kept for it (see [`Pills`]).
pub fn chip_rect(slot: &TabSlot, mark: &TeamMark) -> Option<Rect> {
    let w = chip_width(mark);
    if !slot.has_chip || w == 0.0 || slot.rect.w == 0.0 {
        return None;
    }
    let h = 18.0;
    Some(Rect { x: slot.rect.x - CHIP_GAP - w, y: slot.rect.y + (slot.rect.h - h) / 2.0, w, h })
}

/// The room to keep in front of tabs for their chips: which tabs, and
/// how wide each chip is. Six at most; more go without.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pills {
    at: [u8; 6],
    w: [u16; 6],
    n: u8,
}

impl Pills {
    pub fn push(&mut self, tab: usize, width: f32) {
        let n = usize::from(self.n);
        if n < self.at.len() && tab < 256 && width > 0.0 {
            self.at[n] = tab as u8;
            self.w[n] = width.ceil() as u16;
            self.n += 1;
        }
    }

    /// The room kept in front of `tab`, the gaps round its chip included.
    pub fn before(&self, tab: usize) -> f32 {
        (0..usize::from(self.n)).filter(|&k| usize::from(self.at[k]) == tab).map(|k| f32::from(self.w[k]) + 2.0 * CHIP_GAP).sum()
    }

    fn total(&self) -> f32 {
        (0..usize::from(self.n)).map(|k| f32::from(self.w[k]) + 2.0 * CHIP_GAP).sum()
    }
}

/// The count's text: the number, or `99+` past 99.
pub fn count_label(n: usize) -> String {
    if n > 99 { "99+".to_string() } else { n.to_string() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripHit {
    Tab(usize),
    Close(usize),
    Plus,
    WindowButton(WindowButton),
    KeepAwake,
    NeedsYou,
    SearchTabs,
    /// Strip background: drags the window.
    Empty,
    /// Below the strip (the terminal).
    Outside,
}

/// How wide the tab you are in stays, however many tabs there are (while
/// the others still fit): room for `ACTIVE_TITLE_CHARS` of its title
/// between its icon and its ×.
pub const ACTIVE_MIN_W: f32 = {
    type M = StripMetrics;
    M::TAB_PAD_L + M::ICON + 2.0 * M::TIGHT_GAP + M::ACTIVE_TITLE_CHARS as f32 * M::TITLE_CHAR_W + M::CLOSE + M::TAB_PAD_R
};

/// Lay out `n_tabs` tabs in a strip `width` logical px wide. Tabs are
/// `TAB_MAX_W` wide until they don't fit, then share the space equally,
/// except the tab you are in, which keeps `ACTIVE_MIN_W` while the others
/// stay at least `MIN_TAB_W`; parts drop out as they narrow (title, then
/// the ×).
pub fn layout_strip(
    width: f32,
    n_tabs: usize,
    active: usize,
    hovered: Option<usize>,
    platform: Platform,
    extras: StripExtras,
) -> StripLayout {
    layout_strip_from(width, n_tabs, active, hovered, platform, extras, 0)
}

pub(crate) fn layout_strip_from(
    width: f32, n_tabs: usize, active: usize, hovered: Option<usize>,
    platform: Platform, extras: StripExtras, first: usize,
) -> StripLayout {
    type M = StripMetrics;
    let x0 = match platform {
        Platform::MacOs if extras.fullscreen => M::PAD_R,
        Platform::MacOs => M::MAC_TABS_X,
        Platform::Linux => M::LINUX_TABS_X,
    };

    // Window buttons (Linux), right-aligned, minimise → close left to right.
    let mut window_buttons = Vec::new();
    let mut right_limit = width - M::PAD_R;
    if platform == Platform::Linux {
        // On the same line as `+` and the extras.
        let y = M::HEIGHT - 4.0 - M::WIN_BTN;
        let kinds = [WindowButton::Minimise, WindowButton::Maximise, WindowButton::Close];
        let block = 3.0 * M::WIN_BTN + 2.0 * M::WIN_BTN_GAP;
        let start = right_limit - block;
        for (i, kind) in kinds.into_iter().enumerate() {
            let x = start + i as f32 * (M::WIN_BTN + M::WIN_BTN_GAP);
            window_buttons.push((kind, Rect { x, y, w: M::WIN_BTN, h: M::WIN_BTN }));
        }
        right_limit = start - M::PLUS_GAP;
    }

    let unfolded: Vec<_> = (0..n_tabs).filter(|&i| !extras.hides(i)).collect();
    let shown = unfolded.len();
    let n = shown.max(1) as f32;
    // Reserve both the new-tab and search buttons, including the gaps
    // between the tabs, the two buttons and the agent pill.
    let room = right_limit - x0 - 2.0 * M::PLUS - 3.0 * M::PLUS_GAP;
    // Tighten the pill before taking room from a tab title. The number
    // of requests never moves either click target.
    let compact = room < n * M::TAB_MAX_W + M::AWAKE_W + M::INBOX_W;
    let (cup_w, inbox_w) = if compact { (32.0, 46.0) } else { (M::AWAKE_W, M::INBOX_W) };
    let y = M::HEIGHT - 4.0 - (M::PLUS + M::PILL_H) / 2.0;
    let count = Rect { x: right_limit - inbox_w, y, w: inbox_w, h: M::PILL_H };
    let awake = Rect { x: count.x - cup_w, w: cup_w, ..count };
    let search = Rect {
        x: awake.x - M::PLUS_GAP - M::PLUS, y: M::HEIGHT - 4.0 - M::PLUS, w: M::PLUS, h: M::PLUS,
    };
    let budget = (room - cup_w - inbox_w).max(0.0);
    let chip = |i| {
        let w = extras.pills.before(i);
        if w + M::MIN_TAB_W <= budget { w } else { 0.0 }
    };
    // Keep the left edge stable while the active tab fits. If it would
    // disappear, slide just far enough to reveal it, then fill any spare
    // space at the right edge with earlier tabs.
    let mut range = 0..n_tabs;
    let mut visible = unfolded.as_slice();
    if shown > 1 && n * M::MIN_TAB_W + extras.pills.total() > budget {
        let cost = |at: usize| M::MIN_TAB_W + chip(unfolded[at]);
        let mut start = unfolded.partition_point(|&i| i < active).min(shown - 1);
        let mut end = start + 1;
        let reserve = (ACTIVE_MIN_W - M::MIN_TAB_W).min(budget / 2.0);
        let mut spare = budget - reserve - cost(start);
        while start > 0 && unfolded[start - 1] >= first && cost(start - 1) <= spare {
            start -= 1;
            spare -= cost(start);
        }
        while end < shown && cost(end) <= spare {
            spare -= cost(end);
            end += 1;
        }
        while start > 0 && cost(start - 1) <= spare {
            start -= 1;
            spare -= cost(start);
        }
        visible = &unfolded[start..end];
        range = unfolded[start]..unfolded.get(end).copied().unwrap_or(n_tabs);
    }
    let shown = visible.len();
    let n = shown.max(1) as f32;
    let available = (budget - visible.iter().map(|&i| chip(i)).sum::<f32>()).max(0.0);
    // Whole pixels: crisp edges, and n tabs never add up past `available`.
    let tab_w = (available / n).floor().min(M::TAB_MAX_W);
    // Crowded, the tab you are in keeps room for its name, so long as the
    // others keep room for their glyphs; they share what is left. Not if
    // it would still be too narrow for a title: then it would show only
    // its ×, where the equal share shows its glyph.
    let widened = (active < n_tabs && !extras.hides(active) && shown > 1 && tab_w < ACTIVE_MIN_W)
        .then(|| (available - (shown - 1) as f32 * M::MIN_TAB_W).min(ACTIVE_MIN_W).floor())
        .filter(|&w| w > tab_w && w >= M::HIDE_TITLE_BELOW);
    let (active_w, tab_w) = match widened {
        Some(active_w) => (active_w, ((available - active_w) / (shown - 1) as f32).floor().min(M::TAB_MAX_W)),
        None => (tab_w, tab_w),
    };
    let tab_y = M::HEIGHT - M::TAB_H;

    let mut next_x = x0;
    let tabs: Vec<TabSlot> = (0..n_tabs)
        .map(|i| {
            if extras.hides(i) || !range.contains(&i) {
                return TabSlot {
                    rect: Rect { x: next_x, y: tab_y, w: 0.0, h: M::TAB_H },
                    has_chip: false, icon: None, title: None, close: None,
                };
            }
            let space = chip(i);
            next_x += space;
            let w = if i == active { active_w } else { tab_w };
            let mut slot = tab_slot(Rect { x: next_x, y: tab_y, w, h: M::TAB_H }, i == active);
            slot.has_chip = space > 0.0;
            next_x += w;
            slot
        })
        .collect();

    // A separator between two neighbours that show, unless either is
    // active or hovered.
    let quiet = |i: usize| i != active && Some(i) != hovered;
    let separators = visible
        .windows(2)
        .filter(|pair| quiet(pair[0]) && quiet(pair[1]))
        .map(|pair| pair[1])
        .map(|i| {
            let (_, cy) = tabs[i].rect.centre();
            Rect { x: tabs[i].rect.x, y: cy - M::SEPARATOR_H / 2.0, w: 1.0, h: M::SEPARATOR_H }
        })
        .collect();

    let tabs_end = tabs.last().map_or(x0, |t| t.rect.right());
    let plus = Rect {
        x: tabs_end + M::PLUS_GAP,
        y: M::HEIGHT - 4.0 - M::PLUS,
        w: M::PLUS,
        h: M::PLUS,
    };
    StripLayout {
        tabs,
        visible: range,
        separators,
        plus,
        search,
        window_buttons,
        drag_area: Rect { x: 0.0, y: 0.0, w: width, h: M::HEIGHT },
        awake,
        count,
        waiting: extras.waiting,
    }
}

fn tab_slot(rect: Rect, active: bool) -> TabSlot {
    type M = StripMetrics;
    let close_w = if active { M::HIDE_ACTIVE_CLOSE_BELOW } else { M::HIDE_INACTIVE_CLOSE_BELOW };
    let has_close = rect.w >= close_w;
    let has_title = rect.w >= M::HIDE_TITLE_BELOW;
    let (_, cy) = rect.centre();
    let centred = |size: f32| Rect {
        x: rect.x + (rect.w - size) / 2.0,
        y: cy - size / 2.0,
        w: size,
        h: size,
    };

    if !has_title {
        // Narrow: one thing, centred. The active tab shows its ×, others the icon.
        return if active && has_close {
            TabSlot { has_chip: false, rect, icon: None, title: None, close: Some(centred(M::CLOSE)) }
        } else {
            TabSlot { has_chip: false, rect, icon: Some(centred(M::ICON)), title: None, close: None }
        };
    }

    let icon = Rect { x: rect.x + M::TAB_PAD_L, y: cy - M::ICON / 2.0, w: M::ICON, h: M::ICON };
    let close = has_close.then(|| Rect {
        x: rect.right() - M::TAB_PAD_R - M::CLOSE,
        y: cy - M::CLOSE / 2.0,
        w: M::CLOSE,
        h: M::CLOSE,
    });
    // Restore the normal gaps either side of the title as space allows.
    let gap = (M::TIGHT_GAP + (rect.w - ACTIVE_MIN_W) / 2.0).floor().clamp(M::TIGHT_GAP, M::GAP);
    let title_x = icon.right() + gap;
    let title_end = close.map_or(rect.right() - M::TAB_PAD_R, |c| c.x - gap);
    let title = (title_end > title_x).then_some(Rect { x: title_x, y: rect.y, w: title_end - title_x, h: rect.h });
    TabSlot { has_chip: false, rect, icon: Some(icon), title, close }
}

pub fn hit_test(layout: &StripLayout, x: f32, y: f32) -> StripHit {
    if y >= StripMetrics::HEIGHT {
        return StripHit::Outside;
    }
    if let Some((kind, _)) = layout.window_buttons.iter().find(|(_, r)| r.contains(x, y)) {
        return StripHit::WindowButton(*kind);
    }
    for (i, tab) in layout.tabs.iter().enumerate() {
        if tab.close.is_some_and(|c| c.contains(x, y)) {
            return StripHit::Close(i);
        }
        if tab.rect.contains(x, y) {
            return StripHit::Tab(i);
        }
    }
    if layout.plus.contains(x, y) {
        return StripHit::Plus;
    }
    if layout.search.contains(x, y) {
        return StripHit::SearchTabs;
    }
    if layout.awake.contains(x, y) {
        return StripHit::KeepAwake;
    }
    if layout.count.contains(x, y) {
        return StripHit::NeedsYou;
    }
    StripHit::Empty
}

/// Where a dragged tab whose centre is at `x` would be inserted (0..=n).
pub fn drop_index(layout: &StripLayout, x: f32) -> usize {
    layout.tabs.iter().filter(|t| t.rect.centre().0 < x).count().clamp(layout.visible.start, layout.visible.end)
}

/// Insertion marker at the same slot used on release. Skip folded tabs.
pub fn drop_marker(layout: &StripLayout, index: usize) -> Option<f32> {
    let mut end = None;
    for (i, tab) in layout.tabs.iter().enumerate().filter(|(_, tab)| tab.rect.w > 0.0) {
        if i >= index { return Some(tab.rect.x); }
        end = Some(tab.rect.right());
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use Platform::*;

    #[test]
    fn dock_marker_matches_the_slot_even_at_the_end_of_a_scrolled_strip() {
        for n in [3, 36] {
            let l = layout_strip(800.0, n, n - 1, None, MacOs, Default::default());
            for i in l.visible.clone() {
                let tab = l.tabs[i].rect;
                assert_eq!(drop_marker(&l, drop_index(&l, tab.x + 1.0)), Some(tab.x));
            }
            assert_eq!(drop_marker(&l, drop_index(&l, 900.0)), Some(l.tabs[n - 1].rect.right()));
        }
    }

    #[test]
    fn folded_tabs_take_no_room_and_cannot_be_hit() {
        let all = layout_strip(1360.0, 5, 0, None, MacOs, StripExtras::default());
        let extras = StripExtras { waiting: 0, hidden: 0b00110, ..Default::default() };
        let l = layout_strip(700.0, 5, 0, None, MacOs, extras);
        let three = layout_strip(700.0, 3, 0, None, MacOs, StripExtras::default());
        assert_eq!(l.tabs.len(), 5, "still one slot a tab");
        // The three that show are laid out as three tabs would be.
        let shown: Vec<Rect> = [0, 3, 4].iter().map(|&i| l.tabs[i].rect).collect();
        assert_eq!(shown, three.tabs.iter().map(|t| t.rect).collect::<Vec<_>>());
        assert_eq!(l.plus, three.plus);
        for i in [1, 2] {
            let slot = &l.tabs[i];
            assert_eq!((slot.rect.w, slot.rect.x), (0.0, l.tabs[0].rect.right()), "tucked behind the lead");
            assert!(slot.icon.is_none() && slot.title.is_none() && slot.close.is_none());
        }
        let (x, y) = l.tabs[0].rect.centre();
        for px in 0..700 {
            assert!(!matches!(hit_test(&l, px as f32, y), StripHit::Tab(1 | 2) | StripHit::Close(1 | 2)));
        }
        assert_eq!(hit_test(&l, x, y), StripHit::Tab(0));
        // One separator, between the two quiet tabs that show.
        assert_eq!(l.separators.len(), 1);
        assert_eq!(l.separators[0].x, l.tabs[4].rect.x);
        assert_eq!(all.tabs[1].rect.w, all.tabs[0].rect.w, "nothing hidden, nothing changed");
    }

    #[test]
    fn a_leads_chip_goes_in_front_of_its_tab_in_room_kept_for_it() {
        use Dot::*;
        assert_eq!(chip_label(&[Done, Waiting, Working]), "1 of 3");
        assert_eq!(chip_label(&[Done, Failed, Waiting]), "2 of 3", "a failure needs the user too");
        assert_eq!(chip_label(&[Working, Idle]), "2");
        let lead = |members: Vec<Dot>, folded| TeamMark::Lead { members, folded, hue: 0 };
        let open = lead(vec![Done, Waiting, Working], false);
        // The chip is as wide as what it says; folded, a dot a member (so
        // many at most) follows.
        let w = |members: Vec<Dot>, folded| chip_width(&lead(members, folded));
        assert_eq!(w(vec![Working; 3], false), pill_width("3").ceil());
        assert_eq!(w(vec![Working; 3], true), (pill_width("3") + DOTS_GAP + 3.0 * DOT_STEP).ceil());
        assert_eq!(w(vec![Working; DOTS_MAX + 4], true), (pill_width("10") + DOTS_GAP + DOTS_MAX as f32 * DOT_STEP).ceil());
        // The layout keeps room in front of tab 1; everything still fits,
        // and no tab's title pays for the chip but by the common share.
        let mut pills = Pills::default();
        pills.push(1, chip_width(&open));
        // Room for four equal tabs and the chip even with wider Linux fonts.
        let plain = layout_strip(1152.0, 4, 0, None, MacOs, StripExtras::default());
        let l = layout_strip(1152.0, 4, 0, None, MacOs, StripExtras { pills, ..Default::default() });
        let room = chip_width(&open) + 2.0 * CHIP_GAP;
        assert_eq!(l.tabs[1].rect.x, l.tabs[0].rect.right() + room);
        assert_eq!(l.tabs[2].rect.x, l.tabs[1].rect.right());
        assert!(l.tabs.iter().all(|t| t.rect.w == l.tabs[0].rect.w) && l.tabs[0].rect.w < plain.tabs[0].rect.w);
        assert!(l.plus.right() <= plain.awake.x, "still clear of the extras");
        let chip = chip_rect(&l.tabs[1], &open).expect("a lead has one");
        assert_eq!((chip.x, chip.right()), (l.tabs[0].rect.right() + CHIP_GAP, l.tabs[1].rect.x - CHIP_GAP));
        assert_eq!(l.tabs[1].title, plain.tabs[1].title.map(|t| Rect { x: l.tabs[1].title.unwrap().x, w: l.tabs[1].title.unwrap().w, ..t }), "the whole title area is the title's");
        // Nothing for other tabs, nor for one folded away.
        assert!(chip_rect(&l.tabs[1], &TeamMark::Member).is_none() && chip_rect(&l.tabs[1], &TeamMark::None).is_none());
        let hidden = layout_strip(900.0, 4, 0, None, MacOs, StripExtras { hidden: 0b10, ..Default::default() });
        assert!(chip_rect(&hidden.tabs[1], &open).is_none());
    }

    #[test]
    fn the_tab_you_are_in_keeps_room_for_its_name_when_the_strip_is_crowded() {
        for platform in [MacOs, Linux] {
            for n in [15, 25] {
                for active in [0, n / 2, n - 1] {
                    let l = layout_strip(1280.0, n, active, None, platform, waiting(3));
                    let here = &l.tabs[active];
                    let title = here.title.unwrap_or_else(|| panic!("n={n} active={active}: no title"));
                    assert!(title.w >= M::ACTIVE_TITLE_CHARS as f32 * M::TITLE_CHAR_W, "n={n} active={active}: {}", title.w);
                    assert!(here.close.is_some(), "n={n}: the tab you are in keeps its ×");
                    // The others share what is left, alike, and none so
                    // narrow its glyph no longer fits.
                    let others: Vec<f32> = (0..n).filter(|&i| i != active).map(|i| l.tabs[i].rect.w).collect();
                    assert!(others.iter().all(|&w| w == others[0] && w >= M::MIN_TAB_W), "n={n}: {others:?}");
                    assert!(l.tabs.iter().filter(|t| t.icon.is_some()).all(|t| t.icon.unwrap().w <= t.rect.w));
                    for pair in l.tabs.windows(2) {
                        assert_eq!(pair[0].rect.right(), pair[1].rect.x, "n={n}: edge to edge");
                    }
                    assert!(l.plus.right() <= l.awake.x, "n={n} {platform:?}: clear of the extras");
                }
            }
        }
        // Roomy: every tab alike, as before.
        let l = layout_strip(1280.0, 5, 2, None, MacOs, waiting(0));
        assert!(l.tabs.iter().all(|t| t.rect.w == l.tabs[0].rect.w));
    }

    #[test]
    fn search_is_always_available_between_new_tab_and_keep_awake() {
        for platform in [MacOs, Linux] {
            for width in [320.0, 700.0, 1280.0] {
                for (n, active, hidden) in [(1, 0, 0), (3, 1, 0), (25, 0, !1), (38, 37, 0), (150, 149, 0)] {
                    let l = layout_strip(width, n, active, None, platform, StripExtras { hidden, ..waiting(2) });
                    let button = l.search;
                    assert!(l.plus.right() + M::PLUS_GAP <= button.x);
                    assert_eq!(button.right() + M::PLUS_GAP, l.awake.x);
                    let (x, y) = button.centre();
                    assert_eq!(hit_test(&l, x, y), StripHit::SearchTabs);
                    assert_eq!(crate::chrome::tip::anchor(&l, StripHit::SearchTabs), Some(button));
                    if width == 1280.0 {
                        assert!(l.tabs[active].title.is_some());
                    }
                }
            }
        }
    }

    #[test]
    fn overflow_at_the_end_fills_the_strip_and_limits_dragging_to_visible_tabs() {
        use crate::chrome::drag::reorder_index;
        for platform in [MacOs, Linux] {
            let start = layout_strip(1280.0, 38, 0, None, platform, waiting(0));
            let end = layout_strip(1280.0, 38, 37, None, platform, waiting(0));
            let first = end.tabs.iter().position(|slot| slot.rect.w > 0.0).unwrap();
            let last = start.tabs.iter().rposition(|slot| slot.rect.w > 0.0).unwrap();
            assert_eq!(first, 38 - (last + 1));
            let next = layout_strip_from(1280.0, 38, first + 2, None, platform, waiting(0), first);
            assert_eq!(next.visible, end.visible, "clicking a neighbour keeps the range stable");
            assert_eq!(reorder_index(&end, 37, -200.0), first);
            assert_eq!(reorder_index(&start, 0, 1280.0), last);
            assert_eq!(drop_index(&end, 0.0), first);
            assert_eq!(drop_index(&start, 1280.0), last + 1);
        }
    }

    #[test]
    fn overflowing_tabs_keep_their_icons_and_the_selected_tab_in_view() {
        for platform in [MacOs, Linux] {
            for width in [320.0, 700.0, 1280.0] {
                for active in [0, 47, 119, 149] {
                    let l = layout_strip(width, 150, active, None, platform, waiting(2));
                    let here = &l.tabs[active];
                    assert!(here.rect.w >= M::MIN_TAB_W);
                    assert!(l.tabs.iter().any(|t| t.rect.w == 0.0));
                    for (i, tab) in l.tabs.iter().enumerate() {
                        if tab.rect.w == 0.0 {
                            assert!(tab.icon.is_none() && tab.close.is_none() && tab.title.is_none());
                        } else {
                            assert!(tab.rect.w >= M::MIN_TAB_W);
                            let (x, y) = tab.rect.centre();
                            assert_eq!(hit_test(&l, x, y), StripHit::Tab(i));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_tab_you_are_in_is_widened_only_if_its_title_then_shows() {
        // However many tabs: wider than the rest only with room for a title
        // (below the title threshold it could show just its ×).
        let mut squeezed = 0;
        for width in (1200..1300).step_by(3) {
            for n in 30..46 {
                let l = layout_strip(width as f32, n, 3, None, MacOs, waiting(0));
                let (here, other) = (l.tabs[3].rect.w, l.tabs[0].rect.w);
                assert!(here == other || here >= M::HIDE_TITLE_BELOW, "width {width} n={n}: {here} {other}");
                if here == other && here < M::HIDE_TITLE_BELOW {
                    squeezed += 1;
                    assert!(l.tabs[3].icon.is_some() || l.tabs[3].close.is_some());
                }
            }
        }
        assert!(squeezed > 0, "the band was reached");
    }

    #[test]
    fn a_wider_tab_you_are_in_keeps_teams_and_hit_rects_true() {
        use Dot::*;
        // 18 tabs: tabs 3-7 a team led by 3, the tab you are in (5) one
        // of its members; tabs 10-13 a folded team led by 10.
        let open = TeamMark::Lead { members: vec![Done, Waiting, Working, Idle], folded: false, hue: 0 };
        let folded = TeamMark::Lead { members: vec![Working, Working, Done], folded: true, hue: 1 };
        let mut pills = Pills::default();
        pills.push(3, chip_width(&open));
        pills.push(10, chip_width(&folded));
        let extras = StripExtras { waiting: 2, hidden: 0b111 << 11, pills, ..Default::default() };
        let active = 5;
        let l = layout_strip(1280.0, 18, active, None, MacOs, extras);
        assert!(l.tabs[active].rect.w > l.tabs[0].rect.w, "the tab you are in is the wide one");
        // Room kept for each chip, in front of its lead, clear of the tab before.
        for (lead, mark) in [(3, &open), (10, &folded)] {
            let chip = chip_rect(&l.tabs[lead], mark).expect("a chip");
            assert_eq!(chip.x, l.tabs[lead - 1].rect.right() + CHIP_GAP);
        }
        assert!(l.tabs[11..=13].iter().all(|t| t.rect.w == 0.0), "folded away");
        // Every point of the strip's tab row hits the tab drawn there and
        // no other; folded tabs are never hit.
        let (_, y) = l.tabs[0].rect.centre();
        let mut x = 0.0;
        while x < 1280.0 {
            let drawn = l.tabs.iter().position(|t| t.rect.w > 0.0 && t.rect.contains(x, y));
            match hit_test(&l, x, y) {
                StripHit::Tab(i) | StripHit::Close(i) => assert_eq!(Some(i), drawn, "x={x}"),
                _ => assert_eq!(drawn, None, "x={x}"),
            }
            x += 0.5;
        }
        // Dropping in a tab: past each shown tab's centre, one place on.
        let shown: Vec<usize> = (0..18).filter(|&i| l.tabs[i].rect.w > 0.0).collect();
        for &i in &shown {
            let c = l.tabs[i].rect.centre().0;
            assert_eq!(drop_index(&l, c + 0.5), drop_index(&l, c - 0.5) + 1, "tab {i}");
        }
        // Reordering by the wide tab's centre lands it where it is.
        let here = l.tabs[active].rect;
        assert_eq!(crate::chrome::drag::reorder_index(&l, active, here.x), active);
    }

    #[test]
    fn linux_window_buttons_share_the_strips_centre_line() {
        let l = layout_strip(900.0, 3, 0, None, Linux, Default::default());
        let centre = |r: &Rect| r.y + r.h / 2.0;
        for (_, button) in &l.window_buttons {
            assert_eq!(centre(button), centre(&l.plus));
            assert_eq!(centre(button), centre(&l.awake));
        }
    }
    type M = StripMetrics;

    #[test]
    fn roomy_strip_uses_max_width() {
        let l = layout_strip(1360.0, 4, 0, None, MacOs, StripExtras::default());
        assert!(l.tabs.iter().all(|t| t.rect.w == M::TAB_MAX_W));
    }

    #[test]
    fn mac_tabs_start_after_traffic_lights() {
        let l = layout_strip(1360.0, 2, 0, None, MacOs, StripExtras::default());
        assert_eq!(l.tabs[0].rect.x, 90.0);
        assert!(l.window_buttons.is_empty());
    }

    #[test]
    fn fullscreen_mac_reclaims_the_button_space_for_layout_and_hit_testing() {
        let extras = StripExtras { fullscreen: true, ..Default::default() };
        let l = layout_strip(1360.0, 2, 0, None, MacOs, extras.clone());
        assert_eq!(l.tabs[0].rect.x, M::PAD_R);
        assert!(l.window_buttons.is_empty());
        let y = l.tabs[0].rect.centre().1;
        assert_eq!(hit_test(&l, 20.0, y), StripHit::Tab(0));
        assert_eq!(hit_test(&l, 4.0, y), StripHit::Empty);
        assert_eq!(drop_index(&l, 20.0), 0);
        let crowded = |e| layout_strip(960.0, 40, 0, None, MacOs, e).visible.len();
        assert!(crowded(extras.clone()) > crowded(StripExtras::default()));
        assert_eq!(layout_strip(960.0, 1, 0, None, Linux, extras).window_buttons.len(), 3);
    }

    #[test]
    fn linux_tabs_start_at_ten_and_buttons_sit_right() {
        let l = layout_strip(1360.0, 2, 0, None, Linux, StripExtras::default());
        assert_eq!(l.tabs[0].rect.x, 10.0);
        let kinds: Vec<_> = l.window_buttons.iter().map(|(k, _)| *k).collect();
        assert_eq!(kinds, [WindowButton::Minimise, WindowButton::Maximise, WindowButton::Close]);
        assert_eq!(l.window_buttons[2].1.right(), 1360.0 - M::PAD_R);
    }

    #[test]
    fn tabs_are_bottom_aligned() {
        let l = layout_strip(1360.0, 3, 0, None, MacOs, StripExtras::default());
        assert!(l.tabs.iter().all(|t| t.rect.y == M::HEIGHT - M::TAB_H && t.rect.h == M::TAB_H));
    }

    #[test]
    fn plus_follows_last_tab() {
        let l = layout_strip(1360.0, 3, 0, None, MacOs, StripExtras::default());
        let last = l.tabs.last().unwrap();
        assert_eq!(l.plus.x, last.rect.right() + M::PLUS_GAP);
        assert_eq!(l.plus.y + l.plus.h, M::HEIGHT - 4.0);
    }

    #[test]
    fn many_tabs_shrink_and_never_overlap_controls() {
        for platform in [MacOs, Linux] {
            for n in 1..=40 {
                let l = layout_strip(700.0, n, 0, None, platform, StripExtras::default());
                for pair in l.tabs.windows(2) {
                    assert!(pair[0].rect.right() <= pair[1].rect.x + 0.001, "n={n}");
                }
                assert!(l.tabs.last().unwrap().rect.right() <= l.plus.x, "n={n}");
                let limit = l.window_buttons.first().map_or(700.0 - M::PAD_R, |(_, r)| r.x);
                assert!(l.plus.right() <= limit, "n={n} {platform:?}");
                if platform == MacOs {
                    assert!(l.tabs[0].rect.x >= 90.0);
                }
            }
        }
    }

    #[test]
    fn fifteen_tabs_keep_their_two_digit_labels_next_to_the_wider_active_tab() {
        for platform in [MacOs, Linux] {
            for active in [0, 7, 14] {
                let layout = layout_strip(1280.0, 15, active, None, platform, waiting(2));
                for (index, slot) in layout.tabs.iter().enumerate() {
                    let min = if index == active { M::ACTIVE_TITLE_CHARS as f32 * M::TITLE_CHAR_W } else { 16.0 };
                    assert!(slot.title.is_some_and(|title| title.w >= min), "{platform:?}, tab {index}: {slot:?}");
                }
            }
        }
    }

    #[test]
    fn narrow_tabs_drop_title_then_close() {
        let slot = |w: f32, active| tab_slot(Rect { x: 90.0, y: M::HEIGHT - M::TAB_H, w, h: M::TAB_H }, active);
        let t = slot(50.0, false);
        assert!(t.title.is_none() && t.close.is_none() && t.icon.is_some());
        assert!(slot(50.0, true).close.is_some(), "active keeps its ×");
        let numbered = slot(M::HIDE_TITLE_BELOW, false);
        assert_eq!(numbered.title.unwrap().w, 16.0);
        let t = slot(80.0, false);
        assert!(t.title.is_some() && t.close.is_none());
        for active in [false, true] {
            assert!(slot(100.0, active).title.is_some() && slot(100.0, active).close.is_some());
        }
    }

    #[test]
    fn separators_skip_active_and_hovered() {
        assert_eq!(layout_strip(1360.0, 4, 1, Some(3), MacOs, StripExtras::default()).separators.len(), 0);
        let l = layout_strip(1360.0, 4, 0, None, MacOs, StripExtras::default());
        assert_eq!(l.separators.len(), 2);
        let (_, cy) = l.tabs[0].rect.centre();
        assert!(l.separators.iter().all(|s| s.w == 1.0 && s.h == M::SEPARATOR_H && s.centre().1 == cy));
    }

    #[test]
    fn hit_test_matches_drawn_tabs() {
        for platform in [MacOs, Linux] {
            let l = layout_strip(1360.0, 4, 1, None, platform, StripExtras::default());
            for (i, t) in l.tabs.iter().enumerate() {
                let (x, y) = t.rect.centre();
                assert_eq!(hit_test(&l, x, y), StripHit::Tab(i));
                let (x, y) = t.close.unwrap().centre();
                assert_eq!(hit_test(&l, x, y), StripHit::Close(i));
            }
            let (x, y) = l.plus.centre();
            assert_eq!(hit_test(&l, x, y), StripHit::Plus);
            assert_eq!(hit_test(&l, l.plus.right() + 20.0, 20.0), StripHit::Empty);
            assert_eq!(hit_test(&l, 400.0, M::HEIGHT + 1.0), StripHit::Outside);
            for (kind, r) in &l.window_buttons {
                let (x, y) = r.centre();
                assert_eq!(hit_test(&l, x, y), StripHit::WindowButton(*kind));
            }
        }
    }

    #[test]
    fn drop_index_by_centre() {
        let l = layout_strip(1360.0, 4, 0, None, MacOs, StripExtras::default());
        let c = |i: usize| l.tabs[i].rect.centre().0;
        assert_eq!(drop_index(&l, c(0) - 1.0), 0);
        assert_eq!(drop_index(&l, (c(1) + c(2)) / 2.0), 2);
        assert_eq!(drop_index(&l, 5000.0), 4);
    }

    fn waiting(n: usize) -> StripExtras {
        StripExtras { waiting: n, ..Default::default() }
    }

    #[test]
    fn pill_stays_put_and_has_no_drag_gap() {
        for platform in [MacOs, Linux] {
            for width in [320.0, 700.0, 1280.0] {
                let base = layout_strip(width, 12, 3, None, platform, waiting(0));
                for n in [0, 2, 10, 99, 100, usize::MAX] {
                    let l = layout_strip(width, 12, 3, None, platform, waiting(n));
                    let count = l.count;
                    assert_eq!((l.awake, l.count, l.plus), (base.awake, base.count, base.plus));
                    assert_eq!(l.awake.right(), count.x);
                    assert!(l.awake.w >= 32.0 && count.w >= 32.0);
                    let mut x = l.awake.x;
                    while x < count.right() {
                        let hit = if x < count.x { StripHit::KeepAwake } else { StripHit::NeedsYou };
                        assert_eq!(hit_test(&l, x, count.centre().1), hit);
                        x += 0.5;
                    }
                }
            }
        }
    }

    #[test]
    fn pill_count_stays_readable_when_the_total_is_large() {
        assert_eq!(count_label(0), "0");
        assert_eq!(count_label(99), "99");
        assert_eq!(count_label(100), "99+");
        assert_eq!(count_label(usize::MAX), "99+");
    }

    #[test]
    fn extras_sit_at_the_right_end() {
        let l = layout_strip(1360.0, 2, 0, None, MacOs, waiting(2));
        let count = l.count;
        assert_eq!(count.right(), 1360.0 - M::PAD_R);
        assert_eq!(l.awake.right(), count.x);
        assert_eq!(l.awake.w, M::AWAKE_W);
        let l = layout_strip(1360.0, 2, 0, None, Linux, waiting(2));
        let first = l.window_buttons[0].1;
        assert!(l.count.right() <= first.x && l.awake.right() <= l.count.x);
    }

    #[test]
    fn many_tabs_never_overlap_extras() {
        for platform in [MacOs, Linux] {
            for w in [0, 3] {
                let l = layout_strip(500.0, 30, 0, None, platform, waiting(w));
                assert!(l.tabs.last().unwrap().rect.right() <= l.awake.x, "{platform:?}");
                assert!(l.plus.right() <= l.awake.x, "{platform:?}");
            }
        }
    }

    #[test]
    fn hit_test_finds_extras() {
        for platform in [MacOs, Linux] {
            let l = layout_strip(1360.0, 2, 0, None, platform, waiting(2));
            let (x, y) = l.awake.centre();
            assert_eq!(hit_test(&l, x, y), StripHit::KeepAwake);
            let (x, y) = l.count.centre();
            assert_eq!(hit_test(&l, x, y), StripHit::NeedsYou);
        }
    }
}
