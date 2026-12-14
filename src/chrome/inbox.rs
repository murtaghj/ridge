//! Non-blocking updates share the Needs You viewport, never its approval controls.
use super::{
    needs_you::{LastLook, ListItem, format_waited, list_items},
    strip::Rect,
};
use crate::{
    agent::{
        board::AgentRow,
        inbox::{self, Inbox, Kind, Record},
        memory::{Edit, Project},
        status::{Mark, Status},
    },
    pane::PaneId,
};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    All,
    Decisions,
    Incidents,
    History,
    Memory,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Nav {
    pub decisions: usize,
    pub incidents: usize,
    pub unsaved: bool,
    pub overflow: bool,
    pub empty: bool,
    pub memory: bool,
}

impl Nav {
    pub fn tabs(&self, r: Rect) -> Vec<(View, String, Rect)> {
        let narrow = r.w < 846.0;
        let tiny = r.w < 357.0;
        let mut x = r.x + if narrow { 0.0 } else { 146.0 };
        let mut out = Vec::new();
        for (view, label, count, width) in [
            (View::All, "All", 0, 54.0),
            (View::Decisions, "Decisions", self.decisions, 115.0),
            (View::Incidents, "Incidents", self.incidents, 114.0),
            (View::History, "History", 0, 86.0),
            (View::Memory, "Memory", 0, 92.0),
        ] {
            let w = if narrow { width * (r.w / 461.0).min(1.0) } else { width };
            let text = if tiny {
                match view {
                    View::Decisions => "Decide",
                    View::Incidents => "Issues",
                    View::History => "Log",
                    View::Memory => "Kept",
                    View::All => "All",
                }
                .into()
            } else if count > 0 && w >= 99.0 {
                format!("{label}  {count}")
            } else {
                label.into()
            };
            out.push((
                view,
                text,
                Rect {
                    x,
                    w,
                    y: r.y + if narrow { 42.0 } else { 10.0 },
                    h: 32.0,
                },
            ));
            x += w;
        }
        out
    }
    pub fn height(&self, w: f32) -> f32 {
        (if w < 846.0 { 86.0 } else { 58.0 }) + if self.unsaved { 28.0 } else { 0.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub record: Option<Record>,
    pub memory: Option<(u64, Edit)>,
    pub pane: Option<PaneId>,
    pub session: String,
    pub title: String,
    pub message: String,
    pub context: String,
    pub at: u64,
    pub update: Option<u64>,
    pub direct: bool,
    pub background: String,
    pub lines: Vec<String>,
    pub subject_lines: usize,
    pub measured: (u32, u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Draft,
    Pin,
    Acknowledge,
    Resolve,
    Record,
    Reply,
    Reopen,
    Inspect,
    Keep,
    Replace,
    Retire,
    Manage,
    Enable,
    Disable,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Draft => "Draft reply",
            Self::Pin => "Pin decision",
            Self::Open => "Open tab",
            Self::Reply => "Reply",
            Self::Record => "Record answer",
            Self::Resolve => "Resolve",
            Self::Acknowledge => "Acknowledge",
            Self::Reopen => "Reopen",
            Self::Inspect => "Read",
            Self::Keep => "Keep for project",
            Self::Replace => "Replace",
            Self::Retire => "Retire",
            Self::Manage => "Manage saved",
            Self::Enable => "Turn on",
            Self::Disable => "Turn off",
        }
    }
}

impl Card {
    pub fn stamp(&self) -> ((bool, u64), u64) {
        if self.record.is_none()
            && let Some((rev, edit)) = &self.memory
        {
            let key = match edit {
                Edit::Global(_) => u64::MAX,
                Edit::Project(..) => u64::MAX - 1,
                Edit::Replace(id, _) | Edit::Retire(id, _) => (u64::MAX - 2).saturating_sub(*id),
                _ => 0,
            };
            return ((false, key), *rev);
        }
        self.record
            .as_ref()
            .map_or(((false, self.update.unwrap_or_default()), 1), |r| {
                ((true, r.id), r.version)
            })
    }

    pub fn matches(&self, view: View) -> bool {
        let Some(record) = &self.record else {
            return view == View::All;
        };
        if view == View::History {
            return record.outcome.is_some();
        }
        record.outcome.is_none()
            && match view {
                View::All => true,
                View::Decisions => record.kind == Kind::Decision,
                View::Incidents => record.kind == Kind::Incident,
                View::History | View::Memory => false,
            }
    }

    pub fn age(&self) -> String {
        let d = Duration::from_secs(inbox::now().saturating_sub(self.at));
        if d.as_secs() >= 86400 {
            return format!("{}d ago", d.as_secs() / 86400);
        }
        if d.as_secs() < 60 {
            return "now".into();
        }
        format!("{} ago", format_waited(d))
    }

    pub fn label(&self) -> String {
        let Some(e) = &self.record else {
            return match &self.memory {
                Some((_, Edit::Global(_))) => "All projects",
                Some((_, Edit::Project(..))) => "This project",
                Some(_) => "Kept decision",
                None => "Idle",
            }
            .into();
        };
        match e.kind {
            Kind::Decision if e.outcome.is_some() => "Decision recorded".into(),
            Kind::Decision => "Decision".into(),
            Kind::Incident => {
                let state = if e.outcome.is_some() {
                    "Resolved"
                } else if e.acknowledged.is_some() {
                    "Acknowledged"
                } else {
                    "Incident"
                };
                if e.count > 1 {
                    format!("{state}  ×{}", e.count)
                } else {
                    state.into()
                }
            }
        }
    }

    pub fn actions(&self, rect: Rect) -> Vec<(Action, Rect)> {
        use Action::*;
        let mut buttons = Vec::new();
        match self.record.as_ref() {
            None if self.memory.is_some() => match &self.memory.as_ref().unwrap().1 {
                Edit::Global(on) | Edit::Project(_, on) => {
                    buttons.push(if *on { Enable } else { Disable });
                    if matches!(self.memory, Some((_, Edit::Global(_)))) {
                        buttons.push(Manage)
                    }
                }
                Edit::Retire(..) => buttons.push(Retire),
                Edit::Replace(..) => buttons.extend([Replace, Retire]),
                _ => {}
            },
            Some(r) if r.outcome.is_some() => {
                if self.memory.is_some() {
                    buttons.push(Keep);
                }
                buttons.push(Reopen);
            }
            Some(r) if r.kind == Kind::Incident => {
                if r.acknowledged.is_none() {
                    buttons.push(Acknowledge);
                }
                buttons.push(Resolve);
            }
            r => {
                if self.direct {
                    buttons.push(Reply);
                } else if self.pane.is_some() {
                    buttons.push(Draft);
                }
                buttons.push(if r.is_some() { Record } else { Pin });
            }
        }
        if self.pane.is_some() {
            buttons.push(Open);
        }
        let compact = rect.w < 370.0;
        let mut x = rect.x + if compact { 8.0 } else { 18.0 };
        let mut out = Vec::new();
        let count = buttons.len() as f32;
        for action in buttons {
            let w = if compact {
                (rect.w - 16.0 - 6.0 * (count - 1.0)) / count
            } else {
                match action {
                    Acknowledge | Record => 132.0_f32,
                    Pin => 116.0,
                    Keep | Manage => 150.0,
                    Draft => 108.0,
                    Open => 94.0,
                    _ => 82.0,
                }
            }
            .min((rect.right() - x - 8.0).max(0.0));
            if w < 63.0 {
                break;
            }
            out.push((
                action,
                Rect {
                    x,
                    y: rect.y + rect.h - 48.0,
                    w,
                    h: 32.0,
                },
            ));
            x += w + if compact { 6.0 } else { 8.0 };
        }
        out
    }

    pub fn action_label(action: Action, w: f32) -> &'static str {
        match action {
            Action::Acknowledge if w < 119.0 => "Ack",
            Action::Record if w < 124.0 => "Record",
            Action::Draft if w < 104.0 => "Draft",
            Action::Open if w < 90.0 => "Open",
            Action::Pin if w < 110.0 => "Pin",
            Action::Keep if w < 142.0 => "Keep",
            Action::Manage if w < 137.0 => "Manage",
            _ => action.label(),
        }
    }

    pub fn height(&self) -> f32 {
        111.0 + 21.0 * self.lines.len().max(1) as f32 + if self.background.is_empty() { 0.0 } else { 25.0 }
    }

    pub fn body(&self) -> String {
        if self.context.is_empty() || self.context == self.message {
            self.message.clone()
        } else {
            format!("{}   {}", self.message, self.context)
        }
    }
}

/// A decision keeps its own identity even as newer turns arrive. Offer
/// direct delivery only while the turn that asked it is still current.
pub fn items(rows: &[AgentRow], inbox: &Inbox) -> Vec<ListItem> {
    let mut nav = Nav {
        unsaved: inbox.unsaved || inbox.overflow,
        overflow: inbox.overflow,
        ..Nav::default()
    };
    let mut cards = Vec::new();
    let mut live = Vec::new();
    let mut covered = Vec::new();
    let mut live_by_key = std::collections::HashMap::new();
    for row in rows {
        live_by_key
            .entry(inbox::key(row))
            .and_modify(|r| *r = None)
            .or_insert(Some(row));
    }
    let mut entries: Vec<_> = inbox.records().iter().collect();
    entries.sort_by_key(|e| std::cmp::Reverse((e.at, e.resolution, e.id)));
    for record in entries {
        if record.outcome.is_none() {
            match record.kind {
                Kind::Decision => nav.decisions += 1,
                Kind::Incident => nav.incidents += 1,
            }
        }
        let row = live_by_key.get(&record.session).copied().flatten();
        let linked = row.filter(|r| {
            r.source.update.as_ref().is_some_and(|u| {
                !u.failure && (u.summary.decisions.contains(&record.text) || u.summary.text == record.text)
            }) && record.kind == Kind::Decision
                && record.outcome.is_none()
        });
        if let Some(r) = linked {
            covered.push(r.pane);
        }
        let mut card = from_row(linked);
        card.record = Some(record.clone());
        if record.kind == Kind::Decision
            && record.outcome.is_some()
            && let (Some(project), Some(memory)) = (&record.project, inbox.memory())
            && memory.enabled(project)
        {
            if memory.kept.iter().any(|k| k.id == record.id) {
                card.background = format!("Kept for {}", project.name());
            } else {
                card.memory = Some((memory.revision, Edit::Keep(record.id, project.clone())));
            }
        }
        card.session = record.session.clone();
        card.pane = row.map(|r| r.pane);
        card.title = row.map_or_else(|| record.title.clone(), |r| r.title.clone());
        card.at = record.at;
        card.message = record.text.clone();
        if let Some(note) = &record.outcome {
            card.context = format!("→  {note}");
        } else {
            for label in ["DECISION: ", "Decision: ", "Open decision: "] {
                if let Some(rest) = card.context.strip_suffix(&format!("{label}{}", card.message)) {
                    card.context = rest.trim().to_owned();
                    break;
                }
            }
        }
        cards.push(ListItem::Entry(card));
    }
    for row in rows {
        if let Some(update) = &row.source.update {
            if row.mark == Mark::Failed && update.failure {
                continue;
            }
            if row.mark == Mark::Done || row.status == Status::Idle {
                if !covered.contains(&row.pane) && !update.failure {
                    let mut card = from_row(Some(row));
                    card.message = std::mem::take(&mut card.context);
                    if card.message.is_empty() {
                        card.message = "Turn ended".into();
                    }
                    cards.push(ListItem::Entry(card));
                }
                continue;
            }
        }
        live.push(row.clone());
    }
    let mut items = vec![ListItem::Nav(nav)];
    items.extend(cards);
    items.extend(list_items(&live));
    items
}

fn from_row(row: Option<&AgentRow>) -> Card {
    let update = row.and_then(|r| r.source.update.as_deref());
    let mut facts = Vec::new();
    if let Some(u) = update {
        if let Some(n) = u.summary.tasks {
            facts.push(format!("{n} background task{}", if n == 1 { "" } else { "s" }));
        }
        if let Some(n) = u.summary.schedules.filter(|n| *n > 0) {
            facts.push(format!("{n} scheduled"));
        }
    }
    let mut card = Card {
        record: None,
        memory: None,
        pane: row.map(|r| r.pane),
        session: row.map(inbox::key).unwrap_or_default(),
        title: row.map(|r| r.title.clone()).unwrap_or_default(),
        message: String::new(),
        context: update.map(|u| u.summary.text.clone()).unwrap_or_default(),
        at: update.map_or(0, |u| u.at),
        update: update.map(|u| u.id),
        direct: row.is_some_and(|r| r.source.can_reply),
        background: String::new(),
        lines: vec![],
        subject_lines: 0,
        measured: (0, 0),
    };
    if !facts.is_empty() {
        card.background = format!("{}  ·  reported {}", facts.join("  ·  "), card.age());
    }
    card
}

pub fn filtered(mut items: Vec<ListItem>, view: View, last: &LastLook, changes: bool) -> (Vec<ListItem>, usize) {
    let ListItem::Nav(mut nav) = items.remove(0) else {
        unreachable!()
    };
    let mut cards = Vec::new();
    let mut sessions = Vec::new();
    let mut plan = None;
    let mut count = 0;
    for item in items {
        match &item {
            ListItem::Entry(c) if c.matches(view) => {
                let (key, version) = c.stamp();
                let new = last.1.get(&key) != Some(&version);
                count += usize::from(new);
                if new || !changes {
                    cards.push(item);
                }
            }
            ListItem::Row(r) if view == View::All => {
                let new = !last.knows(r);
                count += usize::from(new);
                if new || !changes {
                    sessions.push(r.clone());
                }
            }
            ListItem::Plan(_) => plan = Some(item),
            _ => {}
        }
    }
    let mut rows = list_items(&sessions);
    let first_calm = rows
        .iter()
        .position(|i| matches!(i, ListItem::Header("WORKING" | "IDLE")) || matches!(i,ListItem::Team(t) if !t.needy))
        .unwrap_or(rows.len());
    let calm = rows.split_off(first_calm);
    if matches!(rows.first(), Some(ListItem::Header("NEEDS YOU"))) {
        rows.remove(0);
    }
    let split = cards
        .iter()
        .position(|i| matches!(i,ListItem::Entry(c) if c.record.is_none()))
        .unwrap_or(cards.len());
    let latest = cards.split_off(split);
    rows.extend(cards);
    if !latest.is_empty() {
        rows.push(ListItem::Header("LATEST MESSAGES"));
        rows.extend(latest);
    }
    rows.extend(calm);
    nav.empty = rows.is_empty();
    if nav.empty {
        rows.push(ListItem::Header(if changes {
            "No new changes"
        } else {
            match view {
                View::Decisions => "No open decisions",
                View::Incidents => "No open incidents",
                View::History => "No recorded answers or resolved incidents yet",
                View::All => "Nothing needs you",
                View::Memory => "No kept decisions",
            }
        }));
    }
    rows.insert(0, ListItem::Nav(nav));
    rows.extend(plan);
    (rows, count)
}

#[derive(Clone, Debug)]
pub struct Editor {
    pub card: Card,
    pub action: Action,
    pub draft: String,
    pub opened: Instant,
    pub pending: bool,
    pub warning: Option<&'static str>,
    pub offset: usize,
    pub over_limit: bool,
}
impl Editor {
    pub fn new(mut card: Card, action: Action) -> Self {
        let mut draft = String::new();
        if let Some((_, op)) = &mut card.memory {
            match (&*op, action) {
                (Edit::Keep(_, p), Action::Keep) | (Edit::Replace(_, p), Action::Replace) => {
                    draft = card
                        .record
                        .as_ref()
                        .and_then(|r| r.outcome.clone())
                        .unwrap_or_else(|| card.message.clone());
                    card.title = p.name().to_string();
                    card.message = format!(
                        "Claude, Codex and other programs in this project can read this text, its source and the time it was saved.\n{}",
                        p.root().display()
                    );
                    card.context.clear();
                }
                (Edit::Retire(id, p) | Edit::Replace(id, p), Action::Retire) => {
                    *op = Edit::Retire(*id, p.clone());
                    card.context =
                        "Remove this from future lookups. The original answer stays in History until it expires."
                            .into();
                }
                (Edit::Global(true) | Edit::Project(_, true), Action::Enable) => {
                    card.message = "Allow lookups of kept decisions again?".into();
                    card.context = match op {
                        Edit::Project(p, _) => p.root().display().to_string(),
                        _ => "Projects switched off individually will stay off.".into(),
                    };
                }
                _ => {}
            }
        }
        Self {
            card,
            action,
            draft,
            opened: Instant::now(),
            pending: false,
            warning: None,
            offset: 0,
            over_limit: false,
        }
    }
    pub fn confirming(&self) -> bool {
        matches!(self.action, Action::Retire | Action::Enable)
    }
    pub fn sharing(&self) -> bool {
        matches!(self.action, Action::Keep | Action::Replace)
    }
    pub fn limit_warning(&self) -> Option<&'static str> {
        if self.sharing() {
            if self.draft.trim().len() > crate::agent::memory::MAX_TEXT {
                return Some("Shorten the decision to 800 bytes or less.");
            }
            return self
                .over_limit
                .then_some("Nothing added. Decisions can be up to 800 bytes.");
        }
        self.over_limit
            .then_some("Text too long. Nothing added. Limit 1,200 characters.")
    }
    pub fn insert(&mut self, text: &str) {
        if self.pending || self.confirming() || self.action == Action::Inspect {
            return;
        }
        let clean: String = text
            .chars()
            .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
            .filter(|c| !c.is_control())
            .take(1201)
            .collect();
        self.over_limit = if self.sharing() {
            self.draft.len() + clean.len() > crate::agent::memory::MAX_TEXT
        } else {
            clean.chars().count() + self.draft.chars().count() > 1200
        };
        if !self.over_limit {
            self.draft.push_str(&clean);
        }
    }
    pub fn submit_label(&self) -> &'static str {
        match self.action {
            Action::Draft if self.warning.is_some() => "Copy draft",
            Action::Draft => "Copy & open",
            Action::Reply if self.pending => "Sending…",
            Action::Reply if self.warning.is_some() => "Copy draft",
            Action::Reply if self.card.record.is_some() => "Send & record",
            Action::Reply => "Send to Codex",
            Action::Record => "Save answer",
            Action::Resolve => "Resolve",
            Action::Inspect => "Back",
            Action::Keep => "Keep decision",
            _ => self.action.label(),
        }
    }
    pub fn bounds(panel: Rect) -> [Rect; 4] {
        let w = (panel.w - 24.0).clamp(0.0, 700.0);
        let h = (panel.h - 20.0).clamp(0.0, 380.0);
        let outer = Rect {
            x: panel.x + (panel.w - w) / 2.0,
            y: panel.y + (panel.h - h) / 2.0,
            w,
            h,
        };
        let submit = Rect {
            x: outer.right() - 156.0,
            y: outer.y + h - 54.0,
            w: 136.0,
            h: 34.0,
        };
        let cancel = Rect {
            x: outer.x + 20.0,
            w: 84.0,
            ..submit
        };
        let field = Rect {
            x: outer.x + 20.0,
            y: outer.y + h - 114.0,
            w: (w - 40.0).max(0.0),
            h: 42.0,
        };
        [outer, field, submit, cancel]
    }
}

/// Build a window's memory view only on request. Do not mix its cards
/// with the app-wide badge, the "since last look" count or session rows.
pub fn memory_items(inbox: &Inbox, project: Option<&Project>) -> Vec<ListItem> {
    let mut items = vec![ListItem::Nav(Nav {
        memory: true,
        unsaved: inbox.unsaved,
        ..Default::default()
    })];
    let Some(memory) = inbox.memory() else {
        items.push(ListItem::Header("Project memory unavailable in this profile"));
        return items;
    };
    let mut global = from_row(None);
    global.title = if memory.off { "Off" } else { "On" }.into();
    global.message = "Project memory".into();
    global.context = if memory.off {
        "Saving and lookups are paused. Your saved decisions are still here."
    } else {
        "Turn off to stop new saves and lookups. Agents keep any text they already received."
    }
    .into();
    if let Some(error) = inbox.memory_error {
        global.context = error.into();
    }
    global.memory = Some((memory.revision, Edit::Global(memory.off)));
    items.push(ListItem::Entry(global));
    let Some(p) = project else {
        items.push(ListItem::Header("Open a Git project to manage its decisions"));
        return items;
    };
    let off = memory.disabled.contains(p);
    let mut local = from_row(None);
    local.title = if off {
        "Off"
    } else if memory.off {
        "On · paused globally"
    } else {
        "On"
    }
    .into();
    local.message = p.name().to_owned();
    local.context = format!(
        "{}  ·  {} of 50 kept",
        p.root().display(),
        memory.kept.iter().filter(|k| k.project == *p).count()
    );
    if let Some(error) = inbox.memory_error {
        local.context = format!("{error}  ·  {}", p.root().display());
    }
    local.memory = Some((memory.revision, Edit::Project(p.clone(), off)));
    items.push(ListItem::Entry(local));
    if !memory.enabled(p) {
        return items;
    }
    let mut saved = memory.kept.iter().rev().filter(|k| k.project == *p).peekable();
    if saved.peek().is_none() {
        items.push(ListItem::Header("Choose Keep for project on an answer in History"));
    }
    for k in saved {
        let mut card = from_row(None);
        card.title = format!("{} · {:?}", p.name(), k.via);
        card.at = k.at;
        card.message = k.text.clone();
        card.memory = Some((memory.revision, Edit::Replace(k.id, p.clone())));
        items.push(ListItem::Entry(card));
    }
    items
}

/// Explicit local management remains available after disabling memory or
/// moving a checkout. These cards are never part of a program's lookup.
pub fn manage_saved(inbox: &Inbox) -> Vec<ListItem> {
    let mut items = vec![ListItem::Nav(Nav {
        memory: true,
        unsaved: inbox.unsaved,
        ..Default::default()
    })];
    let Some(m) = inbox.memory() else { return items };
    items.push(ListItem::Header(if m.kept.is_empty() {
        "No saved decisions. Select Memory to go back."
    } else {
        "ALL SAVED DECISIONS   ·   Select Memory to go back"
    }));
    for k in m.kept.iter().rev() {
        let mut card = from_row(None);
        card.title = k.project.name().into();
        card.at = k.at;
        card.message = k.text.clone();
        card.context = k.project.root().display().to_string();
        card.memory = Some((m.revision, Edit::Retire(k.id, k.project.clone())));
        items.push(ListItem::Entry(card));
    }
    items
}
