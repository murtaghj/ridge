//! The full-width Needs You panel under the tab strip. Pure: the window draws it and feeds it input.

use std::time::{Duration, Instant};

use winit::dpi::LogicalSize;

use super::strip::{Rect, StripMetrics};
use crate::agent::board::{self, AgentRow};
use crate::agent::answers::{Response, Submission};
use crate::agent::hooks::Answer;
use crate::agent::usage::PlanView;
use crate::agent::status::{AnswerPolicy, Status};
use crate::pane::PaneId;

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // short-lived per-frame list; boxing would touch every consumer
pub enum ListItem {
    Nav(super::inbox::Nav),
    Entry(super::inbox::Card),
    Header(&'static str),
    /// A team's rows follow.
    Team(TeamHead),
    Row(AgentRow),
    /// The plan's limits, in a line at the end.
    Plan(PlanView),
}

/// What heads a team's rows: what the strip shows for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamHead {
    /// Its lead's title.
    pub name: String,
    /// What its pill says in the strip: `3`, or `1 of 3`.
    pub pill: String,
    /// Someone on it needs the user.
    pub needy: bool,
    /// Its colour.
    pub hue: u8,
}

pub struct ListMetrics;

impl ListMetrics {
    /// Reference width for unmeasured choice previews in pure layout tests.
    const PREVIEW_WIDTH: f32 = 460.0;
    const COLUMN_GAP: f32 = 18.0;
    const MIN_COLUMN: f32 = 480.0;
    pub const ASK_PX: f32 = 16.0;
    pub const DETAIL_PX: f32 = 13.5;
    pub const OPTION_PX: f32 = 14.5;
    pub const ANSWER_BTN_W: f32 = 72.0;
    pub const HOUR_BTN_W: f32 = 100.0;
    pub const ANSWER_BTN_H: f32 = 36.0;
    pub const ANSWER_GAP: f32 = 8.0;
    /// A question's choices: each one's button and the step to the next.
    pub const CHOICE_H: f32 = 34.0;
    pub const CHOICE_STEP: f32 = 41.0;
    /// A long option wraps: at most this many lines (the last ends in `…`
    /// when there was more), each further line adding this to its button.
    pub const CHOICE_MAX_LINES: usize = 4;
    pub const CHOICE_LINE_H: f32 = 20.0;
    /// Where an option's text starts inside its button, and its room on
    /// the right: what the drawing leaves.
    pub const CHOICE_TEXT_X: f32 = 10.0;
    pub const CHOICE_TEXT_RIGHT: f32 = 8.0;
    /// A fixed shortcut column keeps every line of a choice aligned.
    pub const CHOICE_KEY: f32 = 19.0;
    pub const CHOICE_INDENT: f32 = Self::CHOICE_KEY + 9.0;

    /// Keep the shortcut column and full type size on narrow cards by
    /// taking space from both outer margins. Measurement and hit boxes
    /// use the same left inset and button width.
    pub(super) fn choice_bounds(card_width: f32) -> (f32, f32) {
        let (left, right) = if card_width < 360.0 { (16.0, 16.0) } else { (Self::TEXT_X, Self::TEXT_RIGHT) };
        (left, (card_width - left - right).max(0.0))
    }

    /// An average narrow glyph of the list's text, as a share of its size.
    pub const CELL_EM: f32 = 0.55;
    /// A wrapped ask: characters to a line, the step between lines, and
    /// how many lines a question (or anything else) may take.
    pub const ASK_CHARS: usize = 60;
    pub const ASK_LINE_H: f32 = 22.0;
    pub const ASK_LINES_QUESTION: usize = 6;
    pub const ASK_LINES: usize = 2;
    pub const ALWAYS_BTN_W: f32 = 116.0;
    /// The plan section: the gap and divider above it, a row, a meter.
    pub const PLAN_TOP: f32 = 18.0;
    pub const PLAN_ROW_H: f32 = 28.0;
    pub const METER_X: f32 = 100.0;
    pub const METER_W: f32 = 140.0;
    pub const METER_H: f32 = 6.0;
    /// An agent's card: where its dot and its text go, and its margins.
    pub const DOT_X: f32 = 19.0;
    pub const TEXT_X: f32 = 34.0;
    pub const TEXT_RIGHT: f32 = 22.0;
    pub const CARD_TOP: f32 = 18.0;
    pub const CARD_BOTTOM: f32 = 20.0;
    pub const CARD_RADIUS: f32 = 13.0;
    /// Between one card and the next, and above a heading that follows one.
    pub const CARD_GAP: f32 = 12.0;
    pub const SECTION_GAP: f32 = 12.0;
    /// A card's first line, and the line under it saying who and where.
    pub const TITLE_H: f32 = 24.0;
    pub const BYLINE_H: f32 = 22.0;
    /// Above the ask; above the buttons.
    pub const ASK_GAP: f32 = 18.0;
    pub const ACTIONS_GAP: f32 = 20.0;
    /// The box saying what a permission is for: the gap above it, its
    /// padding, a line, and how many lines of the command it may take.
    pub const BOX_GAP: f32 = 12.0;
    pub const BOX_PAD: f32 = 14.0;
    pub const BOX_LINE_H: f32 = 21.0;
    pub const BOX_CHARS: usize = 50;
    /// The bar saying how full an agent's context is.
    pub const CTX_W: f32 = 56.0;
    pub const CTX_H: f32 = 5.0;
    /// A card with one line: working, or finished.
    pub const COMPACT_H: f32 = 52.0;
    /// A team's cards stand in this far, right of its rail.
    pub const TEAM_INDENT: f32 = 12.0;
    pub const RAIL_W: f32 = 3.0;
    pub const PAD: f32 = 12.0;
    pub const RADIUS: f32 = 14.0;
    pub const HEADER_H: f32 = 34.0;
    /// The `+N more` line, and the empty list's one line.
    pub const LINE_H: f32 = 24.0;
    /// Below the strip, and above the window's bottom edge.
    pub const GAP_TOP: f32 = 0.0;
    pub const GAP_BOTTOM: f32 = 0.0;
}

pub const EMPTY_TEXT: &str = "Nothing needs you";

/// Agents the user is waited on by (longest wait first) under NEEDS YOU,
/// those whose turns ended under IDLE, then the working ones under
/// WORKING. Idle agents and plain shells aren't listed.
pub fn list_items(rows: &[AgentRow]) -> Vec<ListItem> {
    use crate::agent::status::Mark;
    // Teams keep their rows together under their lead's name: those with
    // someone waiting first of all, the rest after the others who wait.
    let mut leads: Vec<PaneId> = Vec::new();
    for lead in rows.iter().filter_map(|r| r.team.as_ref()).map(|t| t.lead) {
        if !leads.contains(&lead) {
            leads.push(lead);
        }
    }
    let (mut needy, mut calm) = (Vec::new(), Vec::new());
    for lead in leads {
        let of: Vec<AgentRow> = rows.iter().filter(|r| r.team.as_ref().is_some_and(|t| t.lead == lead)).cloned().collect();
        let waiting = board::waiting(&of);
        let working: Vec<&AgentRow> = of.iter().filter(|r| r.status == Status::Working).collect();
        let Some(team) = waiting.first().or(working.first()).and_then(|r| r.team.clone()) else { continue };
        // As the strip's pill counts: members who ask or failed.
        let needs = waiting.iter().filter(|r| r.pane != lead && r.mark != Mark::Done).count();
        let pill = if needs > 0 { format!("{needs} of {}", team.size) } else { team.size.to_string() };
        let into = if waiting.is_empty() { &mut calm } else { &mut needy };
        into.push(ListItem::Team(TeamHead { name: team.name, pill, needy: !waiting.is_empty(), hue: team.hue }));
        into.extend(waiting.into_iter().chain(working).cloned().map(ListItem::Row));
    }
    let alone: Vec<AgentRow> = rows.iter().filter(|r| r.team.is_none()).cloned().collect();
    let rows = &alone[..];
    let mut items = needy;
    let (finished, waiting): (Vec<&AgentRow>, Vec<&AgentRow>) = board::waiting(rows).into_iter().partition(|r| r.mark == Mark::Done);
    let working: Vec<&AgentRow> = rows.iter().filter(|r| r.status == Status::Working).collect();
    let section = |name: &'static str, rows: Vec<&AgentRow>, items: &mut Vec<ListItem>| {
        if !rows.is_empty() {
            items.push(ListItem::Header(name));
            items.extend(rows.into_iter().cloned().map(ListItem::Row));
        }
    };
    section("NEEDS YOU", waiting, &mut items);
    section("IDLE", finished, &mut items);
    items.extend(calm);
    section("WORKING", working, &mut items);
    items
}

/// `items` with the plan's usage as a last line, when it is known.
pub fn with_plan(items: Vec<ListItem>, plan: Option<PlanView>) -> Vec<ListItem> {
    let mut items = items;
    items.extend(plan.map(ListItem::Plan));
    items
}

/// How long something has waited: `now`, `6m`, `1h 4m`.
pub fn format_waited(d: Duration) -> String {
    let mins = d.as_secs() / 60;
    match (mins / 60, mins % 60) {
        (0, 0) => "now".to_string(),
        (0, m) => format!("{m}m"),
        (h, m) => format!("{h}h {m}m"),
    }
}

// A double-click or two separate key presses can straddle a reply and
// the next offer. Count from presentation, never from arrival in a queue.
pub const ANSWER_SETTLE: Duration = Duration::from_millis(500);

#[derive(PartialEq)]
struct Target {
    pane: PaneId,
    request: crate::agent::status::RequestId,
    rect: Rect,
    review: bool,
    selected: bool,
    can_approve: bool,
}

/// What was actually displayed, shared across windows for this run only.
/// The request identity distinguishes even identical consecutive prompts.
#[derive(Clone, Default)]
pub struct LastLook(std::collections::HashMap<PaneId, Seen>, pub(super) std::collections::HashMap<(bool, u64), u64>);

#[derive(Clone, PartialEq, Eq)]
struct Seen {
    status: Status,
    mark: crate::agent::status::Mark,
    since: Option<Instant>,
    request: Option<crate::agent::status::RequestId>,
    description: u64,
}

impl Seen {
    fn of(row: &AgentRow) -> Self {
        use std::hash::{Hash, Hasher};
        let mut text = std::collections::hash_map::DefaultHasher::new();
        (row.ask.as_deref(), row.detail.as_deref()).hash(&mut text);
        Self { status: row.status, mark: row.mark, since: row.waiting_since, request: row.request, description: text.finish() }
    }
}

impl LastLook {
    pub(super) fn knows(&self, row: &AgentRow) -> bool {
        self.0.get(&row.pane).is_some_and(|s| *s == Seen::of(row))
    }

    /// Drop closed panes and invalidate a previous turn even if this agent
    /// is working again by the time the list reopens.
    pub fn retain_current(&mut self, rows: &[AgentRow]) {
        self.1.retain(|(record,id), _| *record || rows.iter().any(|r| r.source.update.as_ref().is_some_and(|u| u.id == *id)));
        if self.0.is_empty() { return; }
        self.0.retain(|pane, stamp| rows.iter().find(|r| r.pane == *pane).is_some_and(|r| *stamp == Seen::of(r)));
    }

    pub fn record(&mut self, menu: &NeedsYouMenu, layout: &DropdownLayout) {
        if menu.review.is_some()
            || menu.editor.is_some()
            || menu.related.is_some()
            || menu.view == super::inbox::View::Memory
            || menu.search.active()
        {
            return;
        }
        for (i, rect) in layout.items.iter().enumerate() {
            if let ListItem::Entry(card) = &menu.items[layout.first + i]
                && layout.shows(Rect { h: rect.h.min(105.0), ..*rect }) {
                let (key, version) = card.stamp();
                self.1.insert(key, version);
            }
            let ListItem::Row(row) = &menu.items[layout.first + i] else { continue };
            // A sliver at the edge is not a visit. For oversized cards
            // count the title and opening lines, which can fit together.
            let visible = if rect.h > layout.viewport.h {
                Rect { h: rect.h.min(110.0), ..*rect }
            } else { *rect };
            if layout.shows(visible) {
                self.0.insert(row.pane, Seen::of(row));
            }
        }
    }
}

// Compare before cloning history, ranking results or shaping card text.
#[derive(PartialEq)]
struct Sources {
    revision: u64,
    history: u64,
    unsaved: bool,
    overflow: bool,
    error: Option<&'static str>,
    view: super::inbox::View,
    search: super::inbox::search::Search,
    related: Option<super::inbox::related::Panel>,
    project: Option<crate::agent::memory::Project>,
    manage: bool,
    changes: bool,
    age: Instant,
    active: Option<PaneId>,
}

pub struct NeedsYouMenu {
    sources: Option<(Sources, Vec<AgentRow>, Option<PlanView>)>,
    pub search: super::inbox::search::Search,
    pub related: Option<super::inbox::related::Panel>,
    pub view: super::inbox::View,
    pub project: Option<crate::agent::memory::Project>,
    pub manage_saved: bool,
    pub age_wake: Instant,
    pub editor: Option<super::inbox::Editor>,
    pub last_look: LastLook,
    pub changes_only: bool,
    pub change_count: usize,
    pub items: Vec<ListItem>,
    /// Whether the current cards have reached the screen.
    presented: bool,
    frame_drawn: Option<Instant>,
    visible_since: Vec<(Target, Instant)>,
    settle_wake: Option<Instant>,
    opened_at: Option<Instant>,
    pub review: Option<super::choice_review::Review>,
    /// An index into `items`, always a row.
    pub selected: Option<usize>,
    /// The answer being typed to a pane's question.
    typing: Option<(PaneId, String)>,
    editor_hidden: bool,
    /// How far down the list is scrolled, in points.
    pub offset: f32,
}

/// A typed answer is no longer than this.
pub const TYPED_MAX: usize = 300;

impl NeedsYouMenu {
    /// Opens with the first row selected.
    pub fn new(items: Vec<ListItem>) -> NeedsYouMenu {
        let change_count = items.iter().filter(|i| matches!(i, ListItem::Row(_))).count();
        let mut menu = NeedsYouMenu { sources: None, search: Default::default(), related: None, manage_saved: false, project: None, age_wake: Instant::now() + Duration::from_secs(30), view: Default::default(), editor: None, last_look: LastLook::default(), changes_only: false, change_count, items, selected: None, typing: None, editor_hidden: false, offset: 0.0, presented: false, frame_drawn: None, review: None, visible_since: Vec::new(), settle_wake: None, opened_at: None };
        menu.selected = menu.rows().first().copied();
        menu
    }

    pub(crate) fn invalidate_sources(&mut self) {
        self.sources = None;
    }

    pub(crate) fn sources_changed(&mut self, rows: &[AgentRow], plan: &Option<PlanView>,
        inbox: &crate::agent::inbox::Inbox, history: u64, active: Option<PaneId>) -> bool {
        let inputs = Sources {
            revision: inbox.revision(), history, unsaved: inbox.unsaved,
            overflow: inbox.overflow, error: inbox.memory_error,
            view: self.view, search: self.search.clone(), related: self.related.clone(),
            project: self.project.clone(), manage: self.manage_saved, changes: self.changes_only,
            age: self.age_wake, active,
        };
        if let Some((previous, live, usage)) = &self.sources
            && previous == &inputs && usage == plan && live == rows {
            return false;
        }
        self.sources = Some((inputs, rows.to_vec(), plan.clone()));
        true
    }

    /// Opens in `window`, its first row selected if that is seen.
    pub fn opened(items: Vec<ListItem>, window: LogicalSize<f32>, anchor_right: f32) -> NeedsYouMenu {
        let mut menu = NeedsYouMenu::new(items);
        menu.opened_at = Some(Instant::now());
        menu.clamp_to_view(window, anchor_right);
        menu
    }

    /// Freeze the previous look for this visit. Recording a new frame
    /// must never make a card disappear while the user is reading it.
    pub fn filtered(&mut self, items: Vec<ListItem>) -> Vec<ListItem> {
        if matches!(items.first(), Some(ListItem::Nav(_))) {
            let (visible, count) = super::inbox::filtered(items, self.view, &self.last_look, self.changes_only);
            self.change_count = count;
            return visible;
        }
        let changed = items.iter().filter_map(|item| match item {
            ListItem::Row(row) if !self.last_look.knows(row) => Some(row),
            _ => None,
        });
        if !self.changes_only {
            self.change_count = changed.count();
            return items;
        }
        let rows: Vec<_> = changed.cloned().collect();
        self.change_count = rows.len();
        // The filter applies to sessions. The account totals still cover
        // all sessions, even when no rows have changed.
        let mut visible = list_items(&rows);
        if let Some(ListItem::Plan(plan)) = items.last() { visible.push(ListItem::Plan(plan.clone())); }
        visible
    }

    pub fn show_changes(&mut self, only: bool) {
        if self.changes_only == only { return; }
        self.changes_only = only;
        self.offset = 0.0;
        self.selected = self.rows().first().copied();
        self.invalidate_frame();
        self.visible_since.clear();
        self.settle_wake = None;
    }

    /// Fraction of the pull-down visible during its brief reveal.
    pub fn opening(&self, now: Instant) -> Option<f32> {
        let t = now.saturating_duration_since(self.opened_at?).as_secs_f32() / 0.14;
        (t < 1.0).then(|| 1.0 - (1.0 - t).powi(3))
    }

    pub fn leave_related(&mut self) {
        if let Some(panel) = self.related.take() {
            self.offset = panel.offset;
            self.invalidate_frame();
        }
    }

    pub fn invalidate_frame(&mut self) {
        self.presented = false;
    }

    pub(crate) fn covered(&mut self) {
        self.invalidate_frame();
        self.visible_since.clear();
        self.frame_drawn = None;
        self.settle_wake = None;
    }

    pub fn mark_presented(&mut self, layout: &DropdownLayout, now: Instant) {
        self.frame_presented(layout, now, now);
    }

    pub fn frame_presented(&mut self, layout: &DropdownLayout, drawn: Instant, now: Instant) {
        self.frame_drawn = Some(drawn);
        if self.editor.is_some() {
            self.visible_since.clear();
            self.presented = true;
            return;
        }
        let old = std::mem::take(&mut self.visible_since);
        for (k, rect) in layout.items.iter().enumerate() {
            let ListItem::Row(row) = &self.items[layout.first + k] else { continue };
            let Some(request) = row.request else { continue };
            if let Some(review) = &self.review {
                if review.pane != row.pane { continue; }
            } else if !layout.row_seen(k, row) {
                continue;
            }
            let target = Target {
                pane: row.pane,
                request,
                rect: *rect,
                review: self.review.is_some(),
                selected: self.selected == Some(layout.first + k),
                can_approve: layout.approval_visible(k, row),
            };
            let since = old.iter().find(|(t, _)| t == &target).map_or(now, |(_, t)| *t);
            self.visible_since.push((target, since));
        }
        self.settle_wake = self.visible_since.iter().map(|(_, t)| *t + ANSWER_SETTLE).filter(|due| *due > drawn).min();
        self.presented = true;
    }

    pub fn settle_deadline(&self) -> Option<Instant> {
        self.settle_wake
    }

    pub fn take_settle_wake(&mut self, now: Instant) -> bool {
        self.settle_wake.take_if(|due| *due <= now).is_some()
    }

    pub(super) fn settling(&self, pane: PaneId, now: Instant) -> bool {
        let Some(request) = self.items.iter().find_map(|i| match i {
            ListItem::Row(r) if r.pane == pane => r.request,
            _ => None,
        }) else { return false };
        self.visible_since.iter().find(|(t, _)| t.pane == pane && t.request == request
            && t.review == self.review.is_some() && t.selected == (self.selected_pane() == Some(pane)))
            .is_none_or(|(_, since)| now.saturating_duration_since(*since) < ANSWER_SETTLE)
    }

    pub fn presented(&self) -> bool {
        self.presented
    }

    pub fn submission(&self, pane: PaneId, response: Response) -> Option<Submission> {
        self.submission_at(pane, response, Instant::now())
    }

    pub fn submission_at(&self, pane: PaneId, response: Response, now: Instant) -> Option<Submission> {
        if !self.presented || self.review.is_some() || self.editor.is_some() {
            return None;
        }
        let request = self.items.iter().find_map(|item| match item {
            ListItem::Row(row) if row.pane == pane => row.request,
            _ => None,
        })?;
        let (target, since) = self.visible_since.iter().find(|(t, _)| t.pane == pane && t.request == request)?;
        // The event can arrive after the timer but before the enabled
        // controls reach the screen. Both timestamps must clear the pause.
        if now.min(self.frame_drawn?).saturating_duration_since(*since) < ANSWER_SETTLE { return None; }
        if matches!(response, Response::Button(Answer::Allow | Answer::ForNow | Answer::Always)) && !target.can_approve {
            return None;
        }
        Some(Submission { pane, request, response })
    }

    /// Start typing an answer to `pane`'s question.
    pub fn start_typing(&mut self, pane: PaneId) {
        self.editor_hidden = false;
        if self.typing.as_ref().is_none_or(|(at, _)| *at != pane) {
            self.typing = Some((pane, String::new()));
        }
    }

    pub fn stop_typing(&mut self) {
        self.typing = None;
    }

    /// Whose question is being answered, and what is typed so far.
    pub fn typing(&self) -> Option<(PaneId, &str)> {
        self.typing.as_ref().map(|(pane, text)| (*pane, text.as_str()))
    }

    /// The answer as it would be sent, if there is anything to send.
    pub fn typed(&self) -> Option<(PaneId, String)> {
        if self.editor_hidden { return None; }
        let (pane, text) = self.typing.as_ref()?;
        let text = text.trim();
        (!text.is_empty()).then(|| (*pane, text.to_string()))
    }

    pub fn type_text(&mut self, text: &str) {
        let Some((_, typed)) = self.typing.as_mut() else { return };
        let room = TYPED_MAX.saturating_sub(typed.chars().count());
        typed.extend(text.chars().filter(|c| !c.is_control()).take(room));
    }

    pub fn backspace(&mut self) {
        if let Some((_, typed)) = self.typing.as_mut() {
            typed.pop();
        }
    }

    /// The indexes of the rows among `items`.
    fn rows(&self) -> Vec<usize> {
        (0..self.items.len()).filter(|&i| matches!(self.items[i], ListItem::Row(_) | ListItem::Entry(_))).collect()
    }

    /// Replace the items, keeping the selection on the same pane if it's
    /// still listed.
    pub fn set_items(&mut self, items: Vec<ListItem>) {
        let pane = self.selected_pane();
        let entry = self.selected_entry().map(|c| c.stamp().0);
        self.presented = false;
        // A new question in the same pane voids what was typed to the old one.
        let old = std::mem::replace(&mut self.items, items);
        let same_question = |pane: PaneId, items: &[ListItem]| {
            let find = |items: &[ListItem]| items.iter().find_map(|i| match i {
                ListItem::Row(r) if r.pane == pane => Some((r.request, r.ask.clone(), r.choices.clone())),
                _ => None,
            });
            find(&old) == find(items)
        };
        if self.review.as_ref().is_some_and(|r| !same_question(r.pane, &self.items)) {
            self.review = None;
        }
        if self.typing.as_ref().is_some_and(|(pane, _)| !same_question(*pane, &self.items)) {
            self.typing = None;
        }
        let rows = self.rows();
        let same = rows.iter().copied().find(|&i| match &self.items[i] {
            ListItem::Entry(c) => Some(c.stamp().0) == entry,
            ListItem::Row(r) => entry.is_none() && Some(r.pane)==pane,
            _ => false,
        });
        self.selected = same.or(rows.first().copied());
        // An answer is typed to a question: no question, no typing.
        let asking = |pane: PaneId| self.items.iter().any(|item| matches!(item, ListItem::Row(r) if r.pane == pane && has_choices(r)));
        if self.typing.as_ref().is_some_and(|(pane, _)| !asking(*pane)) {
            self.typing = None;
        }
    }

    /// Move the selection `delta` rows (headers are skipped), stopping at
    /// either end.
    pub fn move_selection(&mut self, delta: i32) {
        let rows = self.rows();
        let Some(at) = self.selected.and_then(|s| rows.iter().position(|&i| i == s)) else {
            self.selected = rows.first().copied();
            return;
        };
        let to = (at as i64 + i64::from(delta)).clamp(0, rows.len() as i64 - 1) as usize;
        self.selected = Some(rows[to]);
    }

    /// The list as it is drawn in `window`, scrolled as it is.
    pub fn layout(&self, window: LogicalSize<f32>, anchor_right: f32) -> DropdownLayout {
        dropdown_layout_at(window, anchor_right, &self.items, self.offset)
    }

    /// Scroll so the selected card shows: whole when it fits, with the
    /// heading it comes under if that fits too, or from its top when it is
    /// taller than the list.
    pub fn reveal(&mut self, window: LogicalSize<f32>, anchor_right: f32) {
        let Some(picked) = self.selected else { return };
        let p = place(window, anchor_right, &self.items);
        let Some(card) = p.rects.get(picked).copied() else { return };
        let lead = p.rects[heading_of(&self.items, picked)];
        let (view_top, view_bottom) = p.view(self.offset);
        let top = if card.y + card.h - lead.y <= p.middle_h() { lead.y } else { card.y };
        // The first two cards can share a top edge. Moving back to the
        // first should also restore its heading when both fit.
        if top < view_top - EDGE && (card.y < view_top - EDGE || top == 0.0) {
            self.offset = p.to_show_top(top);
        } else if card.y + card.h > view_bottom + EDGE {
            self.offset = p.to_show_bottom(card.y + card.h).min(p.to_show_top(card.y));
        }
        self.offset = self.offset.clamp(0.0, p.max_offset());
    }

    /// Left and Right stay within a pair. Up and Down still reach
    /// every card in reading order, including single-column sections.
    pub fn horizontal(&mut self, delta: i32, window: LogicalSize<f32>, anchor_right: f32) {
        let Some(at) = self.selected else { return };
        let Some(next) = at.checked_add_signed(delta.signum() as isize) else { return };
        if !matches!(self.items.get(next), Some(ListItem::Row(_) | ListItem::Entry(_))) { return; }
        let p = place(window, anchor_right, &self.items);
        if let (Some(a), Some(b)) = (p.rects.get(at), p.rects.get(next)) && a.y == b.y {
            self.selected = Some(next);
            self.invalidate_frame();
            self.reveal(window, anchor_right);
        }
    }

    /// Keyboard Up (`delta` < 0) and Down. Through a selected card that runs
    /// past the list's edge that way, a stop at a time: each of its buttons
    /// brought wholly into view in turn, then its end (or its top and the
    /// heading over it). Otherwise on to the next row, scrolled into view;
    /// with nothing selected, on from where the list is to the next title
    /// or line of buttons that way. Down never scrolls up, nor Up down, and
    /// Up with nowhere further to go comes back to the very top.
    pub fn step(&mut self, delta: i32, window: LogicalSize<f32>, anchor_right: f32) {
        self.invalidate_frame();
        let p = place(window, anchor_right, &self.items);
        let from = self.offset;
        let (view_top, view_bottom) = p.view(from);
        // Bring `r` wholly into view going down (its foot at the list's
        // foot, or its top at the top when it is taller), or going up.
        let down_to = |r: Rect| {
            let (top, end) = (p.to_show_top(r.y), p.to_show_bottom(r.y + r.h));
            if top > from + EDGE { end.min(top) } else { end }
        };
        let up_to = |r: Rect| {
            let (top, end) = (p.to_show_top(r.y), p.to_show_bottom(r.y + r.h));
            if end < from - EDGE { top.max(end) } else { top }
        };
        let selected = self.selected.filter(|&at| at < p.rects.len());
        let to = match selected {
            Some(at) => {
                let card = p.rects[at];
                let lines = match &self.items[at] {
                    ListItem::Row(row) => button_lines(card, row),
                    ListItem::Entry(entry) => entry.actions(card).into_iter().map(|(_,r)|r).collect(),
                    _ => Vec::new(),
                };
                if delta > 0 && card.y + card.h > view_bottom + EDGE {
                    // The first line of buttons not wholly in view below, else the card's end.
                    Some(lines.iter().find(|r| r.y + r.h > view_bottom + EDGE).map_or(p.to_show_bottom(card.y + card.h), |r| down_to(*r)))
                } else if delta < 0 && card.y < view_top - EDGE {
                    // The last line of buttons not wholly in view above, else its top and heading.
                    Some(lines.iter().rev().find(|r| r.y < view_top - EDGE).map_or(p.to_show_top(p.rects[heading_of(&self.items, at)].y), |r| up_to(*r)))
                } else {
                    None
                }
            },
            None => {
                // Nothing seen: the next title or line of buttons that way.
                let stops = self.stops(&p);
                let next = if delta > 0 {
                    stops.into_iter().find(|(_, r)| r.y >= view_top - EDGE && r.y + r.h > view_bottom + EDGE).map(|(at, r)| (at, down_to(r)))
                } else {
                    stops.into_iter().rev().find(|(_, r)| r.y < view_top - EDGE).map(|(at, r)| (at, up_to(r)))
                };
                self.selected = next.map(|(at, _)| at);
                Some(next.map_or(if delta < 0 { 0.0 } else { from }, |(_, to)| to))
            },
        };
        match to {
            Some(to) => self.offset = to,
            None => {
                let before = self.selected;
                self.move_selection(delta);
                if self.selected != before {
                    self.reveal(window, anchor_right);
                } else if delta < 0 {
                    // The first row: the heading over it too.
                    self.offset = 0.0;
                }
            },
        }
        // Never the wrong way.
        self.offset = if delta > 0 { self.offset.max(from) } else { self.offset.min(from) }.clamp(0.0, p.max_offset());
        self.clamp_to_view(window, anchor_right);
    }

    /// Every row's title line and lines of buttons, from the list's top
    /// as `place` has them, in order down the list.
    fn stops(&self, p: &Placed) -> Vec<(usize, Rect)> {
        let mut stops: Vec<(usize, Rect)> = Vec::new();
        for (at, (item, card)) in self.items.iter().zip(&p.rects).enumerate() {
            if let ListItem::Entry(entry) = item {
                stops.push((at,Rect{h:32.0,..*card}));
                stops.extend(entry.actions(*card).into_iter().map(|(_,r)|(at,r)));
            }
            if let ListItem::Row(row) = item {
                stops.push((at, title_line(*card, row)));
                stops.extend(button_lines(*card, row).into_iter().map(|r| (at, r)));
            }
        }
        stops
    }

    /// The rows the person can see: a card's title line wholly inside the
    /// list, or one of its buttons. A sliver of a card is not seen.
    fn seen(&self, l: &DropdownLayout) -> Vec<usize> {
        (l.first..l.first + l.items.len())
            .filter(|&at| match &self.items[at] {
                ListItem::Entry(entry) => {
                    let rect = l.items[at-l.first];
                    l.shows(Rect{h:32.0,..rect}) || entry.actions(rect).iter().any(|(_,r)|l.shows(*r))
                }
                ListItem::Row(row) => l.row_seen(at - l.first, row),
                _ => false,
            })
            .collect()
    }

    /// Keep what acts on a row to rows the person can see: the scroll stays
    /// in range, the selection (which Enter goes to) moves to the nearest
    /// seen row (or none), and a half-typed answer is dropped when its
    /// question is not seen. Call after anything that moves the list or
    /// changes its size.
    pub fn clamp_to_view(&mut self, window: LogicalSize<f32>, anchor_right: f32) {
        let l = self.layout(window, anchor_right);
        self.offset = l.offset;
        let seen = self.seen(&l);
        if !self.selected.is_some_and(|s| seen.contains(&s)) {
            let at = self.selected.unwrap_or(l.first);
            self.selected = seen.iter().copied().min_by_key(|&i| i.abs_diff(at));
        }
        if let Some((pane, _)) = &self.typing {
            if let Some(&at) = seen.iter().find(|&&i| matches!(&self.items[i], ListItem::Row(r) if r.pane == *pane)) {
                self.editor_hidden = !l.choices[at - l.first].last().is_some_and(|&r| l.shows(r));
            } else {
                self.stop_typing();
            }
        }
    }

    /// A tall card's title can be on screen while its editor is clipped.
    /// The first Enter in that state reveals the draft without submitting.
    pub fn reveal_editor(&mut self, window: LogicalSize<f32>, anchor: f32) {
        if !self.editor_hidden { return; }
        let Some((pane, _)) = self.typing() else { return };
        let placed = place(window, anchor, &self.items);
        if let Some((_, rect)) = self.stops(&placed).into_iter().rev()
            .find(|(i, _)| matches!(&self.items[*i], ListItem::Row(r) if r.pane == pane)) {
            self.offset = placed.to_show_bottom(rect.y + rect.h);
            self.invalidate_frame();
            self.clamp_to_view(window, anchor);
        }
    }

    /// Scroll `by` points (down when positive), never past either end.
    pub fn scroll(&mut self, by: f32, window: LogicalSize<f32>, anchor_right: f32) {
        self.presented = false;
        self.offset += by;
        self.clamp_to_view(window, anchor_right);
    }

    /// What typing `key` means for the selected row: `a` allows and `d`
    /// denies its permission request; `t` takes back what it is allowed
    /// for the hour; a number picks a question's option. Only for a row
    /// the person can see, and only with what the key stands for wholly
    /// inside the list: the button, or the line that shows the grant.
    pub fn key_answer(&self, key: &str, window: LogicalSize<f32>, anchor_right: f32) -> Option<ListHit> {
        let at = self.selected?;
        let ListItem::Row(row) = self.items.get(at)? else { return None };
        let l = self.layout(window, anchor_right);
        let k = at.checked_sub(l.first)?;
        let card = *l.items.get(k)?;
        if !l.row_seen(k, row) {
            return None;
        }
        if let Some(held) = row.granted.as_ref().filter(|_| key.eq_ignore_ascii_case("t")) {
            // On its own line, or (a one-line card) on its first.
            let parts = row_parts(card, row);
            let line = match parts.byline_cy {
                Some(cy) => Rect { y: cy - ListMetrics::BYLINE_H / 2.0, h: ListMetrics::BYLINE_H, ..card },
                None => title_line(card, row),
            };
            return l.shows(line).then(|| ListHit::TakeBack(row.pane, held.rule.clone()));
        }
        if has_choices(row) {
            // The buttons are numbered from 1.
            let n = key.parse::<usize>().ok()?.checked_sub(1)?;
            return l.choices[k].get(n).filter(|r| l.shows(**r)).and_then(|_| choice_hit(row, n));
        }
        let (_, button, answer) = l.buttons[k]?.actions().find(|(shortcut, _, _)| key.eq_ignore_ascii_case(shortcut))?;
        (l.shows(button) && (answer == Answer::Deny || l.approval_visible(k, row)))
            .then_some(ListHit::Answer(row.pane, answer))
    }

    pub fn selected_entry(&self) -> Option<&super::inbox::Card> {
        if let ListItem::Entry(card) = self.items.get(self.selected?)? { Some(card) } else { None }
    }

    pub fn selected_pane(&self) -> Option<PaneId> {
        match self.items.get(self.selected?)? {
            ListItem::Row(row) => Some(row.pane),
            ListItem::Entry(card) => card.pane,
            _ => None,
        }
    }
}

/// One row of the plan section: its line, and for a meter its track and
/// the filled part.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanRow {
    pub line: Rect,
    pub track: Rect,
    pub fill: Rect,
}

/// Where the plan section's parts go inside its rectangle.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanParts {
    pub divider: Rect,
    pub header: Rect,
    pub rows: Vec<PlanRow>,
}

/// Keep the two accounts alongside one another, even when one limit
/// has expired or Claude reports spend instead of a subscription.
fn plan_columns(view: &PlanView, width: f32) -> (usize, bool) {
    let PlanView::Accounts { codex_start: Some(start), spend, .. } = view else {
        return (view.rows(), false);
    };
    let claude_rows = start + usize::from(spend.is_some());
    (claude_rows, claude_rows > 0 && width >= 2.0 * ListMetrics::MIN_COLUMN)
}

pub fn plan_parts(rect: Rect, view: &PlanView) -> PlanParts {
    type L = ListMetrics;
    let divider = Rect { x: rect.x + 8.0, y: rect.y + L::PLAN_TOP / 2.0, w: rect.w - 16.0, h: 1.0 };
    let header = Rect { y: rect.y + L::PLAN_TOP, h: L::HEADER_H, ..rect };
    let (claude_rows, paired) = plan_columns(view, rect.w);
    let w = if paired { (rect.w - 40.0) / 2.0 } else { rect.w };
    let claude_meters = claude_rows - usize::from(view.spend().is_some());
    let rows = (0..view.rows())
        .map(|i| {
            let pct = view.meters().get(i).map_or(0.0, |m| m.used_pct);
            // The drawing code visits all meters first, then Claude's dollar line.
            let (x, index) = if i == view.meters().len() {
                (rect.x, claude_meters)
            } else if i < claude_meters {
                (rect.x, i)
            } else if paired {
                (rect.right() - w, i - claude_meters)
            } else {
                (rect.x, claude_rows + i - claude_meters)
            };
            let line = Rect { x, w, y: header.y + header.h + index as f32 * L::PLAN_ROW_H, h: L::PLAN_ROW_H };
            let track = Rect { x: x + L::METER_X, y: line.y + (line.h - L::METER_H) / 2.0, w: (w - L::METER_X - 165.0).clamp(12.0, 580.0), h: L::METER_H };
            // Anything used at all shows as at least a dot.
            let w = if pct == 0.0 { 0.0 } else { (track.w * pct.min(100.0) as f32 / 100.0).max(L::METER_H) };
            PlanRow { line, track, fill: Rect { w, ..track } }
        })
        .collect();
    PlanParts { divider, header, rows }
}

/// The plan section's height: the gap, its heading, a row per meter.
fn plan_height(view: &PlanView, width: f32) -> f32 {
    type L = ListMetrics;
    let (left, paired) = plan_columns(view, width);
    let rows = if paired { left.max(view.rows() - left) } else { view.rows() };
    L::PLAN_TOP + L::HEADER_H + rows as f32 * L::PLAN_ROW_H
}

/// The Allow and Deny buttons of a permission row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnswerButtons {
    pub allow: Rect,
    /// Only when the request suggests something lasting: yes to it for
    /// good, and (with a whole rule to match) for an hour.
    pub hour: Option<Rect>,
    pub always: Option<Rect>,
    pub deny: Rect,
}

impl AnswerButtons {
    fn actions(self) -> impl Iterator<Item = (&'static str, Rect, Answer)> {
        [
            Some(("a", self.allow, Answer::Allow)),
            self.hour.map(|r| ("h", r, Answer::ForNow)),
            self.always.map(|r| ("s", r, Answer::Always)),
            Some(("d", self.deny, Answer::Deny)),
        ].into_iter().flatten()
    }
}

/// What a click in the list means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListHit {
    /// Go to this pane's tab.
    Jump(PaneId),
    /// Answer its permission request: allow (true) or deny.
    Answer(PaneId, Answer),
    /// Inspect the parts that did not fit on a button.
    Review(PaneId, usize),
    /// Type an answer to its question, here in the list.
    Type(PaneId),
    /// Take back what it is allowed for the hour: the grant it shows,
    /// by its whole rule.
    TakeBack(PaneId, String),
}

/// What is at (x, y) in the laid-out list.
pub fn list_hit(layout: &DropdownLayout, items: &[ListItem], x: f32, y: f32) -> Option<ListHit> {
    // A card is only where it shows: not under the lines above and below.
    if !layout.viewport.contains(x, y) {
        return None;
    }
    let i = layout.items.iter().position(|r| r.contains(x, y))?;
    let ListItem::Row(row) = items.get(layout.first + i)? else { return None };
    if let Some((n, &button)) = layout.choices[i].iter().enumerate().find(|(_, r)| r.contains(x, y)) {
        return layout.shows(button).then(|| choice_hit(row, n)).flatten();
    }
    if let Some(buttons) = layout.buttons[i]
        && let Some((_, rect, answer)) = buttons.actions().find(|(_, r, _)| r.contains(x, y))
    {
        if !layout.shows(rect) { return None; }
        if answer != Answer::Deny && !layout.approval_visible(i, row) {
            return Some(ListHit::Jump(row.pane));
        }
        return Some(ListHit::Answer(row.pane, answer));
    }
    layout.row_seen(i, row).then_some(ListHit::Jump(row.pane))
}

#[derive(Clone, Debug, PartialEq)]
pub struct DropdownLayout {
    pub panel: Rect,
    /// Where the cards show: anything of them outside it is cut off, and
    /// neither drawn nor clicked.
    pub viewport: Rect,
    /// How far the list is scrolled, in range.
    pub offset: f32,
    /// The first item some of which shows (those before it are scrolled
    /// away), and the line saying so.
    pub first: usize,
    pub above: Option<Rect>,
    /// How many agents have their titles above the viewport.
    pub above_count: usize,
    /// One per item some of which shows, in order, from `first`: where it
    /// is, which may run past the viewport.
    pub items: Vec<Rect>,
    /// Per shown item: its Allow / Deny buttons, if it has them.
    pub buttons: Vec<Option<AnswerButtons>>,
    /// For each item, a question's choices one under the other, then
    /// "Other". Empty for anything else.
    pub choices: Vec<Vec<Rect>>,
    /// The plan line, always shown when there is one.
    pub plan: Option<Rect>,
    /// A rail down the left of each team's cards, and the team's colour.
    pub rails: Vec<(Rect, u8)>,
    /// Items below the viewport, none of which shows.
    pub hidden: usize,
    /// There is more of the list below the viewport, if only the rest of
    /// a card.
    pub more_below: bool,
    /// The `+N more` line (or the empty list's line).
    pub footer: Option<Rect>,
}

impl DropdownLayout {
    /// Only use free space between navigation and the filter. Never
    /// shift a permission button to make room for the preview.
    pub(crate) fn output_button(&self, menu: &NeedsYouMenu) -> Option<Rect> {
        if self.first != 0 || self.above.is_some() || menu.typing().is_some()
            || menu.selected.is_none() || menu.editor.is_some() || menu.review.is_some() { return None; }
        let ListItem::Nav(nav) = menu.items.first()? else { return None };
        let head = *self.items.first()?;
        let [filter, _] = self.filters(&menu.items)?;
        let left = if head.w < 846.0 { head.x + 140.0 } else { nav.tabs(head).last()?.2.right() };
        (filter.x-left >= 115.0).then_some(Rect { x:filter.x-106.0, w:96.0, ..filter })
    }

    /// Reuse the heading, the scroll cue or the empty line. Drawing and
    /// hit testing share these bounds even when the first card is a team.
    pub fn filters(&self, items: &[ListItem]) -> Option<[Rect; 2]> {
        if matches!(items.first(), Some(ListItem::Nav(n)) if n.memory || n.search.is_some_and(|s| s.active)) { return None; }
        let bar = if let Some(above) = self.above {
            // Keep the filter reachable while the header scrolls out.
            above
        } else if self.first == 0 && matches!(items.first(),Some(ListItem::Nav(_))) {
            let bar = *self.items.first()?;
            Rect { y:bar.y+10.0, h:32.0, ..bar }
        } else if self.items.is_empty() && !self.more_below {
            self.footer?
        } else if self.first == 0 && matches!(items.first(), Some(ListItem::Header(_) | ListItem::Team(_))) {
            *self.items.first()?
        } else { return None };
        if bar.w < 156.0 || bar.h < 22.0 { return None; }
        let h = (bar.h - 2.0).min(30.0);
        let w = if matches!(items.first(), Some(ListItem::Nav(_))) {
            if bar.w >= 332.0 { 142.0 } else { 80.0 }
        } else if bar.w >= 390.0 { 166.0 } else { 80.0 };
        let changes = Rect { x: bar.right() - w, y: bar.centre().1 - h / 2.0, w, h };
        Some([Rect { x: changes.x - 46.0, w: 46.0, ..changes }, changes])
    }

    pub fn filter_hit(&self, items: &[ListItem], x: f32, y: f32) -> Option<bool> {
        let [all, changes] = self.filters(items)?;
        if changes.contains(x, y) { Some(true) } else if all.contains(x, y) { Some(false) } else { None }
    }

    /// Never approve a clipped command, including the scope of a grant.
    /// The terminal remains available when the whole request cannot fit.
    pub(super) fn approval_visible(&self, i: usize, row: &AgentRow) -> bool {
        if !row.answerable || row.policy == AnswerPolicy::ReviewInTab { return false; }
        let card = self.items[i];
        if row.request.is_some() && !self.shows(card) { return false; }
        let parts = row_parts(card, row);
        let Some(inset) = parts.inset else { return true };
        let top = parts.ask.first().map_or(inset.y, |(cy, _)| cy - ListMetrics::ASK_LINE_H / 2.0);
        self.shows(Rect { y: top, h: inset.y + inset.h - top, ..inset })
    }

    pub(crate) fn shows(&self, r: Rect) -> bool {
        let v = self.viewport;
        r.w > 0.0 && r.h > 0.0
            && r.x >= v.x - EDGE && r.right() <= v.right() + EDGE
            && r.y >= v.y - EDGE && r.y + r.h <= v.y + v.h + EDGE
    }

    fn row_seen(&self, i: usize, row: &AgentRow) -> bool {
        self.shows(title_line(self.items[i], row))
            || self.buttons[i].is_some_and(|b| b.actions().any(|(_, rect, _)| self.shows(rect)))
            || self.choices[i].iter().any(|&rect| self.shows(rect))
    }
}

/// `text` broken at spaces into lines of at most `width` characters, and
/// at most `max` lines (the last ends in `…` when there was more).
pub fn wrap(text: &str, width: usize, max: usize) -> Vec<String> {
    let (width, max) = (width.max(1), max.max(1));
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        let room = |current: &String| width.saturating_sub(current.chars().count() + usize::from(!current.is_empty()));
        if word.len() > room(&current) && !current.is_empty() {
            lines.push(std::mem::take(&mut current));
        }
        // A word longer than a line is cut across lines.
        while word.len() > width {
            lines.push(word.drain(..width).collect());
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.extend(word);
    }
    lines.push(current);
    if lines.len() > max {
        lines.truncate(max);
        let last = lines.last_mut().expect("at least one line");
        *last = last.chars().take(width - 1).chain(['…']).collect();
    }
    lines
}

/// A waiting row's ask, as the lines it is drawn on.
pub fn ask_lines(row: &AgentRow) -> Vec<String> {
    if let Some(lines) = &row.lines { return lines.ask.clone(); }
    type L = ListMetrics;
    let max = if has_choices(row) { L::ASK_LINES_QUESTION } else { L::ASK_LINES };
    wrap(row.ask.as_deref().unwrap_or_default(), L::ASK_CHARS, max)
}

/// A task title can replace the program in the strip. Keep the
/// provider visible on the card even when both agents have the same task.
pub fn headline(row: &AgentRow) -> (String, Option<String>) {
    let (name, folder) = row.title.split_once(" — ").map_or((row.title.as_str(), None), |(name, folder)| (name, Some(folder)));
    let is_program = row.provider.is_some_and(|p| p.program() == name);
    let Some(task) = row.task.as_deref().map(str::trim).filter(|t| !t.is_empty()) else {
        if let Some(provider) = row.provider && is_program {
            return (provider.label().into(), folder.map(str::to_owned));
        }
        return (row.title.clone(), row.provider.map(|p| p.label().into()));
    };
    let same = name == task || name.strip_suffix('…').is_some_and(|start| task.starts_with(start.trim_end()));
    let place = if same || is_program { folder } else { Some(row.title.as_str()) };
    let byline = match (row.provider, place) {
        (Some(p), Some(place)) => Some(format!("{} — {place}", p.label())),
        (Some(p), None) => Some(p.label().into()),
        (None, place) => place.map(str::to_owned),
    };
    (task.to_string(), byline)
}

/// A row's usage (`ctx 42% · $1.20`) as how full its context is, and
/// whatever else it says.
pub fn context_of(usage: &str) -> (Option<u8>, Option<&str>) {
    let (first, rest) = match usage.split_once(" · ") {
        Some((first, rest)) => (first, Some(rest)),
        None => (usage, None),
    };
    match first.strip_prefix("ctx ").and_then(|p| p.strip_suffix('%')).and_then(|p| p.parse().ok()) {
        Some(pct) => (Some(pct), rest),
        None => (None, Some(usage)),
    }
}

/// The context bar ending at `right` with its middle at `cy`: its track,
/// and the part filled at `pct`.
pub fn context_bar(right: f32, cy: f32, pct: u8) -> (Rect, Rect) {
    type L = ListMetrics;
    let track = Rect { x: right - L::CTX_W, y: cy - L::CTX_H / 2.0, w: L::CTX_W, h: L::CTX_H };
    let w = (L::CTX_W * f32::from(pct.min(100)) / 100.0).max(L::CTX_H);
    (track, Rect { w, ..track })
}

/// What a row says it is allowed for the hour: `allowing Bash(npm test *)
/// for 52m`.
pub fn granted_words(held: &crate::agent::grants::Held) -> String {
    format!("allowing {} for {}", held.label, crate::agent::grants::left_words(held.left))
}

/// The key that takes a row's grant back, said beside it.
pub const TAKE_BACK: &str = "T takes it back";

/// Whether `row`'s card says who and where under its first line.
fn has_byline(row: &AgentRow) -> bool {
    headline(row).1.is_some() || row.usage.is_some() || row.granted.is_some() || row.team.as_ref().is_some_and(|t| t.lead == row.pane)
}

/// A card that is one line: an agent at work, or one that finished.
pub fn is_compact(row: &AgentRow) -> bool {
    row.status != Status::Waiting || (row.mark == crate::agent::status::Mark::Done && !row.answerable && row.choices.is_empty())
}

/// Where everything in a row's card goes.
#[derive(Clone, Debug, PartialEq)]
pub struct RowParts {
    /// The middle of its first line, where its dot is too.
    pub title_cy: f32,
    /// The line saying who and where.
    pub byline_cy: Option<f32>,
    /// The ask's lines: each one's middle, and its text.
    pub ask: Vec<(f32, String)>,
    /// The box saying what a permission is for.
    pub inset: Option<Rect>,
    /// Its lines: middle, text, and whether it is what always would cover.
    pub inset_lines: Vec<(f32, String, bool)>,
    /// The top of its buttons, or of its choices.
    pub actions_y: f32,
    /// A permission card may need several rows of buttons.
    pub answers: Option<AnswerButtons>,
    /// The card's height.
    pub h: f32,
}

/// Lay out `row`'s card with its top-left corner and width as `card`'s.
pub fn row_parts(card: Rect, row: &AgentRow) -> RowParts {
    type L = ListMetrics;
    if is_compact(row) {
        let cy = card.y + L::COMPACT_H / 2.0;
        return RowParts { title_cy: cy, byline_cy: None, ask: Vec::new(), inset: None, inset_lines: Vec::new(), actions_y: card.y + L::COMPACT_H, answers: None, h: L::COMPACT_H };
    }
    let mut y = card.y + L::CARD_TOP;
    let title_cy = y + L::TITLE_H / 2.0;
    y += L::TITLE_H;
    let byline_cy = has_byline(row).then(|| {
        y += L::BYLINE_H;
        y - L::BYLINE_H / 2.0
    });
    let mut ask = Vec::new();
    if row.ask.is_some() {
        y += L::ASK_GAP;
        for text in ask_lines(row) {
            ask.push((y + L::ASK_LINE_H / 2.0, text));
            y += L::ASK_LINE_H;
        }
    }
    // What the permission is for, whole, and what a lasting yes covers.
    let mut texts: Vec<(String, bool)> = Vec::new();
    if let Some(lines) = &row.lines {
        texts.clone_from(&lines.inset);
    } else if let Some(detail) = &row.detail {
        texts.extend(wrap(detail, L::BOX_CHARS, usize::MAX).into_iter().map(|l| (l, false)));
    }
    if let Some(always) = row.always.as_ref().filter(|_| row.answerable && row.lines.is_none()) {
        texts.extend(wrap(&coverage(always, row.hour), L::BOX_CHARS, usize::MAX).into_iter().map(|l| (l, true)));
    }
    let (mut inset, mut inset_lines) = (None, Vec::new());
    if !texts.is_empty() {
        y += L::BOX_GAP;
        let h = 2.0 * L::BOX_PAD + texts.len() as f32 * L::BOX_LINE_H;
        inset = Some(Rect { x: card.x + L::TEXT_X, y, w: card.w - L::TEXT_X - L::TEXT_RIGHT, h });
        inset_lines = texts.into_iter().enumerate().map(|(i, (text, always))| (y + L::BOX_PAD + (i as f32 + 0.5) * L::BOX_LINE_H, text, always)).collect();
        y += h;
    }
    let mut actions_y = y;
    let mut answers = None;
    if has_choices(row) || row.answerable {
        y += L::ACTIONS_GAP;
        actions_y = y;
        if has_choices(row) {
            let gap = L::CHOICE_STEP - L::CHOICE_H;
            y += choice_heights(row).iter().map(|h| h + gap).sum::<f32>() - gap;
        } else {
            // A shorter request shares its neighbour's baseline. During
            // measurement the height is zero, so use its natural height.
            if card.w >= L::MIN_COLUMN {
                y = y.max(card.y + card.h - L::CARD_BOTTOM - L::ANSWER_BTN_H);
                actions_y = y;
            }
            let buttons = place_answers(card, row, y);
            y = buttons.deny.y + buttons.deny.h;
            answers = Some(buttons);
        }
    }
    RowParts { title_cy, byline_cy, ask, inset, inset_lines, actions_y, answers, h: y + L::CARD_BOTTOM - card.y }
}

/// What the `n`th button under a question does: an option, then "Done"
/// where several can be ticked, then "Other" (typed in the tab).
pub fn choice_hit(row: &AgentRow, n: usize) -> Option<ListHit> {
    let options = row.choices.len();
    let done = usize::from(row.ticked.is_some());
    if row.lines.as_ref().and_then(|l| l.shortened.get(n)) == Some(&true) {
        Some(ListHit::Review(row.pane, n))
    } else if n < options {
        Some(ListHit::Answer(row.pane, Answer::Choice(n as u8)))
    } else if n < options + done {
        Some(ListHit::Answer(row.pane, Answer::Done))
    } else if n == options + done && row.policy != AnswerPolicy::ChoicesOnly {
        Some(ListHit::Type(row.pane))
    } else {
        None
    }
}

/// How many cells of text fit a button's line, from the same sizes the
/// drawing uses: the narrowest card (a team's is indented), the text's
/// start and end inside a button, and the glyph size. A wide character
/// (CJK, emoji) takes two cells.
pub fn choice_cells() -> usize {
    type L = ListMetrics;
    let text_w = L::PREVIEW_WIDTH - 2.0 * L::PAD - L::TEAM_INDENT - L::TEXT_X - L::TEXT_RIGHT - L::CHOICE_TEXT_X - L::CHOICE_TEXT_RIGHT;
    (text_w / (L::OPTION_PX * L::CELL_EM)) as usize
}

/// Fallback when font measurements aren't ready. Each line begins after
/// the shortcut column. Leave extra space for longer shortcut numbers.
pub fn choice_lines(text: &str, number: usize) -> Vec<String> {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    type L = ListMetrics;
    let indent = (L::CHOICE_INDENT / (L::OPTION_PX * L::CELL_EM)).ceil() as usize;
    let room = choice_cells().saturating_sub(indent.max(number.to_string().len() + 2)).max(2);
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let mut word = word;
        let fits = |current: &str, word: &str| UnicodeWidthStr::width(current) + usize::from(!current.is_empty()) + UnicodeWidthStr::width(word) <= room;
        if !fits(&current, word) && !current.is_empty() {
            lines.push(std::mem::take(&mut current));
        }
        // A word longer than a line is cut across lines.
        while UnicodeWidthStr::width(word) > room {
            let mut used = 0;
            let cut = word.char_indices().find(|(_, c)| {
                used += UnicodeWidthChar::width(*c).unwrap_or(0);
                used > room
            });
            let at = cut.map_or(word.len(), |(i, _)| i);
            let at = if at == 0 { word.chars().next().map_or(0, char::len_utf8) } else { at };
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            lines.push(word[..at].to_string());
            word = &word[at..];
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    if lines.len() > L::CHOICE_MAX_LINES {
        lines.truncate(L::CHOICE_MAX_LINES);
        let last = lines.last_mut().expect("at least one line");
        let mut kept = String::new();
        for c in last.chars() {
            if UnicodeWidthStr::width(kept.as_str()) + UnicodeWidthChar::width(c).unwrap_or(0) >= room {
                break;
            }
            kept.push(c);
        }
        kept.push('…');
        *last = kept;
    }
    lines
}

/// The height of each of a question's buttons: an option as tall as its
/// lines need, "Done" and "Other" one line.
pub fn choice_heights(row: &AgentRow) -> Vec<f32> {
    type L = ListMetrics;
    (0..choice_count(row))
        .map(|i| {
            let lines = match row.lines.as_ref().and_then(|l| l.choices.get(i)) {
                Some(lines) => lines.len(),
                None => row.choices.get(i).map_or(1, |c| choice_lines(c, i + 1).len()),
            };
            L::CHOICE_H + (lines - 1) as f32 * L::CHOICE_LINE_H
        })
        .collect()
}

/// How many buttons a question row has.
fn choice_count(row: &AgentRow) -> usize {
    row.choices.len() + usize::from(row.ticked.is_some()) + usize::from(row.policy != AnswerPolicy::ChoicesOnly)
}

/// A waiting row whose question can be answered by picking an option.
pub(super) fn has_choices(row: &AgentRow) -> bool {
    row.status == Status::Waiting && (!row.choices.is_empty() || (row.request.is_some() && !row.answerable))
}

pub(super) fn coverage(always: &str, hour: bool) -> String {
    if hour && always.starts_with("command prefix ") {
        format!("One hour covers this exact command here. Always covers {always}")
    } else if hour {
        format!("An hour, or always, covers {always}")
    } else {
        format!("Always covers {always}")
    }
}

fn item_height(item: &ListItem, w: f32) -> f32 {
    type L = ListMetrics;
    match item {
        ListItem::Nav(nav) => nav.height(w),
        ListItem::Entry(card) => card.height() + card.button_extra(w),
        ListItem::Header(_) | ListItem::Team(_) => L::HEADER_H,
        ListItem::Plan(view) => plan_height(view, w),
        ListItem::Row(row) => row_parts(Rect { x: 0.0, y: 0.0, w, h: 0.0 }, row).h,
    }
}

/// The room left above `item` when `before` comes ahead of it.
fn gap_above(before: Option<&ListItem>, item: &ListItem) -> f32 {
    type L = ListMetrics;
    match (before, item) {
        (None, _) => 0.0,
        (Some(ListItem::Entry(_)), _) | (Some(ListItem::Row(_)), ListItem::Entry(_)) => L::CARD_GAP,
        (Some(ListItem::Row(_)), ListItem::Row(_)) => L::CARD_GAP,
        (Some(ListItem::Row(_)), _) => L::SECTION_GAP,
        _ => 0.0,
    }
}

/// The panel spans the window, regardless of the position of the count.
pub fn dropdown_layout(window: LogicalSize<f32>, anchor_right: f32, items: &[ListItem]) -> DropdownLayout {
    dropdown_layout_at(window, anchor_right, items, 0.0)
}

/// Slack for float error when asking whether something is inside the list.
const EDGE: f32 = 0.01;

/// The list's items where they would go unscrolled, and the room there is.
struct Placed {
    /// The panel's left, top and width, and its inside.
    x: f32,
    y: f32,
    w: f32,
    inner: Rect,
    has_plan: bool,
    plan_h: f32,
    /// Each item (the plan apart), its top measured from the list's top.
    rects: Vec<Rect>,
    /// The team each item's card is on, if any.
    on: Vec<Option<u8>>,
    /// The whole list's height, and the room it may fill.
    total: f32,
    room: f32,
}

impl Placed {
    fn overflows(&self) -> bool {
        self.total > self.room + EDGE
    }

    /// No further than where the end of the list shows at the list's foot.
    fn max_offset(&self) -> f32 {
        if self.overflows() { self.total - self.room } else { 0.0 }
    }

    /// The lines laid over the top and the foot of the list at `offset`:
    /// how many are above once anything is, what more there is below
    /// while there is more.
    fn bands(&self, offset: f32) -> (f32, f32) {
        type L = ListMetrics;
        if !self.overflows() {
            return (0.0, 0.0);
        }
        (if offset > EDGE { self.top_line() } else { 0.0 }, if offset < self.max_offset() - EDGE { L::LINE_H } else { 0.0 })
    }

    /// The line over the top, when there is room for it and the foot's
    /// both: else only the foot's, so they never overprint.
    fn top_line(&self) -> f32 {
        if self.room >= 2.0 * ListMetrics::LINE_H { ListMetrics::LINE_H } else { 0.0 }
    }

    /// What of the list shows at `offset`, top and bottom, measured from
    /// the list's top as `rects` are.
    fn view(&self, offset: f32) -> (f32, f32) {
        if !self.overflows() {
            return (0.0, self.total);
        }
        let (top, foot) = self.bands(offset);
        (offset + top, offset + self.room - foot)
    }

    /// What shows between the two lines, scrolled part way.
    fn middle_h(&self) -> f32 {
        (self.room - 2.0 * ListMetrics::LINE_H).max(0.0)
    }

    /// The least scroll that shows down to `y`.
    fn to_show_bottom(&self, y: f32) -> f32 {
        if !self.overflows() {
            return 0.0;
        }
        let at = y - self.room + ListMetrics::LINE_H;
        if at >= self.max_offset() - EDGE { self.max_offset() } else { at.max(0.0) }
    }

    /// The scroll that puts `y` at the top of what shows.
    fn to_show_top(&self, y: f32) -> f32 {
        if !self.overflows() {
            return 0.0;
        }
        let at = y - self.top_line();
        if at <= EDGE { 0.0 } else { at.min(self.max_offset()) }
    }
}

/// Where the heading run over item `at` starts: `at` itself when a row
/// comes right before it.
fn heading_of(items: &[ListItem], at: usize) -> usize {
    let mut lead = at;
    while lead > 0 && !matches!(items[lead - 1], ListItem::Row(_) | ListItem::Entry(_)) {
        lead -= 1;
    }
    lead
}

/// A card's first line, where its title is: as `row_parts` puts it,
/// without laying out the rest.
fn title_line(card: Rect, row: &AgentRow) -> Rect {
    type L = ListMetrics;
    let cy = if is_compact(row) { card.y + L::COMPACT_H / 2.0 } else { card.y + L::CARD_TOP + L::TITLE_H / 2.0 };
    Rect { y: cy - L::TITLE_H / 2.0, h: L::TITLE_H, ..card }
}

fn answer_buttons(card: Rect, row: &AgentRow) -> Option<AnswerButtons> {
    if !row.answerable { return None; }
    row_parts(card, row).answers
}

/// Pack permission buttons in reading order. Deny is always last, so
/// its bottom also determines the height of the card.
fn place_answers(card: Rect, row: &AgentRow, mut y: f32) -> AnswerButtons {
    type L = ListMetrics;
    let left = card.x + L::TEXT_X;
    let available = card.right() - L::TEXT_RIGHT - left;
    let count = 2 + usize::from(row.always.is_some()) + usize::from(row.hour && row.always.is_some());
    let widths = available - (count - 1) as f32 * L::ANSWER_GAP;
    let natural = 2.0 * L::ANSWER_BTN_W + if count >= 3 { L::ALWAYS_BTN_W } else { 0.0 }
        + if count == 4 { L::HOUR_BTN_W } else { 0.0 };
    let extra = ((widths - natural) / count as f32).clamp(-6.0, 72.0);
    let mut x = left;
    let mut next = |minimum| {
        let w = if widths >= natural - 6.0 * count as f32 { minimum + extra } else { minimum };
        if x > left && x + w > card.right() - L::TEXT_RIGHT + EDGE {
            x = left;
            y += L::ANSWER_BTN_H + L::ANSWER_GAP;
        }
        let r = Rect { x, y, w, h: L::ANSWER_BTN_H };
        x = r.right() + L::ANSWER_GAP;
        r
    };
    let allow = next(L::ANSWER_BTN_W);
    let hour = (row.always.is_some() && row.hour).then(|| next(L::HOUR_BTN_W));
    let always = row.always.as_ref().map(|_| next(L::ALWAYS_BTN_W));
    let deny = next(L::ANSWER_BTN_W);
    AnswerButtons { allow, hour, always, deny }
}

/// A question's choices under its text, one a line, then "Other", laid
/// out in `card`.
fn choice_rects(card: Rect, row: &AgentRow) -> Vec<Rect> {
    type L = ListMetrics;
    if !has_choices(row) {
        return Vec::new();
    }
    let mut y = row_parts(card, row).actions_y;
    let (left, w) = L::choice_bounds(card.w);
    choice_heights(row)
        .into_iter()
        .map(|h| {
            let r = Rect { x: card.x + left, y, w, h };
            y += h + (L::CHOICE_STEP - L::CHOICE_H);
            r
        })
        .collect()
}

/// `row`'s buttons a line at a time (a permission's sit side by side).
fn button_lines(card: Rect, row: &AgentRow) -> Vec<Rect> {
    let mut lines: Vec<Rect> = Vec::new();
    for r in controls(card, row) {
        if !lines.last().is_some_and(|last| (last.y - r.y).abs() < EDGE) {
            lines.push(r);
        }
    }
    lines
}

/// Every button of `row`'s card laid out in `card`, top to bottom.
fn controls(card: Rect, row: &AgentRow) -> Vec<Rect> {
    if let Some(buttons) = answer_buttons(card, row) {
        return buttons.actions().map(|(_, rect, _)| rect).collect();
    }
    choice_rects(card, row)
}

/// A prospective row in the panel. Shaping, painting and hit testing must
/// agree about which agents share space and where a team rail indents them.
#[derive(Clone, Copy)]
pub(super) struct Track {
    pub start: usize,
    pub width: f32,
    pub paired: bool,
    hue: Option<u8>,
}

fn margin(width: f32) -> f32 {
    (width / 30.0).round().clamp(ListMetrics::PAD, 56.0)
}

pub(super) fn tracks(items: &[ListItem], width: f32) -> impl Iterator<Item = Track> + '_ {
    type L = ListMetrics;
    let inner = (width - 2.0 * margin(width)).max(0.0);
    let (mut start, mut team) = (0, None);
    std::iter::from_fn(move || {
        let item = items.get(start)?;
        match item {
            ListItem::Team(head) => team = Some(head.hue),
            ListItem::Header(_) | ListItem::Nav(_) | ListItem::Entry(_) => team = None,
            ListItem::Plan(_) => return None,
            ListItem::Row(_) => {},
        }
        let hue = team.filter(|_| matches!(item, ListItem::Row(_)));
        let room = (inner - if hue.is_some() { L::TEAM_INDENT } else { 0.0 }).max(0.0);
        let decision = |item: &ListItem| matches!(item, ListItem::Row(row) if !is_compact(row));
        let paired = room >= 2.0 * L::MIN_COLUMN + L::COLUMN_GAP
            && ((decision(item) && items.get(start + 1).is_some_and(decision))
                || matches!((item,items.get(start+1)), (ListItem::Entry(_),Some(ListItem::Entry(_)))));
        let width = if paired { (room - L::COLUMN_GAP) / 2.0 } else { room };
        let track = Track { start, width, paired, hue };
        start += if paired { 2 } else { 1 };
        Some(track)
    })
}

fn place(window: LogicalSize<f32>, _anchor_right: f32, items: &[ListItem]) -> Placed {
    type L = ListMetrics;
    let (x, y, w) = (0.0, StripMetrics::HEIGHT, window.width);
    let pad = margin(w);
    let inner = Rect { x: pad, y: y + L::PAD, w: (w - 2.0 * pad).max(0.0), h: 0.0 };
    let (has_plan, plan_h) = match items.last() {
        Some(ListItem::Plan(view)) => (true, plan_height(view, inner.w)),
        _ => (false, 0.0),
    };
    let items = if has_plan { &items[..items.len() - 1] } else { items };
    // Leave enough room between the scroll cues for the tallest option.
    let available = window.height - y - 2.0 * L::PAD;
    let tallest = L::CHOICE_H + (L::CHOICE_MAX_LINES - 1) as f32 * L::CHOICE_LINE_H;
    let minimum = if items.is_empty() { L::LINE_H } else { tallest + 2.0 * L::LINE_H };
    let plan_h = if available - plan_h < minimum { 0.0 } else { plan_h };
    let room = (available - plan_h).max(L::LINE_H);
    let mut rects = Vec::with_capacity(items.len());
    let mut on = Vec::with_capacity(items.len());
    let mut top = 0.0;
    for track in tracks(items, w) {
        let Track { start: i, width, paired, hue } = track;
        let left = inner.x + if hue.is_some() { L::TEAM_INDENT } else { 0.0 };
        let item = &items[i];
        top += gap_above(i.checked_sub(1).map(|b| &items[b]), item);
        let mut h = item_height(item, width);
        if i == 0 && matches!(item, ListItem::Header(_) | ListItem::Team(_)) && window.height >= 500.0 {
            h = 62.0;
        }
        if paired {
            let next = &items[i + 1];
            let pair_h = h.max(item_height(next, width));
            // Both members must fit at the same scroll position. Otherwise
            // stepping to the right card could leave its first actions above
            // the viewport. Identical bounds also keep visible items contiguous.
            if pair_h <= room - 2.0 * L::LINE_H {
                for x in [left, left + width + L::COLUMN_GAP] {
                    rects.push(Rect { x, y: top, w: width, h: pair_h });
                    on.push(hue);
                }
                top += pair_h;
                continue;
            }
            let w = inner.right() - left;
            for item in [item, next] {
                let h = item_height(item, w);
                rects.push(Rect { x: left, y: top, w, h });
                on.push(hue);
                top += h + L::CARD_GAP;
            }
            top -= L::CARD_GAP;
        } else {
            rects.push(Rect { x: left, y: top, w: width, h });
            on.push(hue);
            top += h;
        }
    }
    Placed { x, y, w, inner, has_plan, plan_h, rects, on, total: top, room }
}

/// The same, scrolled down `offset` points (kept in range). The list
/// scrolls by the point, so a card taller than the room is shown from its
/// top and can be scrolled through; what runs past the viewport is cut.
pub fn dropdown_layout_at(window: LogicalSize<f32>, anchor_right: f32, items: &[ListItem], offset: f32) -> DropdownLayout {
    type L = ListMetrics;
    let p = place(window, anchor_right, items);
    let (x, y, w, inner) = (p.x, p.y, p.w, p.inner);
    let items = if p.has_plan { &items[..items.len() - 1] } else { items };
    let line = |top: f32, h: f32| Rect { y: top, h, ..inner };
    let offset = offset.clamp(0.0, p.max_offset());
    // The list's own room: all of it when the list runs past it. Lines
    // laid over its top and foot say what is above and below; the cards
    // show between them and never move for them.
    let list_h = if items.is_empty() { 0.0 } else if p.overflows() { p.room } else { p.total };
    let (top_band, foot_band) = p.bands(offset);
    let viewport = Rect { x: inner.x, y: inner.y + top_band, w: inner.w, h: (list_h - top_band - foot_band).max(0.0) };
    let (view_top, view_bottom) = (viewport.y, viewport.y + viewport.h);
    let at = |r: &Rect| Rect { y: inner.y + r.y - offset, ..*r };
    let screen: Vec<Rect> = p.rects.iter().map(at).collect();
    // The items some of which shows: one run of them.
    let shows = |r: &Rect| r.y < view_bottom - EDGE && r.y + r.h > view_top + EDGE;
    let first = screen.iter().position(shows).unwrap_or_else(|| screen.iter().take_while(|r| r.y + r.h <= view_top + EDGE).count());
    let shown = screen[first..].iter().take_while(|r| shows(r)).count();
    let rects: Vec<Rect> = screen[first..first + shown].to_vec();
    // Count agents only. Team and section headings are scroll cues.
    let above_count = screen
        .iter()
        .zip(items)
        .filter(|(r, item)| match item {
            ListItem::Entry(_) => r.y < view_top - EDGE,
            ListItem::Row(row) => title_line(**r, row).y < view_top - EDGE,
            _ => false,
        })
        .count();
    let above = (top_band > 0.0).then(|| line(inner.y, L::LINE_H));
    let (items, on) = (&items[first..], &p.on[first..]);
    let hidden = items[shown..].iter().filter(|item| matches!(item, ListItem::Row(_) | ListItem::Entry(_))).count();
    let more_below = foot_band > 0.0;
    // The line at the foot: what more there is, or (empty) that nothing
    // waits. None at the end of the list: the cards reach the foot.
    let footer = if more_below {
        Some(line(inner.y + list_h - L::LINE_H, L::LINE_H))
    } else {
        (items.is_empty() && first == 0).then(|| {
            let height: f32 = if window.height >= 500.0 { 62.0 } else { L::HEADER_H };
            line(inner.y, p.room.min(height))
        })
    };
    let plan = (p.plan_h > 0.0).then(|| line(inner.y + p.room, p.plan_h));
    // Each team's rail, down the cards of it that are shown.
    let mut rails: Vec<(Rect, u8)> = Vec::new();
    for (i, rect) in rects.iter().enumerate() {
        let Some(hue) = on[i] else { continue };
        match rails.last_mut().filter(|_| i > 0 && on[i - 1] == Some(hue)) {
            Some((rail, _)) => rail.h = rect.y + rect.h - rail.y,
            None => rails.push((Rect { x: inner.x, y: rect.y, w: L::RAIL_W, h: rect.h }, hue)),
        }
    }
    // Allow and Deny under a permission row's text, in line with it; a
    // question's choices under its text, one a line, then "Other".
    let buttons = rects
        .iter()
        .zip(items)
        .map(|(rect, item)| match item {
            ListItem::Row(row) => answer_buttons(*rect, row),
            _ => None,
        })
        .collect();
    let choices = rects
        .iter()
        .zip(items)
        .map(|(rect, item)| match item {
            ListItem::Row(row) => choice_rects(*rect, row),
            _ => Vec::new(),
        })
        .collect();
    DropdownLayout { panel: Rect { x, y, w, h: (window.height - y).max(0.0) }, viewport, offset, first, above, above_count, items: rects, buttons, choices, rails, plan, hidden, more_below, footer }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::usage::Meter;
    use std::time::Instant;
    use winit::window::WindowId;

    type L = ListMetrics;

    impl NeedsYouMenu {
        /// What `key` does in a window big enough to show the whole list.
        fn key_roomy(&self, key: &str) -> Option<ListHit> {
            self.key_answer(key, LogicalSize::new(1200.0, 900.0), 1000.0)
        }
    }

    #[test]
    fn unchanged_batches_skip_history_and_search_work() {
        let mut inbox = crate::agent::inbox::Inbox::default();
        let mut menu = NeedsYouMenu::new(vec![]);
        let mut live = [row(1, Status::Waiting, 2)];
        assert!(menu.sources_changed(&live, &None, &inbox, 0, None));
        for _ in 0..1000 {
            assert!(!menu.sources_changed(&live, &None, &inbox, 0, None));
        }
        live[0].title.push('!');
        assert!(menu.sources_changed(&live, &None, &inbox, 0, None));
        menu.search.query.push('a');
        assert!(menu.sources_changed(&live, &None, &inbox, 0, None));
        inbox.pin("project", "task", "Ship?");
        assert!(menu.sources_changed(&live, &None, &inbox, 0, None));
        menu.age_wake += Duration::from_secs(30);
        assert!(menu.sources_changed(&live, &None, &inbox, 0, None));
        assert!(menu.sources_changed(&live, &None, &inbox, 1, None));
    }

    fn row(pane: u64, status: Status, mins: u64) -> AgentRow {
        AgentRow {
            pane: PaneId(pane),
            window: WindowId::from(1),
            title: format!("claude — p{pane}"),
            task: None,
            status,
            provider: None,
            request: None,
            lines: None,
            source: Default::default(),
            waiting_since: (status == Status::Waiting).then(|| Instant::now() - Duration::from_secs(mins * 60)),
            ask: None,
            answerable: false,
            detail: None,
            always: None,
            hour: false,
            choices: Vec::new(),
            policy: Default::default(), ticked: None,
            mark: Default::default(),
            usage: None,
            usage_high: false,
            granted: None,
            team: None,
        }
    }

    #[test]
    fn since_last_look_is_stable_and_only_counts_visible_changes() {
        let mut rows: Vec<_> = (1..=9).map(|id| row(id, Status::Working, 0)).collect();
        let mut seen = LastLook::default();
        let menu = NeedsYouMenu::new(list_items(&rows));
        let layout = menu.layout(LogicalSize::new(700.0, 260.0), 600.0);
        seen.record(&menu, &layout);
        assert!(seen.knows(&rows[0]));
        assert!(!seen.knows(&rows[8]));
        let mut visit = NeedsYouMenu::new(vec![]);
        visit.last_look = seen.clone();
        visit.show_changes(true);
        let changed = visit.filtered(list_items(&rows));
        assert!(changed.iter().any(|i| matches!(i, ListItem::Row(r) if r.pane == PaneId(9))));
        assert!(!changed.iter().any(|i| matches!(i, ListItem::Row(r) if r.pane == PaneId(1))));
        visit.set_items(changed.clone());
        seen.record(&visit, &visit.layout(LogicalSize::new(800.0, 1200.0), 600.0));
        assert_eq!(visit.filtered(list_items(&rows)), changed);
        rows[0].usage = Some("ctx 43%".into());
        assert!(seen.knows(&rows[0]));
        rows[0].status = Status::Waiting;
        rows[0].mark = crate::agent::status::Mark::Done;
        assert!(!seen.knows(&rows[0]));
        assert!(visit.filtered(list_items(&rows)).iter().any(|i| matches!(i, ListItem::Header("IDLE"))));
        visit.show_changes(false);
        assert_eq!(visit.filtered(list_items(&rows)), list_items(&rows));
    }

    #[test]
    fn the_filter_is_clickable_after_scrolling_and_with_no_changes() {
        for width in [270.0, 960.0] {
            let size = LogicalSize::new(width, 310.0);
            let items = list_items(&(1..=12).map(|id| row(id, Status::Working, 0)).collect::<Vec<_>>());
            for items in [&items[..], &[]] {
                for offset in [0.0, 200.0] {
                    let layout = dropdown_layout_at(size, width, items, offset);
                    let [all, changes] = layout.filters(items).unwrap();
                    for (rect, expected) in [(all, false), (changes, true)] {
                        let (x, y) = rect.centre();
                        assert_eq!(layout.filter_hit(items, x, y), Some(expected));
                        assert!(list_hit(&layout, items, x, y).is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn returning_from_output_restarts_the_approval_delay() {
        let mut status = crate::agent::status::PaneStatus::default();
        let now = Instant::now();
        let id = PaneId(34);
        status.on_permission_request(now, "Run?".into(), None);
        let approval = AgentRow::from_status(id, WindowId::from(1), "api".into(), &status, now);
        assert!(approval.request.is_some());
        let mut menu = NeedsYouMenu::new(list_items(&[approval]));
        let layout = menu.layout(LogicalSize::new(1200., 800.), 1050.);
        menu.mark_presented(&layout, now);
        let later = now + ANSWER_SETTLE;
        assert!(!menu.settling(id, later));
        menu.covered();
        assert!(!menu.presented());
        menu.mark_presented(&layout, later);
        assert!(menu.settling(id, later + Duration::from_millis(40)));
        assert!(!menu.settling(id, later + ANSWER_SETTLE));
    }

    #[test]
    fn another_identical_approval_is_new_even_in_the_same_pane() {
        let mut status = crate::agent::status::PaneStatus::default();
        let now = Instant::now();
        let mut request = || {
            status.on_permission_request(now, "Run?".into(), None);
            AgentRow::from_status(PaneId(4), WindowId::from(1), "api".into(), &status, now)
        };
        let old = request();
        let menu = NeedsYouMenu::new(list_items(std::slice::from_ref(&old)));
        let mut seen = LastLook::default();
        seen.record(&menu, &menu.layout(LogicalSize::new(800.0, 900.0), 700.0));
        assert!(seen.knows(&old));
        assert!(!seen.knows(&request()));
    }

    #[test]
    fn a_teams_rows_are_listed_together_under_its_lead() {
        use crate::agent::board::Team;
        let team = |lead: u64| Some(Team { lead: PaneId(lead), name: "Split the checkout work — shop".into(), size: 3, hue: 2 });
        let on = |r: AgentRow, lead: u64| AgentRow { team: team(lead), ..r };
        let rows = [
            row(9, Status::Waiting, 30),            // alone, waiting longest
            on(row(1, Status::Working, 0), 1),      // the lead
            on(row(2, Status::Waiting, 5), 1),      // members
            on(row(3, Status::Working, 0), 1),
            on(row(4, Status::Idle, 0), 1),
            row(8, Status::Working, 0),             // alone
        ];
        let items = list_items(&rows);
        let shape: Vec<String> = items
            .iter()
            .map(|item| match item {
                ListItem::Team(head) => format!("[{} | {}{}]", head.name, head.pill, if head.needy { " !" } else { "" }),
                ListItem::Header(text) => text.to_string(),
                ListItem::Row(r) => r.pane.0.to_string(),
                ListItem::Plan(_) => "plan".into(),
                _ => unreachable!(),
            })
            .collect();
        // The team first (someone on it needs the user), the waiting member
        // before the working ones; then everyone else as before.
        // Its head says what the strip's pill says, in the team's colour.
        assert_eq!(shape, ["[Split the checkout work — shop | 1 of 3 !]", "2", "1", "3", "NEEDS YOU", "9", "WORKING", "8"]);
        assert!(matches!(&items[0], ListItem::Team(head) if head.hue == 2));
        // Nobody on it waiting: it says so more quietly, after those who are.
        let calm = [row(9, Status::Waiting, 30), on(row(1, Status::Working, 0), 1), on(row(3, Status::Working, 0), 1)];
        let heads: Vec<&ListItem> = list_items(&calm).iter().filter(|i| !matches!(i, ListItem::Row(_))).cloned().collect::<Vec<_>>().leak().iter().collect();
        let quiet = TeamHead { name: "Split the checkout work — shop".into(), pill: "3".into(), needy: false, hue: 2 };
        assert_eq!(heads, [&ListItem::Header("NEEDS YOU"), &ListItem::Team(quiet)]);
        // The team's cards stand in from a rail in its colour; others don't.
        let l = dropdown_layout(LogicalSize::new(1200.0, 900.0), 1000.0, &items);
        let (rail, hue) = l.rails[0];
        assert_eq!((l.rails.len(), hue), (1, 2));
        let (first, last, alone) = (l.items[1], l.items[3], l.items[5]);
        assert_eq!((first.x, last.x), (alone.x + L::TEAM_INDENT, alone.x + L::TEAM_INDENT));
        assert_eq!((first.right(), rail.x), (alone.right(), alone.x));
        assert!(rail.y <= first.y && rail.y + rail.h >= last.y + last.h && rail.right() < first.x);
        // A team with nothing to list is not listed.
        assert!(list_items(&[on(row(4, Status::Idle, 0), 1)]).is_empty());
    }

    #[test]
    fn what_a_permission_is_for_goes_in_a_box_above_the_buttons() {
        let size = LogicalSize::new(1200.0, 800.0);
        let mut with = permission(1);
        with.detail = Some("Bash: cargo test".into());
        let (tall, short) = (dropdown_layout(size, 1000.0, &list_items(&[with.clone()])), dropdown_layout(size, 1000.0, &list_items(&[permission(1)])));
        let boxed = L::BOX_GAP + 2.0 * L::BOX_PAD + L::BOX_LINE_H;
        assert_eq!(tall.items[1].h, short.items[1].h + boxed);
        assert_eq!(tall.buttons[1].unwrap().allow.y, short.buttons[1].unwrap().allow.y + boxed, "the buttons move down with it");
        assert!(row_parts(short.items[1], &permission(1)).inset.is_none());
        // Everything in a card comes one under the other, inside it.
        with.task = Some("Run the tests".into());
        with.always = Some("Bash(cargo test *)".into());
        with.hour = true;
        let card = dropdown_layout(size, 1000.0, &list_items(&[with.clone()])).items[1];
        let parts = row_parts(card, &with);
        let inset = parts.inset.expect("a box");
        let (byline, ask) = (parts.byline_cy.expect("who and where"), parts.ask[0].0);
        assert!(card.y < parts.title_cy && parts.title_cy < byline && byline < ask && ask < inset.y);
        assert_eq!(parts.inset_lines.iter().map(|l| (l.1.as_str(), l.2)).collect::<Vec<_>>(), [("Bash: cargo test", false), ("An hour, or always, covers Bash(cargo test *)", true)]);
        assert!(parts.inset_lines.iter().all(|l| l.0 > inset.y && l.0 < inset.y + inset.h));
        assert!(inset.x >= card.x + L::TEXT_X && inset.right() <= card.right());
        assert!(inset.y + inset.h <= parts.actions_y && parts.actions_y + L::ANSWER_BTN_H <= card.y + card.h);
        // Only always on offer: the box says so.
        with.hour = false;
        assert_eq!(row_parts(card, &with).inset_lines[1].1, "Always covers Bash(cargo test *)");
        assert_eq!(parts.h, card.h);
        // A long command is shown whole, on as many lines as it takes.
        let long = format!("Bash: {}", "x".repeat(114));
        with.detail = Some(long.clone());
        let lines = row_parts(card, &with).inset_lines;
        assert_eq!(lines.iter().filter(|l| !l.2).map(|l| l.1.as_str()).collect::<String>().replace(' ', ""), long.replace(' ', ""));
    }

    #[test]
    fn how_full_an_agent_is_shows_as_a_bar() {
        assert_eq!(context_of("ctx 86%"), (Some(86), None));
        assert_eq!(context_of("ctx 42% · $1.20"), (Some(42), Some("$1.20")));
        assert_eq!(context_of("$1.20"), (None, Some("$1.20")));
        // The bar: a track, and as much of it filled (never nothing).
        let (track, fill) = context_bar(400.0, 50.0, 86);
        assert_eq!((track.right(), track.w, track.h), (400.0, L::CTX_W, L::CTX_H));
        assert_eq!((track.y + track.h / 2.0, fill.x, fill.y), (50.0, track.x, track.y));
        assert!((fill.w - L::CTX_W * 0.86).abs() < 0.01);
        assert_eq!((context_bar(400.0, 50.0, 0).1.w, context_bar(400.0, 50.0, 250).1.w), (L::CTX_H, L::CTX_W));
    }

    #[test]
    fn a_card_is_headed_by_what_the_agent_is_doing() {
        let named = |title: &str, task: Option<&str>| headline(&AgentRow { title: title.into(), task: task.map(str::to_string), ..row(1, Status::Working, 0) });
        // Its task, then who and where.
        assert_eq!(named("claude — login", Some("Fix the login redirect")), ("Fix the login redirect".to_string(), Some("claude — login".to_string())));
        // A tab already named for the task: only where is left to say.
        assert_eq!(named("Fix the login redirect — login", Some("Fix the login redirect")), ("Fix the login redirect".to_string(), Some("login".to_string())));
        assert_eq!(named("Fix the login redi… — login", Some("Fix the login redirect")), ("Fix the login redirect".to_string(), Some("login".to_string())));
        // No task: the tab's title.
        assert_eq!(named("claude — login", None), ("claude — login".to_string(), None));
        assert_eq!(named("API", Some("API")), ("API".to_string(), None));
    }

    #[test]
    fn finished_and_working_rows_take_one_line_and_cards_keep_apart() {
        let mut done = row(1, Status::Waiting, 3);
        done.mark = crate::agent::status::Mark::Done;
        done.ask = Some("Finished".into());
        let mut asking = row(2, Status::Waiting, 1);
        asking.ask = Some("Which way?".into());
        let rows = [done.clone(), asking.clone(), row(3, Status::Working, 0), row(4, Status::Working, 0)];
        let items = list_items(&rows);
        let heads: Vec<&str> = items.iter().filter_map(|i| if let ListItem::Header(h) = i { Some(*h) } else { None }).collect();
        assert_eq!(heads, ["NEEDS YOU", "IDLE", "WORKING"], "what is finished is not a question");
        let l = dropdown_layout(LogicalSize::new(1200.0, 900.0), 1000.0, &items);
        let h = |pane: u64| l.items[items.iter().position(|i| matches!(i, ListItem::Row(r) if r.pane == PaneId(pane))).unwrap()];
        assert_eq!((h(1).h, h(3).h), (L::COMPACT_H, L::COMPACT_H));
        assert!(h(2).h > L::COMPACT_H && row_parts(h(2), &asking).ask.len() == 1 && row_parts(h(1), &done).ask.is_empty());
        assert_eq!(h(4).y, h(3).y + h(3).h + L::CARD_GAP, "a gap between cards");
        for pair in l.items.windows(2) {
            assert!(pair[0].y + pair[0].h <= pair[1].y);
        }
        assert!(l.panel.y + l.panel.h >= h(4).y + h(4).h + L::PAD);
    }

    fn plan() -> PlanView {
        PlanView::Limits(vec![
            Meter { label: "5-hour", used_pct: 70.0, note: Some("resets in 48m".into()) },
            Meter { label: "Week", used_pct: 2.0, note: None },
        ])
    }

    fn permission(pane: u64) -> AgentRow {
        AgentRow { ask: Some("Claude needs your permission to use Bash".into()), answerable: true, ..row(pane, Status::Waiting, 1) }
    }

    /// `r` wholly inside the list's viewport.
    fn whole(l: &DropdownLayout, r: Rect) -> bool {
        r.y >= l.viewport.y - 0.01 && r.y + r.h <= l.viewport.y + l.viewport.h + 0.01
    }

    /// A card's first line, where its title is.
    fn title_line(card: Rect, row: &AgentRow) -> Rect {
        Rect { y: row_parts(card, row).title_cy - L::TITLE_H / 2.0, h: L::TITLE_H, ..card }
    }

    /// Whether the person can see item `at`: its title line wholly in the
    /// list, or one of its buttons.
    fn seen(l: &DropdownLayout, items: &[ListItem], at: usize) -> bool {
        let Some(k) = at.checked_sub(l.first).filter(|&k| k < l.items.len()) else { return false };
        let ListItem::Row(row) = &items[at] else { return false };
        let buttons = l.buttons[k].map_or(Vec::new(), |b| [Some(b.allow), b.hour, b.always, Some(b.deny)].into_iter().flatten().collect());
        whole(l, title_line(l.items[k], row)) || buttons.into_iter().chain(l.choices[k].iter().copied()).any(|r| whole(l, r))
    }

    fn permission_waited(pane: u64, mins: u64) -> AgentRow {
        AgentRow { ask: Some("Claude needs your permission to use Bash".into()), answerable: true, ..row(pane, Status::Waiting, mins) }
    }

    fn question(pane: u64) -> AgentRow {
        AgentRow { ask: Some("Which one?".into()), choices: vec!["Red".into(), "Blue".into(), "Green".into()], ..row(pane, Status::Waiting, 1) }
    }

    #[test]
    fn a_question_row_lists_its_choices_and_a_way_to_type() {
        let items = list_items(&[question(1), row(2, Status::Working, 0)]);
        let l = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1000.0, &items);
        let (row_rect, choices) = (l.items[1], &l.choices[1]);
        assert_eq!(choices.len(), 4, "three options and Other");
        assert!(l.choices[2].is_empty() && l.buttons[1].is_none());
        let asked = row_parts(row_rect, &question(1)).ask[0].0;
        for pair in choices.windows(2) {
            assert!(pair[0].y + pair[0].h <= pair[1].y, "one under the other");
        }
        for c in choices {
            assert!(c.x >= row_rect.x + L::TEXT_X && c.right() <= row_rect.right() && c.y > asked && c.y + c.h <= row_rect.y + row_rect.h);
        }
        let (x, y) = choices[1].centre();
        assert_eq!(list_hit(&l, &items, x, y), Some(ListHit::Answer(PaneId(1), Answer::Choice(1))));
        // Other: type an answer here. The row's text: go to the tab.
        let (x, y) = choices[3].centre();
        assert_eq!(list_hit(&l, &items, x, y), Some(ListHit::Type(PaneId(1))));
        assert_eq!(list_hit(&l, &items, row_rect.x + 30.0, row_rect.y + 8.0), Some(ListHit::Jump(PaneId(1))));
        // The number keys pick, on the selected row.
        let menu = NeedsYouMenu::new(items);
        assert_eq!(menu.key_roomy("2"), Some(ListHit::Answer(PaneId(1), Answer::Choice(1))));
        assert_eq!(menu.key_roomy("4"), Some(ListHit::Type(PaneId(1))), "Other");
        assert_eq!((menu.key_roomy("5"), menu.key_roomy("a"), menu.key_roomy("0")), (None, None, None));
        // Typing an answer: text in, a character at a time out.
        let mut menu = menu;
        assert_eq!((menu.typing(), menu.typed()), (None, None));
        menu.start_typing(PaneId(1));
        assert_eq!((menu.typing(), menu.typed()), (Some((PaneId(1), "")), None));
        menu.type_text("Greén\r");
        menu.backspace();
        menu.backspace();
        menu.type_text("en ");
        assert_eq!((menu.typing(), menu.typed()), (Some((PaneId(1), "Green ")), Some((PaneId(1), "Green".to_string()))));
        // The same question still there: what is typed stays.
        menu.set_items(menu.items.clone());
        assert_eq!(menu.typing(), Some((PaneId(1), "Green ")));
        // Its question gone (answered, or the tab closed): so is the typing.
        menu.set_items(Vec::new());
        assert_eq!(menu.typing(), None);
        menu.start_typing(PaneId(1));
        menu.stop_typing();
        assert_eq!(menu.typing(), None);
        // Never a wall of text.
        menu.start_typing(PaneId(1));
        menu.type_text(&"x".repeat(TYPED_MAX + 10));
        assert_eq!(menu.typing().unwrap().1.chars().count(), TYPED_MAX);
    }

    #[test]
    fn a_long_ask_wraps_onto_more_lines() {
        assert_eq!(wrap("short", 20, 3), ["short"]);
        assert_eq!(wrap("one two three four five six", 9, 9), ["one two", "three", "four five", "six"]);
        // No more lines than allowed: the last says there was more.
        assert_eq!(wrap("one two three four five six", 9, 2), ["one two", "three…"]);
        // A word longer than a line is cut, not lost.
        assert_eq!(wrap("abcdefghijkl mn", 5, 9), ["abcde", "fghij", "kl mn"]);
        assert_eq!(wrap("", 5, 2), [""]);

        let long = "There are two leftover folders on your Desktop: a duplicate of a zip already in Archives, and about 70 leftover files from a web page saved in 2023. What should I do with them?";
        let mut asked = question(1);
        asked.ask = Some(long.into());
        let lines = ask_lines(&asked);
        assert!(lines.len() >= 3 && lines.len() <= L::ASK_LINES_QUESTION && lines.iter().all(|l| l.chars().count() <= L::ASK_CHARS), "{lines:?}");
        assert_eq!(lines.join(" "), long, "all of it, in order");
        // The row grows by a line for each, and the choices move down with it.
        let (short, tall) = (list_items(&[question(1)]), list_items(&[asked]));
        let size = LogicalSize::new(1200.0, 900.0);
        let (a, b) = (dropdown_layout(size, 1000.0, &short), dropdown_layout(size, 1000.0, &tall));
        let grown = (lines.len() - 1) as f32 * L::ASK_LINE_H;
        assert_eq!((b.items[1].h, b.choices[1][0].y), (a.items[1].h + grown, a.choices[1][0].y + grown));
        // Anything else that waits gets two lines at most.
        let mut plain = row(2, Status::Waiting, 1);
        plain.ask = Some(long.into());
        assert_eq!(ask_lines(&plain).len(), 2);
        assert!(ask_lines(&plain)[1].ends_with('…'));
    }

    #[test]
    fn a_long_choice_is_wrapped_whole_and_its_button_grows_to_hold_it() {
        let long = "word ".repeat(40).trim().to_string();
        let long = long.split(' ').take(18).collect::<Vec<_>>().join(" ");
        let lines = choice_lines(&long, 2);
        assert!(lines.len() > 1 && lines.iter().all(|l| cells(l) <= choice_cells()), "{lines:?}");
        assert_eq!(lines.join(" "), long, "nothing is cut, no ellipsis");
        assert_eq!(choice_lines("Red", 1), vec!["Red".to_string()]);
        // A word longer than a line is cut across lines, not dropped.
        let unbroken = "u".repeat(choice_cells() * 2 + 5);
        assert_eq!(choice_lines(&unbroken, 1).concat(), unbroken);

        let mut row = question(1);
        row.choices[1] = long;
        let items = list_items(std::slice::from_ref(&row));
        let l = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1000.0, &items);
        let plain = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1000.0, &list_items(&[question(1)]));
        let extra = (lines.len() - 1) as f32 * L::CHOICE_LINE_H;
        let choices = &l.choices[1];
        assert_eq!(choices[1].h, L::CHOICE_H + extra);
        assert_eq!((choices[0].h, choices[2].h), (L::CHOICE_H, L::CHOICE_H));
        assert_eq!(l.items[1].h, plain.items[1].h + extra, "the card is taller by the extra lines");
        for pair in choices.windows(2) {
            assert!(pair[0].y + pair[0].h <= pair[1].y, "still one under the other");
        }
        let last = choices.last().unwrap();
        assert!(last.y + last.h <= l.items[1].y + l.items[1].h);
        // Every button, tall or not, still answers for itself.
        let at = |n: usize| list_hit(&l, &items, choices[n].centre().0, choices[n].centre().1);
        assert_eq!((at(1), at(2), at(3)), (Some(ListHit::Answer(PaneId(1), Answer::Choice(1))), Some(ListHit::Answer(PaneId(1), Answer::Choice(2))), Some(ListHit::Type(PaneId(1)))));
    }

    fn cells(text: &str) -> usize {
        unicode_width::UnicodeWidthStr::width(text)
    }

    #[test]
    fn a_narrow_choice_fits_the_font_and_keeps_every_letter() {
        let cache = crate::render::glyphs::GlyphCache::new(13.0, 2.0);
        let mut items = list_items(&[AgentRow { choices: vec!["W".repeat(54), "日本語".repeat(14)], ..question(1) }]);
        let width = 320.0;
        crate::chrome::card_text::prepare(&mut items, &[], width, 2.0, &cache);
        let layout = dropdown_layout(LogicalSize::new(width, 650.0), width, &items);
        let ListItem::Row(row) = &mut items[1] else { panic!() };
        for (i, text) in row.choices.iter().enumerate() {
            let lines = &row.lines.as_ref().unwrap().choices[i];
            assert_eq!(lines.concat(), *text);
            let button = layout.choices[1][i];
            // Four lines need room for 14 full-em letters per line, plus
            // the rounding allowance in Font::wrap_checked, on any OS.
            let room = button.w - L::CHOICE_TEXT_X - L::CHOICE_TEXT_RIGHT - L::CHOICE_INDENT;
            assert!(room >= 14.0 * L::OPTION_PX + 2.0, "only {room}px for the label");
            assert_eq!(button.h, L::CHOICE_H + (lines.len() - 1) as f32 * L::CHOICE_LINE_H);
            for s in lines {
                let w = crate::render::ui_text::grapheme_widths(&cache, s, L::OPTION_PX * 2.0, 400)
                    .iter().map(|(_, w)| w).sum::<f32>() / 2.0;
                let indent = L::CHOICE_INDENT;
                assert!(w + indent <= button.w - L::CHOICE_TEXT_X - L::CHOICE_TEXT_RIGHT, "{s} has width {w}");
            }
        }
    }

    #[test]
    fn wide_characters_are_wrapped_by_the_width_they_draw() {
        let cjk = "日本語のとても長い選択肢の文章です".repeat(3);
        let emoji = "🎉🚀✨ party time 🎉🚀✨ ".repeat(6);
        for text in [cjk, emoji] {
            for number in [1, 12] {
                let lines = choice_lines(&text, number);
                let first_room = choice_cells() - (number.to_string().len() + 2);
                assert!(cells(&lines[0]) <= first_room, "{lines:?}");
                assert!(lines.iter().all(|l| cells(l) <= choice_cells()), "{lines:?}");
                assert!(lines.len() > 1 && lines.len() <= L::CHOICE_MAX_LINES, "{lines:?}");
            }
        }
        // Nothing is dropped when it fits.
        let fits = "日本語".repeat(5);
        assert_eq!(choice_lines(&fits, 1).concat(), fits);
    }

    #[test]
    fn an_option_longer_than_four_lines_ends_in_an_ellipsis() {
        let huge = "lorem ipsum dolor ".repeat(60);
        let lines = choice_lines(&huge, 1);
        assert_eq!(lines.len(), L::CHOICE_MAX_LINES);
        assert!(lines.last().unwrap().ends_with('…'));
        assert!(lines.iter().all(|l| cells(l) <= choice_cells()));
        let exact = choice_lines(&"w ".repeat(10), 1);
        assert!(!exact.last().unwrap().ends_with('…'), "a short one is never marked");
    }

    /// A 420-high window and a card of `n` long options plus a short one.
    fn card_with_long_options(n: usize) -> Vec<ListItem> {
        let long = "Use the longer approach that rewrites the module and keeps every old call working ".repeat(8);
        let mut choices = vec![long; n];
        choices.push("Short".into());
        list_items(&[AgentRow { ask: Some("Which way?".into()), choices, ..row(1, Status::Waiting, 1) }])
    }

    #[test]
    fn a_card_with_a_long_option_that_fits_the_window_keeps_every_button_inside_it() {
        let window = LogicalSize::new(1000.0, 420.0);
        let items = card_with_long_options(1);
        // First view, and scrolled so the card is at the top of the list,
        // driven through clamp_to_view as the window does.
        for offset in [0.0, L::HEADER_H] {
            let mut menu = NeedsYouMenu::new(items.clone());
            menu.offset = offset;
            menu.clamp_to_view(window, 1000.0);
            assert_eq!(menu.selected_pane(), Some(PaneId(1)), "at {offset}: the card is on screen and selected");
            let l = menu.layout(window, 1000.0);
            let buttons = &l.choices[l.items.len() - 1];
            assert_eq!(buttons.len(), 3, "one long, one short, Other");
            for c in buttons {
                assert!(c.y + c.h <= l.viewport.y + l.viewport.h, "at {offset}: {c:?} inside the list");
            }
            assert!(menu.key_answer("3", window, 1000.0).is_some(), "Other is answerable");
        }
    }

    /// R1-07: a question taller than the room the list has, in a window
    /// the size of half a laptop screen. The list scrolls by pixels, so the
    /// card shows from its top on first view, and every one of its buttons
    /// can be brought wholly inside the list, by the wheel or by the keys.
    #[test]
    fn a_card_taller_than_the_window_can_be_scrolled_through_and_answered() {
        let (window, anchor) = (LogicalSize::new(1002.0, 427.0), 1000.0);
        let items = card_with_long_options(4);
        let ListItem::Row(asked) = items[1].clone() else { panic!("a heading, then the card") };
        let inside = |l: &DropdownLayout, r: Rect| r.y >= l.viewport.y - 0.01 && r.y + r.h <= l.viewport.y + l.viewport.h + 0.01;
        let mut menu = NeedsYouMenu::new(items.clone());
        menu.clamp_to_view(window, anchor);
        let l = menu.layout(window, anchor);
        // First view: the card is there, from its top, and selected.
        assert_eq!((l.first, menu.selected_pane()), (0, Some(PaneId(1))));
        let card = l.items[1];
        assert!(card.y >= l.viewport.y && row_parts(card, &asked).title_cy < l.viewport.y + l.viewport.h, "its first line shows");
        assert!(card.y + card.h > l.viewport.y + l.viewport.h, "taller than the room: it runs on below");
        assert!(l.more_below && l.panel.y + l.panel.h <= window.height - L::GAP_BOTTOM);
        assert_eq!(l.choices[1].len(), 6, "four long, one short, Other");
        // A button below the list's edge is neither clicked nor keyed.
        let hidden = *l.choices[1].last().unwrap();
        assert!(hidden.y >= l.viewport.y + l.viewport.h);
        assert_eq!(list_hit(&l, &items, hidden.centre().0, hidden.centre().1), None);
        assert_eq!(menu.key_answer("6", window, anchor), None);
        // The wheel, a little at a time: each button comes wholly into the
        // list, where a click on it and its number answer it, and never
        // before.
        let mut reached = [false; 6];
        for _ in 0..400 {
            let l = menu.layout(window, anchor);
            assert_eq!(menu.selected_pane(), Some(PaneId(1)), "the card stays selected while it shows");
            for (n, b) in l.choices[1 - l.first].iter().enumerate() {
                let keyed = menu.key_answer(&(n + 1).to_string(), window, anchor);
                if inside(&l, *b) {
                    reached[n] = true;
                    assert_eq!(keyed, choice_hit(&asked, n));
                    assert_eq!(list_hit(&l, &items, b.centre().0, b.centre().1), choice_hit(&asked, n));
                } else {
                    assert_eq!(keyed, None, "button {} is not wholly in view at {}", n + 1, menu.offset);
                }
            }
            if !l.more_below {
                break;
            }
            menu.scroll(25.0, window, anchor);
        }
        assert_eq!(reached, [true; 6]);
        let l = menu.layout(window, anchor);
        let last = *l.choices[1 - l.first].last().unwrap();
        assert!(inside(&l, last) && l.panel.y + l.panel.h <= window.height - L::GAP_BOTTOM, "the end of it, inside the window");
        // Keys alone get there too: Down scrolls through a card taller than
        // the list before it moves on, and Up comes back to its top.
        let mut menu = NeedsYouMenu::new(items.clone());
        menu.clamp_to_view(window, anchor);
        for _ in 0..20 {
            menu.step(1, window, anchor);
        }
        assert_eq!(menu.selected_pane(), Some(PaneId(1)));
        assert_eq!(menu.key_answer("6", window, anchor), Some(ListHit::Type(PaneId(1))));
        assert_eq!(menu.key_answer("1", window, anchor), None, "its first button is scrolled away");
        for _ in 0..20 {
            menu.step(-1, window, anchor);
        }
        assert_eq!(menu.offset, 0.0);
        assert_eq!(menu.key_answer("1", window, anchor), Some(ListHit::Answer(PaneId(1), Answer::Choice(0))));
    }

    #[test]
    fn keys_act_only_on_what_is_wholly_on_screen() {
        let (size, anchor) = (LogicalSize::new(1200.0, 400.0), 1000.0);
        let held = crate::agent::grants::Held { rule: "the rule".into(), label: "Bash(x *)".into(), left: Duration::from_secs(600) };
        let rows: Vec<AgentRow> = (1..=8).map(|i| AgentRow { granted: Some(held.clone()), ..permission_waited(i, 20 - i) }).collect();
        let mut menu = NeedsYouMenu::new(list_items(&rows));
        menu.clamp_to_view(size, anchor);
        let top = menu.selected_pane().expect("the first card");
        assert_eq!(menu.key_answer("a", size, anchor), Some(ListHit::Answer(top, Answer::Allow)));
        // A few px at a time: A allows only while the selected card's Allow
        // button is wholly inside the list, and the selection is always a
        // card some of which shows.
        let mut moved_on = false;
        for _ in 0..300 {
            menu.scroll(1.0, size, anchor);
            let l = menu.layout(size, anchor);
            let at = menu.selected.expect("something shows");
            assert!(seen(&l, &menu.items, at), "the selection is seen, not a sliver, at {}", menu.offset);
            let card = l.items[at - l.first];
            // T takes back only a grant whose line shows whole.
            let ListItem::Row(selected) = &menu.items[at] else { panic!("a row") };
            let grant = Rect { y: row_parts(card, selected).byline_cy.expect("says the grant") - L::BYLINE_H / 2.0, h: L::BYLINE_H, ..card };
            assert_eq!(menu.key_answer("t", size, anchor).is_some(), whole(&l, grant), "at {}", menu.offset);
            let allow = l.buttons[at - l.first].expect("a permission card").allow;
            let whole = allow.y >= l.viewport.y - 0.01 && allow.y + allow.h <= l.viewport.y + l.viewport.h + 0.01;
            moved_on |= menu.selected_pane() != Some(top);
            assert_eq!(menu.key_answer("a", size, anchor).is_some(), whole, "at {}", menu.offset);
            // A click on what is cut off, above the list, is no click on it.
            if card.y < l.viewport.y - 2.0 && card.y + card.h > l.viewport.y + 2.0 {
                assert_eq!(list_hit(&l, &menu.items, card.x + 40.0, l.viewport.y - 1.0), None);
                assert!(list_hit(&l, &menu.items, card.x + 40.0, l.viewport.y + 1.0).is_some());
            }
        }
        assert!(moved_on, "the first card left, and the selection with it");
        // A window just short enough that the first card's title and grant
        // show but its Allow is cut at the foot: A waits, T works.
        let short = LogicalSize::new(1200.0, 270.0);
        let mut menu = NeedsYouMenu::new(list_items(&rows));
        menu.clamp_to_view(short, anchor);
        let l = menu.layout(short, anchor);
        let allow = l.buttons[1].expect("a permission card").allow;
        assert!(allow.y < l.viewport.y + l.viewport.h && allow.y + allow.h > l.viewport.y + l.viewport.h, "Allow is cut: {allow:?} {:?}", l.viewport);
        assert_eq!(menu.selected_pane(), Some(top), "its title shows");
        assert_eq!(menu.key_answer("a", short, anchor), None);
        assert_eq!(menu.key_answer("t", short, anchor), Some(ListHit::TakeBack(top, "the rule".into())));
        menu.step(1, short, anchor);
        assert_eq!(menu.key_answer("a", short, anchor), Some(ListHit::Answer(top, Answer::Allow)), "Down brings it in");
        // An answer half typed to a question that scrolls away is dropped.
        let questions: Vec<AgentRow> = (1..=6).map(|i| AgentRow { waiting_since: Some(std::time::Instant::now() - Duration::from_secs((20 - i) * 60)), ..question(i) }).collect();
        let mut menu = NeedsYouMenu::new(list_items(&questions));
        menu.clamp_to_view(size, anchor);
        let first = menu.selected_pane().unwrap();
        menu.start_typing(first);
        menu.scroll(1e6, size, anchor);
        assert_eq!(menu.typing(), None);
        assert_ne!(menu.selected_pane(), Some(first));
    }

    /// The reviewer's probe: scrolled until half a point of the first card
    /// is left, it is not seen, so nothing acts on it: not T, not Enter
    /// (the selection), not an answer half typed to it.
    #[test]
    fn half_a_point_of_a_card_is_not_seen() {
        let (size, anchor) = (LogicalSize::new(1200.0, 400.0), 1000.0);
        let held = crate::agent::grants::Held { rule: "the rule".into(), label: "Bash(x *)".into(), left: Duration::from_secs(600) };
        let rows: Vec<AgentRow> = (1..=8).map(|i| AgentRow { granted: Some(held.clone()), ..permission_waited(i, 20 - i) }).collect();
        let mut menu = NeedsYouMenu::new(list_items(&rows));
        menu.clamp_to_view(size, anchor);
        assert_eq!(menu.selected_pane(), Some(PaneId(1)));
        menu.start_typing(PaneId(1));
        let top = menu.layout(size, anchor);
        let card = top.items[1];
        // Its end, less half a point, scrolled up to the line above the list.
        menu.scroll(card.y - top.viewport.y + card.h - L::LINE_H - 0.5, size, anchor);
        let l = menu.layout(size, anchor);
        let sliver = l.items[0];
        assert!(matches!(&menu.items[l.first], ListItem::Row(r) if r.pane == PaneId(1)));
        assert!((sliver.y + sliver.h - l.viewport.y - 0.5).abs() < 0.01, "{sliver:?} {:?}", l.viewport);
        assert_ne!(menu.selected_pane(), Some(PaneId(1)));
        assert_ne!(menu.key_answer("t", size, anchor), Some(ListHit::TakeBack(PaneId(1), "the rule".into())));
        assert_eq!(menu.typing(), None);
    }

    /// Press Down (`dir` 1) or Up until nothing changes, calling `each`
    /// before every press. Down never scrolls up, nor Up down.
    fn walk(menu: &mut NeedsYouMenu, dir: i32, size: LogicalSize<f32>, anchor: f32, mut each: impl FnMut(&NeedsYouMenu)) {
        for _ in 0..200 {
            each(menu);
            let before = (menu.offset, menu.selected);
            menu.step(dir, size, anchor);
            let moved = menu.offset - before.0;
            assert!(moved * dir as f32 >= -0.01, "{} went the wrong way: {} to {} at {size:?}", if dir > 0 { "Down" } else { "Up" }, before.0, menu.offset);
            if (menu.offset, menu.selected) == before {
                return;
            }
        }
        panic!("the keys never settled");
    }

    /// The keys alone reach every button of a tall question, at the
    /// heights the reviewer tried: a list just tall enough for a four-line
    /// option, with the plan section and without it. Up always comes back
    /// to the very top, heading and all.
    #[test]
    fn down_and_up_walk_every_button_of_a_tall_card_into_view() {
        for (height, with) in [(230.0, false), (243.0, false), (256.0, false), (278.0, false), (300.0, true), (307.0, true), (365.0, true)] {
            for n in 1..=4 {
                let items = card_with_long_options(n);
                let items = if with { with_plan(items, Some(plan())) } else { items };
                let (size, anchor) = (LogicalSize::new(1002.0, height), 1000.0);
                let ListItem::Row(asked) = items[1].clone() else { panic!("a heading, then the card") };
                let mut menu = NeedsYouMenu::opened(items.clone(), size, anchor);
                for dir in [1, -1] {
                    let mut reached = vec![false; n + 2];
                    walk(&mut menu, dir, size, anchor, |menu| {
                        assert_eq!(menu.selected_pane(), Some(PaneId(1)), "{height} {n} {dir} at {}", menu.offset);
                        let l = menu.layout(size, anchor);
                        for (b, r) in l.choices[1 - l.first].iter().enumerate() {
                            // Its number answers it, the first time it shows whole.
                            if whole(&l, *r) && !reached[b] {
                                reached[b] = true;
                                assert_eq!(menu.key_answer(&(b + 1).to_string(), size, anchor), choice_hit(&asked, b));
                            }
                        }
                    });
                    assert!(reached.iter().all(|&r| r), "{height} with plan {with}, {n} long, dir {dir}: {reached:?}");
                }
                assert_eq!(menu.offset, 0.0, "{height} with plan {with}, {n} long: Up comes back to the top");
            }
        }
        // A list just 2 pt too long: Up from its end shows the heading again.
        let items = list_items(&[permission(1), permission(2)]);
        // Keep this fixture in the compact heading and single-column layout.
        let total = dropdown_layout(LogicalSize::new(800.0, 490.0), 800.0, &items).viewport.h;
        let size = LogicalSize::new(800.0, total - 2.0 + L::GAP_BOTTOM + StripMetrics::HEIGHT + L::GAP_TOP + 2.0 * L::PAD);
        let mut menu = NeedsYouMenu::opened(items, size, 1000.0);
        walk(&mut menu, 1, size, 1000.0, |_| {});
        assert!(menu.offset > 0.0);
        walk(&mut menu, -1, size, 1000.0, |_| {});
        assert_eq!(menu.offset, 0.0);
    }

    /// Tall permission cards, as the reviewer had them.
    fn tall_permissions(n: u64) -> Vec<ListItem> {
        let rows: Vec<AgentRow> = (1..=n)
            .map(|i| AgentRow {
                task: Some("Tidy the module".into()),
                detail: Some(format!("Bash: {}", "cargo test --workspace ".repeat(8))),
                always: Some("Bash(cargo test *)".into()),
                hour: true,
                ..permission_waited(i, 30 - i)
            })
            .collect();
        list_items(&rows)
    }

    /// The reviewer's repro: scrolled by the wheel into the middle of a
    /// card, where nothing is seen and so nothing selected, Down went back
    /// to the first card. From wherever the wheel left the list, Down goes
    /// on down to the last card's last button, and Up on up to the top.
    #[test]
    fn with_nothing_selected_the_keys_go_on_from_where_the_list_is() {
        let (size, anchor) = (LogicalSize::new(1002.0, 300.0), 1000.0);
        let items = tall_permissions(6);
        let max = {
            let mut menu = NeedsYouMenu::new(items.clone());
            menu.scroll(1e6, size, anchor);
            menu.offset
        };
        let mut none_seen = false;
        let mut at = 0.0;
        while at <= max {
            let mut menu = NeedsYouMenu::opened(items.clone(), size, anchor);
            menu.scroll(at, size, anchor);
            none_seen |= menu.selected.is_none();
            walk(&mut menu, 1, size, anchor, |_| {});
            let l = menu.layout(size, anchor);
            assert_eq!(menu.selected_pane(), Some(PaneId(6)), "from {at}");
            let last = l.buttons[l.items.len() - 1].expect("a permission card");
            assert!(whole(&l, last.allow) && whole(&l, last.deny), "from {at}: the last buttons show");
            let mut menu = NeedsYouMenu::opened(items.clone(), size, anchor);
            menu.scroll(at, size, anchor);
            walk(&mut menu, -1, size, anchor, |_| {});
            assert_eq!((menu.offset, menu.selected_pane()), (0.0, Some(PaneId(1))), "from {at}");
            at += 13.0;
        }
        assert!(none_seen, "the walk passed places where nothing is seen");
        // Short windows with the plan section, where little or nothing fits:
        // the keys never run back the other way.
        let items = with_plan(list_items(&(1..=5).map(|i| permission_waited(i, 20 - i)).collect::<Vec<_>>()), Some(plan()));
        for height in (200..=259).step_by(3) {
            let size = LogicalSize::new(1002.0, height as f32);
            for start in [0.0, 30.0, 59.0, 71.0, 140.0, 1e6] {
                for dir in [1, -1] {
                    let mut menu = NeedsYouMenu::opened(items.clone(), size, anchor);
                    menu.scroll(start, size, anchor);
                    walk(&mut menu, dir, size, anchor, |_| {});
                }
            }
        }
    }

    /// Opened in a window too short to show its first card, nothing is
    /// selected: Enter goes nowhere it cannot be seen.
    #[test]
    fn opening_the_list_selects_only_what_is_seen() {
        let items = list_items(&[permission(1), permission(2)]);
        let menu = NeedsYouMenu::opened(items.clone(), LogicalSize::new(1200.0, 100.0), 1000.0);
        assert_eq!(menu.selected_pane(), None);
        let menu = NeedsYouMenu::opened(items, LogicalSize::new(1200.0, 800.0), 1000.0);
        assert_eq!(menu.selected_pane(), Some(PaneId(1)));
    }

    /// However short the room, the lines over the list never overprint
    /// each other, and the list never has less than no room.
    #[test]
    fn a_tiny_room_keeps_its_lines_apart() {
        let items = with_plan(tall_permissions(5), Some(plan()));
        for height in (60..=300).step_by(4) {
            let size = LogicalSize::new(1002.0, height as f32);
            for offset in [0.0, 1.0, 40.0, 300.0, 1e6] {
                let l = dropdown_layout_at(size, 1000.0, &items, offset);
                assert!(l.viewport.h >= 0.0, "{height} {offset}: {:?}", l.viewport);
                if let (Some(above), Some(footer)) = (l.above, l.footer) {
                    assert!(above.y + above.h <= footer.y + 0.01, "{height} {offset}: {above:?} over {footer:?}");
                }
            }
        }
    }

    /// Scrolling a little from the top moves everything up by just that,
    /// never down; the line above comes with something to count.
    #[test]
    fn a_small_scroll_moves_the_list_up_by_just_that() {
        let rows: Vec<AgentRow> = (1..=12).map(|i| AgentRow { ask: Some("Which way?".into()), ..row(i, Status::Waiting, 20 - i) }).collect();
        let (size, anchor) = (LogicalSize::new(1200.0, 400.0), 1000.0);
        let mut menu = NeedsYouMenu::new(list_items(&rows));
        let mut before = menu.layout(size, anchor);
        assert!(before.above.is_none());
        let panel = before.panel;
        // A little scrolled: the heading has gone under the line, the first
        // card's title still shows whole, so no agents are above.
        menu.scroll(3.0, size, anchor);
        let l = menu.layout(size, anchor);
        let ListItem::Row(first) = &menu.items[1] else { panic!("a heading, then a card") };
        assert!(whole(&l, title_line(l.items[1 - l.first], first)));
        assert_eq!(l.above_count, 0, "only the heading");
        menu.scroll(-3.0, size, anchor);
        for _ in 0..40 {
            menu.scroll(3.0, size, anchor);
            let after = menu.layout(size, anchor);
            for i in after.first..after.first + after.items.len() {
                if (before.first..before.first + before.items.len()).contains(&i) {
                    let moved = before.items[i - before.first].y - after.items[i - after.first].y;
                    assert!((moved - 3.0).abs() < 0.01, "item {i} moved {moved} at {}", menu.offset);
                }
            }
            assert!(after.above.is_some(), "keep a scroll cue when only a heading is above");
            assert_eq!(after.panel, panel, "the panel keeps its size");
            before = after;
        }
    }

    #[test]
    fn a_tick_several_question_adds_done() {
        let mut row = question(1);
        row.ticked = Some(vec![true, false, false]);
        let items = list_items(&[row]);
        let l = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1000.0, &items);
        let choices = &l.choices[1];
        assert_eq!(choices.len(), 5, "three options, Done, Other");
        let plain = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1000.0, &list_items(&[question(1)]));
        assert_eq!(l.items[1].h, plain.items[1].h + L::CHOICE_STEP, "a button taller");
        let at = |n: usize| list_hit(&l, &items, choices[n].centre().0, choices[n].centre().1);
        assert_eq!((at(0), at(3), at(4)), (Some(ListHit::Answer(PaneId(1), Answer::Choice(0))), Some(ListHit::Answer(PaneId(1), Answer::Done)), Some(ListHit::Type(PaneId(1)))));
        let menu = NeedsYouMenu::new(items.clone());
        assert_eq!((menu.key_roomy("3"), menu.key_roomy("4"), menu.key_roomy("5"), menu.key_roomy("6")), (at(2), at(3), at(4), None));
    }

    #[test]
    fn a_permission_row_gets_allow_and_deny() {
        let items = list_items(&[permission(1), row(2, Status::Waiting, 5), row(3, Status::Working, 0)]);
        let l = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1000.0, &items);
        assert_eq!(l.panel.w, 1200.0);
        assert_eq!(l.buttons.len(), l.items.len());
        let with: Vec<usize> = (0..l.items.len()).filter(|&i| l.buttons[i].is_some()).collect();
        assert_eq!(with.len(), 1, "only the permission row");
        let i = with[0];
        assert!(matches!(&items[i], ListItem::Row(r) if r.pane == PaneId(1)));
        let (row_rect, answer) = (l.items[i], l.buttons[i].unwrap());
        let asked = row_parts(row_rect, &permission(1)).ask.last().unwrap().0;
        for b in [answer.allow, answer.deny] {
            assert!(b.x >= row_rect.x && b.right() <= row_rect.right());
            assert!(b.y > asked && b.y + b.h <= row_rect.y + row_rect.h);
        }
        assert!(answer.allow.right() <= answer.deny.x, "side by side, Allow first");
    }

    #[test]
    fn always_is_a_third_button_only_when_there_is_something_to_grant() {
        let mut lasting = permission(1);
        lasting.always = Some("Bash(npm test *)".into());
        let items = list_items(&[lasting.clone()]);
        let l = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1000.0, &items);
        let b = l.buttons[1].unwrap();
        let always = b.always.expect("offered");
        assert!(b.allow.right() <= always.x && always.right() <= b.deny.x, "Allow, Always allow, Deny");
        assert!(b.deny.right() <= l.items[1].right());
        let (x, y) = always.centre();
        assert_eq!(list_hit(&l, &items, x, y), Some(ListHit::Answer(PaneId(1), Answer::Always)));
        // The row says what always would cover: a line taller.
        let plain = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1000.0, &list_items(&[permission(1)]));
        assert_eq!(plain.buttons[1].unwrap().always, None);
        assert!(l.items[1].h > plain.items[1].h);
        // And `s` picks it, between `a` and `d`.
        let menu = NeedsYouMenu::new(items);
        assert_eq!(menu.key_roomy("s"), Some(ListHit::Answer(PaneId(1), Answer::Always)));
        assert_eq!(NeedsYouMenu::new(list_items(&[permission(1)])).key_roomy("s"), None);
    }

    #[test]
    fn t_takes_back_what_a_row_is_allowed_for_the_hour() {
        // Asking or at work: either way, only when it holds a grant.
        // The very grant the row shows, by its whole rule (not whichever
        // ends soonest by the time the key is pressed).
        let shown = crate::agent::grants::Held { rule: "the whole rule".into(), label: "Bash(npm test *)".into(), left: std::time::Duration::from_secs(52 * 60) };
        let mut asking = permission(1);
        asking.granted = Some(shown.clone());
        let mut working = row(2, Status::Working, 0);
        working.granted = Some(shown);
        for (r, pane) in [(asking, PaneId(1)), (working, PaneId(2))] {
            let menu = NeedsYouMenu::new(list_items(&[r]));
            assert_eq!(menu.key_roomy("t"), Some(ListHit::TakeBack(pane, "the whole rule".into())));
            assert_eq!(menu.key_roomy("T"), Some(ListHit::TakeBack(pane, "the whole rule".into())));
        }
        assert_eq!(NeedsYouMenu::new(list_items(&[permission(1)])).key_roomy("t"), None);
    }

    #[test]
    fn a_lasting_yes_can_be_for_an_hour_instead() {
        let mut lasting = permission(1);
        lasting.always = Some("Bash(npm test *)".into());
        lasting.hour = true;
        // A folder, or a rule too long to match on: always, but not an hour.
        let mut folder = lasting.clone();
        folder.always = Some("access to /tmp/x".into());
        folder.hour = false;
        let only = list_items(&[folder]);
        let b = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1000.0, &only).buttons[1].unwrap();
        assert_eq!(b.hour, None);
        let always = b.always.expect("still offered");
        assert!(b.allow.right() <= always.x && always.right() <= b.deny.x, "Allow, Always allow, Deny");
        let menu = NeedsYouMenu::new(only);
        assert_eq!((menu.key_roomy("h"), menu.key_roomy("s")), (None, Some(ListHit::Answer(PaneId(1), Answer::Always))));
        let items = list_items(&[lasting]);
        let l = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1000.0, &items);
        let b = l.buttons[1].unwrap();
        let (hour, always) = (b.hour.expect("offered with always"), b.always.unwrap());
        // Allow, For 1 hour, Always allow, Deny: in a row, inside the card.
        assert!(b.allow.right() <= hour.x && hour.right() <= always.x && always.right() <= b.deny.x);
        assert!(b.deny.right() <= l.items[1].right() - L::TEXT_RIGHT);
        let (x, y) = hour.centre();
        assert_eq!(list_hit(&l, &items, x, y), Some(ListHit::Answer(PaneId(1), Answer::ForNow)));
        assert_eq!(NeedsYouMenu::new(items).key_roomy("h"), Some(ListHit::Answer(PaneId(1), Answer::ForNow)));
        // Nothing to scope it to: not offered.
        let plain = list_items(&[permission(1)]);
        assert_eq!(dropdown_layout(LogicalSize::new(1200.0, 800.0), 1000.0, &plain).buttons[1].unwrap().hour, None);
        assert_eq!(NeedsYouMenu::new(plain).key_roomy("h"), None);
        // To the agent it is a yes like any other.
        assert_eq!(Answer::ForNow.word(), Some("allow"));
    }

    #[test]
    fn the_budget_balance_sits_with_claude_in_both_layouts() {
        use crate::agent::usage::{Usage, Limit, Period, SpendLimit, account_view};
        let claude = Usage {
            spend_limit: Some(SpendLimit {
                period: Some(Period::Monthly), used_percentage: 107.5, resets_at: 100,
                used_usd: Some(1075.0), limit_usd: Some(1000.0),
            }), ..Usage::default()
        };
        let codex = Usage { five_hour: Some(Limit { used_pct: 10, resets_at: None }), ..Usage::default() };
        let view = account_view(Some(&claude), Some(&codex), &[], 1).unwrap();
        assert!(view.spend().unwrap().contains("$75 over"));
        for w in [520.0, 1200.0] {
            let rect = Rect { x: 0.0, y: 0.0, w, h: plan_height(&view, w) };
            let p = plan_parts(rect, &view);
            let (cap, cx, dollars) = (&p.rows[0], &p.rows[1], &p.rows[2]);
            assert_eq!(cap.track.w, cap.fill.w);
            assert_eq!(dollars.line.x, cap.line.x);
            assert_eq!(dollars.line.y, cap.line.y + cap.line.h);
            assert!(cx.line.x > cap.line.x || cx.line.y >= dollars.line.y + dollars.line.h);
        }
    }

    #[test]
    fn filtering_sessions_preserves_usage_even_with_no_changed_cards() {
        let items = with_plan(Vec::new(), Some(plan()));
        let mut menu = NeedsYouMenu::new(items.clone());
        menu.show_changes(true);
        assert_eq!(menu.filtered(items.clone()), items);
        assert_eq!(menu.change_count, 0);
    }

    #[test]
    fn the_plan_line_closes_the_list_and_is_not_a_row() {
        let items = with_plan(list_items(&[row(1, Status::Waiting, 1)]), Some(plan()));
        assert_eq!(items.last(), Some(&ListItem::Plan(plan())));
        assert_eq!(with_plan(list_items(&[]), None), Vec::new());
        let l = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1000.0, &items);
        let last = l.plan.expect("laid out");
        assert_eq!(last.h, L::PLAN_TOP + L::HEADER_H + 2.0 * L::PLAN_ROW_H, "a heading and a row for each meter");
        let parts = plan_parts(last, &plan());
        assert_eq!(parts.rows.len(), 2);
        assert!(parts.divider.y < parts.header.y && parts.header.y + parts.header.h <= parts.rows[0].line.y);
        let (five, week) = (&parts.rows[0], &parts.rows[1]);
        assert!(five.line.y + five.line.h <= week.line.y && week.line.y + week.line.h <= last.y + last.h + 0.01);
        // 70% and 2% of the same track (never so thin it vanishes).
        assert_eq!(five.track, Rect { y: five.track.y, ..week.track });
        assert!((five.fill.w - five.track.w * 0.7).abs() < 0.01);
        assert!(week.fill.w >= L::METER_H && week.fill.w < five.track.w * 0.1);
        // Spend is one line under its heading.
        let spend = PlanView::Spend("3 sessions, $12.40".into());
        let l2 = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1000.0, &with_plan(Vec::new(), Some(spend.clone())));
        assert_eq!(l2.plan.unwrap().h, L::PLAN_TOP + L::HEADER_H + L::PLAN_ROW_H);
        assert_eq!(plan_parts(l2.plan.unwrap(), &spend).rows.len(), 1);
        assert_eq!(l.items.len(), items.len() - 1, "apart from the rows");
        assert!(last.y >= l.items.last().unwrap().y + l.items.last().unwrap().h && last.y + last.h <= l.panel.y + l.panel.h);
        assert_eq!(list_hit(&l, &items, last.x + 5.0, last.y + 5.0), None);
        // When the rows don't all fit, it is the rows that give way.
        let many: Vec<AgentRow> = (1..=12).map(|i| row(i, Status::Waiting, i)).collect();
        let items = with_plan(list_items(&many), Some(plan()));
        let l = dropdown_layout(LogicalSize::new(1200.0, 400.0), 1000.0, &items);
        assert!(l.hidden > 0);
        let (footer, section) = (l.footer.expect("+N more"), l.plan.expect("still there"));
        assert!(footer.y + footer.h <= section.y && section.y + section.h <= 400.0 - L::GAP_BOTTOM);
        assert_eq!(l.hidden + l.items.len(), items.len() - 1, "the plan line is not one of the hidden");
        let mut menu = NeedsYouMenu::new(with_plan(list_items(&[row(1, Status::Waiting, 1)]), Some(plan())));
        menu.move_selection(5);
        assert_eq!(menu.selected_pane(), Some(PaneId(1)), "the selection never lands on it");
    }

    #[test]
    fn a_and_d_answer_the_selected_permission_row() {
        let mut menu = NeedsYouMenu::new(list_items(&[permission(1), row(2, Status::Waiting, 0)]));
        // Longest wait first: pane 1 (a minute) is selected.
        assert_eq!(menu.selected_pane(), Some(PaneId(1)));
        assert_eq!(menu.key_roomy("a"), Some(ListHit::Answer(PaneId(1), Answer::Allow)));
        assert_eq!(menu.key_roomy("D"), Some(ListHit::Answer(PaneId(1), Answer::Deny)));
        assert_eq!(menu.key_roomy("x"), None);
        menu.move_selection(1);
        assert_eq!(menu.key_roomy("a"), None, "not a permission request");
    }

    #[test]
    fn clicks_on_the_buttons_answer_and_elsewhere_jump() {
        let items = list_items(&[permission(1)]);
        let l = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1000.0, &items);
        let i = (0..l.items.len()).find(|&i| l.buttons[i].is_some()).unwrap();
        let answer = l.buttons[i].unwrap();
        let (ax, ay) = answer.allow.centre();
        let (dx, dy) = answer.deny.centre();
        assert_eq!(list_hit(&l, &items, ax, ay), Some(ListHit::Answer(PaneId(1), Answer::Allow)));
        assert_eq!(list_hit(&l, &items, dx, dy), Some(ListHit::Answer(PaneId(1), Answer::Deny)));
        let top = l.items[i];
        assert_eq!(list_hit(&l, &items, top.x + 20.0, top.y + 10.0), Some(ListHit::Jump(PaneId(1))));
        assert_eq!(list_hit(&l, &items, l.items[0].x + 5.0, l.items[0].y + 5.0), None, "a header");
    }

    fn sample() -> Vec<AgentRow> {
        vec![
            row(1, Status::Idle, 0),
            row(2, Status::Waiting, 2),
            row(3, Status::Working, 0),
            row(4, Status::Shell, 0),
            row(5, Status::Waiting, 6),
        ]
    }

    #[test]
    fn groups_needs_you_then_working_and_hides_idle_and_shells() {
        let rows = sample();
        let items = list_items(&rows);
        assert_eq!(
            items,
            [
                ListItem::Header("NEEDS YOU"),
                ListItem::Row(rows[4].clone()),
                ListItem::Row(rows[1].clone()),
                ListItem::Header("WORKING"),
                ListItem::Row(rows[2].clone()),
            ]
        );
        assert_eq!(list_items(&[row(1, Status::Idle, 0)]), []);
        assert_eq!(list_items(&[row(3, Status::Working, 0)])[0], ListItem::Header("WORKING"));
    }

    #[test]
    fn waited_format() {
        assert_eq!(format_waited(Duration::from_secs(20)), "now");
        assert_eq!(format_waited(Duration::from_secs(6 * 60 + 5)), "6m");
        assert_eq!(format_waited(Duration::from_secs(64 * 60)), "1h 4m");
    }

    #[test]
    fn selection_moves_over_rows_only() {
        let mut menu = NeedsYouMenu::new(list_items(&sample()));
        assert_eq!(menu.selected_pane(), Some(PaneId(5)));
        menu.move_selection(-1);
        assert_eq!(menu.selected_pane(), Some(PaneId(5)), "stops at the top");
        menu.move_selection(1);
        assert_eq!(menu.selected_pane(), Some(PaneId(2)));
        menu.move_selection(1);
        assert_eq!(menu.selected_pane(), Some(PaneId(3)), "skips the WORKING header");
        menu.move_selection(1);
        assert_eq!(menu.selected_pane(), Some(PaneId(3)), "stops at the bottom");
        assert_eq!(NeedsYouMenu::new(Vec::new()).selected_pane(), None);
    }

    #[test]
    fn selection_survives_a_refresh() {
        let mut menu = NeedsYouMenu::new(list_items(&sample()));
        menu.move_selection(1);
        // Pane 5 was answered: pane 2 moves up a row and stays selected.
        let mut rows = sample();
        rows.remove(4);
        menu.set_items(list_items(&rows));
        assert_eq!(menu.selected_pane(), Some(PaneId(2)));
        // The selected pane goes too: the first row takes over.
        menu.set_items(list_items(&[row(3, Status::Working, 0)]));
        assert_eq!(menu.selected_pane(), Some(PaneId(3)));
    }

    #[test]
    fn panel_spans_the_window_and_hides_what_does_not_fit() {
        let items = list_items(&sample());
        let l = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1190.0, &items);
        assert_eq!(l.panel.x, 0.0);
        assert_eq!(l.panel.y, StripMetrics::HEIGHT + L::GAP_TOP);
        assert_eq!(l.panel.w, 1200.0);
        assert_eq!((l.items.len(), l.hidden, l.footer), (5, 0, None));
        assert_eq!((l.items[3].h, l.items[4].h), (L::HEADER_H, L::COMPACT_H));
        assert_eq!((l.items[0].y, l.panel.y + l.panel.h), (l.panel.y + L::PAD, 800.0));

        let many: Vec<AgentRow> = (0..12).map(|i| row(i, Status::Waiting, i)).collect();
        let l = dropdown_layout(LogicalSize::new(1200.0, 300.0), 1190.0, &list_items(&many));
        assert!(l.hidden > 0);
        assert_eq!(l.items.len() + l.hidden, 13);
        assert!(l.footer.is_some());
        assert!(l.panel.y + l.panel.h <= 300.0 - L::GAP_BOTTOM);
    }

    #[test]
    fn a_list_too_long_for_the_window_scrolls_by_pixels() {
        let rows: Vec<AgentRow> = (1..=12).map(|i| AgentRow { ask: Some("Which way?".into()), ..row(i, Status::Waiting, 20 - i) }).collect();
        let (size, anchor) = (LogicalSize::new(1200.0, 400.0), 1000.0);
        let mut menu = NeedsYouMenu::new(list_items(&rows));
        let l = menu.layout(size, anchor);
        assert!(l.hidden > 0 && l.more_below && l.above.is_none() && l.first == 0 && !l.items.is_empty());
        assert!(l.footer.expect("+N more").y >= l.viewport.y + l.viewport.h, "under the list, not over it");
        // Stepping down past the last card shown brings the next wholly into view.
        for _ in 0..11 {
            menu.step(1, size, anchor);
            let (l, picked) = (menu.layout(size, anchor), menu.selected.unwrap());
            let card = l.items[picked - l.first];
            assert!(card.y >= l.viewport.y - 0.01 && card.y + card.h <= l.viewport.y + l.viewport.h + 0.01, "the selected card is shown whole");
            assert!(l.panel.y + l.panel.h <= 400.0 - L::GAP_BOTTOM);
        }
        let l = menu.layout(size, anchor);
        assert!(menu.offset > 0.0 && l.hidden == 0 && !l.more_below);
        let above = l.above.expect("says how many are above");
        assert!(above.y + above.h <= l.viewport.y);
        // A click lands on the card drawn under it.
        let last = *l.items.last().unwrap();
        assert_eq!(list_hit(&l, &menu.items, last.x + 40.0, last.y + 5.0), Some(ListHit::Jump(PaneId(12))));
        // And back up, to the very top, heading and all.
        for _ in 0..11 {
            menu.step(-1, size, anchor);
        }
        assert_eq!(menu.offset, 0.0);
        // The wheel moves it by pixels: what shows moves up just that far.
        menu.scroll(40.0, size, anchor);
        let a = menu.layout(size, anchor);
        menu.scroll(10.0, size, anchor);
        let b = menu.layout(size, anchor);
        assert_eq!(menu.offset, 50.0);
        let i = b.first + 1;
        assert!((a.items[i - a.first].y - b.items[i - b.first].y - 10.0).abs() < 0.01);
        // Never past either end: the last card ends where the list does.
        menu.scroll(1e6, size, anchor);
        let l = menu.layout(size, anchor);
        let last = *l.items.last().unwrap();
        assert!((last.y + last.h - (l.viewport.y + l.viewport.h)).abs() < 0.01, "{last:?} {:?}", l.viewport);
        // Nothing more to say under it: no line, and no blank room for one.
        assert_eq!(l.footer, None);
        assert!((last.y + last.h + L::PAD - (l.panel.y + l.panel.h)).abs() < 0.01, "{last:?} {:?}", l.panel);
        menu.scroll(-1e6, size, anchor);
        assert_eq!(menu.offset, 0.0);
        // Fewer cards than it had scrolled past: back in range.
        menu.scroll(1e6, size, anchor);
        menu.set_items(list_items(&rows[..2]));
        menu.clamp_to_view(size, anchor);
        assert_eq!(menu.offset, 0.0);
        assert_eq!(dropdown_layout_at(size, anchor, &menu.items, 500.0), dropdown_layout(size, anchor, &menu.items), "a layout scrolled too far is in range too");
    }

    #[test]
    fn empty_dropdown_is_one_line() {
        let l = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1190.0, &[]);
        assert!(l.items.is_empty() && l.footer.is_some());
        let working = list_items(&[row(4, Status::Working, 0)]);
        let activity = dropdown_layout(LogicalSize::new(1200.0, 800.0), 1190.0, &working);
        assert_eq!(l.filters(&[]), activity.filters(&working), "the filter stays under the pointer");
    }

    #[test]
    fn dropdown_stays_inside_a_narrow_window() {
        let l = dropdown_layout(LogicalSize::new(300.0, 800.0), 290.0, &[]);
        assert!(l.panel.x >= 0.0);
    }
}
