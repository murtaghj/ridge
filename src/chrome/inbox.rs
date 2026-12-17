//! Non-blocking updates share the Needs You viewport, never its approval controls.
pub mod related;
pub mod search;
pub mod source;
use super::{
    needs_you::{LastLook, ListItem, format_waited, list_items},
    strip::Rect,
};
use crate::{
    agent::{
        board::AgentRow,
        inbox::{self, Inbox, Kind, Record},
        memory::{Edit, Kept, Origin, Project},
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
    pub search: Option<search::Bar>,
    pub decisions: usize,
    pub incidents: usize,
    pub unsaved: bool,
    pub overflow: bool,
    pub pending_pin: Option<String>,
    /// Number of cards in this tab before applying New & updated.
    pub filtered_total: Option<usize>,
    pub shared: Option<std::sync::Arc<crate::git::Sharing>>,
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
    fn tabs_height(w: f32) -> f32 {
        if w < 846.0 { 86.0 } else { 58.0 }
    }
    pub fn height(&self, w: f32) -> f32 {
        let extra = usize::from(self.filtered_total.is_some()) + usize::from(self.unsaved) + usize::from(self.shared.is_some());
        Self::tabs_height(w) + self.search.map_or(0.0, |s| s.height(w)) + 28.0 * extra as f32
    }

    pub fn filter_summary(&self, shown: usize, width: f32) -> Option<String> {
        let total = self.filtered_total?;
        Some(match (shown, total) {
            (0, 0) => "No new or updated cards".into(),
            (0, _) if width < 420.0 => format!("No updates   ·   {total} hidden"),
            (0, 1) => "No new or updated cards   ·   1 unchanged card hidden".into(),
            (0, _) => format!("No new or updated cards   ·   {total} unchanged cards hidden"),
            _ if width < 550.0 => format!("New & updated   ·   {shown} of {total}"),
            _ => format!("Showing {shown} of {total}   ·   Cards you haven’t seen yet or that changed since you saw them."),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub via: Origin,
    pub resume: Option<std::sync::Arc<crate::agent::sessions::TabSnap>>,
    pub related: related::Role,
    pub lesson: bool,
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
    pub record_only: bool,
    pub suggested: bool,
    pub background: String,
    pub background_lines: Vec<String>,
    pub lines: Vec<String>,
    pub subject_lines: usize,
    pub measured: (u32, u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Related,
    Back,
    Browse,
    UseDraft,
    Link,
    Conflict,
    Unlink,
    Supersede,
    Lesson,
    Hide,
    Open,
    Resume,
    Draft,
    Pin,
    Dismiss,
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
            Self::Related => "Related",
            Self::Back => "Back",
            Self::Browse => "Browse project",
            Self::UseDraft => "Use as draft",
            Self::Link => "Link",
            Self::Conflict => "Flag conflict",
            Self::Unlink => "Unlink",
            Self::Supersede => "Supersede",
            Self::Lesson => "Keep lesson",
            Self::Hide => "Hide",
            Self::Draft => "Draft reply",
            Self::Pin => "Pin decision",
            Self::Dismiss => "Dismiss",
            Self::Open => "Open tab",
            Self::Resume => "Resume",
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
    pub fn project(&self) -> Option<&Project> {
        if let Some(record) = &self.record {
            return record.project.as_ref();
        }
        match &self.memory {
            Some((_, Edit::Replace(_, p) | Edit::Retire(_, p))) => Some(p),
            _ => None,
        }
    }

    pub(super) fn subject_weight(&self) -> u16 {
        if self.record.is_some() || self.suggested { 500 } else { 400 }
    }

    fn show_question(&mut self, question: &str) {
        self.message = question.to_owned();
        if let Some((before, after)) = self.context.rsplit_once(question) {
            // Put the recommendation next to the question even if the
            // earlier explanation is longer than the two-line preview.
            self.context = [after.trim(), before.trim()]
                .into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
        }
    }

    pub fn stamp(&self) -> ((bool, u64), u64) {
        if let related::Role::Target { id, revision, .. } = self.related {
            return ((true, id), revision);
        }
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
        if let Some(label) = self.related.label() {
            return label.into();
        }
        let Some(e) = &self.record else {
            return match &self.memory {
                Some((_, Edit::Global(_))) => "All projects",
                Some((_, Edit::Project(..))) => "This project",
                Some(_) if self.lesson => "Kept lesson",
                Some(_) => "Kept decision",
                None if self.suggested => "Suggested decision",
                None => "Idle",
            }
            .into();
        };
        match e.kind {
            Kind::Decision if e.dismissed() => "Dismissed".into(),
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

    fn controls(&self, width: f32) -> Vec<Action> {
        use Action::*;
        if let Some(buttons) = self.related.controls() {
            return buttons;
        }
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
                    buttons.push(if r.kind == Kind::Incident { Lesson } else { Keep });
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
                } else if self.pane.is_some() && !self.record_only {
                    buttons.push(Draft);
                }
                buttons.push(if r.is_some() { Record } else { Pin });
            }
        }
        // Enter also opens the tab. Keep Dismiss available on narrow cards.
        if matches!(self.related, related::Role::Source(_)) {
            buttons.push(Related);
        }
        if self.pane.is_some() && (!self.suggested || width >= 286.0) {
            buttons.push(Open);
        } else if self.resume.is_some() {
            buttons.push(Resume);
        }
        if self.suggested || self.record.as_ref().is_some_and(|r| r.kind == Kind::Decision && r.outcome.is_none()) {
            buttons.push(Dismiss);
        }
        buttons
    }

    fn columns(width: f32, buttons: &[Action]) -> usize {
        let slot = if buttons.contains(&Action::Supersede) { 110.0 } else { 78.0 };
        ((width - 10.0) / slot).floor().max(1.0) as usize
    }

    pub fn button_extra(&self, width: f32) -> f32 {
        let buttons = self.controls(width);
        buttons.len().div_ceil(Self::columns(width, &buttons)).saturating_sub(1) as f32 * 38.0
    }

    pub fn actions(&self, rect: Rect) -> Vec<(Action, Rect)> {
        use Action::*;
        let buttons = self.controls(rect.w);
        let width = |action| match action {
            Acknowledge | Record | Conflict | Lesson => 132.0_f32,
            Pin | UseDraft | Supersede => 116.0,
            Keep | Manage | Browse => 150.0,
            Draft => 108.0,
            Open | Related => 94.0,
            _ => 82.0,
        };
        let compact = rect.w < 28.0 + buttons.iter().map(|&a| width(a) + 8.0).sum::<f32>();
        let mut x = rect.x + if compact { 8.0 } else { 18.0 };
        let mut out = Vec::new();
        let cols = Self::columns(rect.w, &buttons).min(buttons.len());
        let count = cols as f32;
        let mut y = rect.y + rect.h - 48.0 - self.button_extra(rect.w);
        for (i, action) in buttons.into_iter().enumerate() {
            if i > 0 && i % cols == 0 {
                x = rect.x + 8.0;
                y += 38.0;
            }
            let w = if compact {
                (rect.w - 16.0 - 6.0 * (count - 1.0)) / count
            } else {
                width(action)
            }
            .min((rect.right() - x - 8.0).max(0.0));
            if w < 63.0 {
                break;
            }
            out.push((
                action,
                Rect {
                    x,
                    y,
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
            Action::Browse if w < 138.0 => "Browse",
            Action::UseDraft if w < 110.0 => "Draft",
            Action::Lesson if w < 116.0 => "Lesson",
            Action::Conflict if w < 80.0 => "Flag",
            Action::Conflict if w < 110.0 => "Conflict",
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
        let hint = if self.background.is_empty() { 0.0 } else {
            25.0 + 21.0 * self.background_lines.len().saturating_sub(1) as f32
        };
        111.0 + 21.0 * self.lines.len().max(1) as f32 + hint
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
    let mut index = related::Index::new(inbox);
    let mut nav = Nav {
        unsaved: inbox.unsaved || inbox.overflow,
        overflow: inbox.overflow,
        pending_pin: inbox.pending_pin().map(str::to_owned),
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
                !u.failure && (u.summary.decisions.contains(&record.text)
                    || u.summary.text == record.text
                    || u.summary.suggestion.as_ref() == Some(&record.text))
            }) && record.kind == Kind::Decision
                && record.outcome.is_none()
        });
        if let Some(r) = linked {
            covered.push(r.pane);
        }
        let mut card = from_row(linked);
        card.record = Some(record.clone());
        if record.outcome.is_some()
            && !record.dismissed()
            && let (Some(project), Some(memory)) = (&record.project, inbox.memory())
            && memory.enabled(project)
        {
            if memory.saved(project, record.id).is_some() {
                card.background = format!("Kept for {}", project.name());
            } else if memory.connections.successor(record.id).is_some() {
                card.background = "Superseded · see Related".into();
            } else if record.kind == Kind::Incident {
                card.memory = Some((memory.revision, Edit::Lesson(record.id, project.clone())));
            } else {
                card.memory = Some((memory.revision, Edit::Keep(record.id, project.clone())));
            }
        }
        card.session = record.session.clone();
        card.via = Origin::from_session(&record.session);
        card.pane = row.map(|r| r.pane);
        card.title = row.map_or_else(|| record.title.clone(), |r| r.title.clone());
        card.at = record.at;
        card.message = record.text.clone();
        if inbox.unrecorded(record).is_some() {
            card.record_only = true;
            card.direct = false;
            card.background = "Sent to Codex · Record to save your answer".into();
        }
        if record.dismissed() {
            card.context.clear();
        } else if let Some(note) = &record.outcome {
            card.context = format!("→  {note}");
        } else if linked.and_then(|r| r.source.update.as_ref()).and_then(|u| u.summary.suggestion.as_ref()) == Some(&record.text) {
            card.show_question(&record.text);
        } else {
            for label in ["DECISION: ", "Decision: ", "Open decision: "] {
                if let Some(rest) = card.context.strip_suffix(&format!("{label}{}", card.message)) {
                    card.context = rest.trim().to_owned();
                    break;
                }
            }
        }
        if let Some(p) = &record.project {
            index.decorate(&mut card, p, Some(record.id));
        }
        cards.push(ListItem::Entry(card));
    }
    for row in rows {
        if let Some(update) = &row.source.update {
            if inbox.incident_saved(row) {
                continue;
            }
            if row.mark == Mark::Done || row.status == Status::Idle {
                if !covered.contains(&row.pane) && !update.failure {
                    let mut card = from_row(Some(row));
                    // An interrupted or timed-out later turn can leave the
                    // previous preview in Idle. Its question has expired.
                    if row.mark == Mark::Done
                        && let Some(question) = &update.summary.suggestion
                        && !inbox.suggestion_dismissed(row.pane, update.id)
                    {
                        card.suggested = true;
                        card.show_question(question);
                        if let Some(p) = inbox.origin(row.pane, update.id) {
                            index.decorate(&mut card, p, None);
                        }
                    } else {
                        card.message = std::mem::take(&mut card.context);
                    }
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
        via: Origin::Ridge,
        resume: None,
        related: Default::default(),
        lesson: false,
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
        record_only: false,
        suggested: false,
        background: String::new(),
        background_lines: Vec::new(),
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
    let mut total = 0;
    for item in items {
        let new = match &item {
            ListItem::Entry(c) if c.matches(view) => {
                let (key, version) = c.stamp();
                last.1.get(&key) != Some(&version)
            }
            ListItem::Row(r) if view == View::All => !last.knows(r),
            ListItem::Plan(_) => {
                plan = Some(item);
                continue;
            }
            _ => continue,
        };
        total += 1;
        count += usize::from(new);
        if new || !changes {
            match item {
                ListItem::Row(row) => sessions.push(row),
                card => cards.push(card),
            }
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
    let mut latest = cards.split_off(split);
    // A hint belongs to the same preview, below actual requests and records.
    latest.sort_by_key(|item| !matches!(item, ListItem::Entry(c) if c.suggested));
    rows.extend(cards);
    if !latest.is_empty() {
        rows.push(ListItem::Header("LATEST MESSAGES"));
        rows.extend(latest);
    }
    rows.extend(calm);
    nav.filtered_total = changes.then_some(total);
    if view != View::All || changes {
        nav.shared = None;
    }
    if rows.is_empty() && !changes {
        rows.push(ListItem::Header(match view {
            View::Decisions => "No open decisions",
            View::Incidents => "No open incidents",
            View::History => "No recorded answers or resolved incidents yet",
            View::All => "Nothing needs you",
            View::Memory => "No kept decisions or lessons",
        }));
    }
    rows.insert(0, ListItem::Nav(nav));
    rows.extend(plan);
    (rows, count)
}

pub struct EditorLayout {
    pub outer: Rect,
    pub field: Rect,
    pub submit: Rect,
    pub cancel: Rect,
    pub lines: Vec<String>,
    pub start: usize,
    pub visible: usize,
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
        if action == Action::Resume {
            let Some((agent, input)) = card.resume.as_deref().and_then(|tab| {
                let agent = tab.agent.as_ref()?;
                if &Project::at(&agent.cwd)? != card.project()? { return None; }
                Some((agent, crate::agent::sessions::restore_input(tab)?))
            }) else {
                card.message = "This saved session or its project is no longer available.".into();
                card.context.clear();
                return Self::new(card, Action::Inspect);
            };
            card.message = if agent.claude.bypasses_permissions() {
                "This saved session bypasses permissions. Resume it in a new tab?"
            } else {
                "Resume the original conversation in a new tab?"
            }.into();
            card.context = format!("\n{}\n{}", agent.cwd.display(), input.text);
            if let Some(notice) = agent.restore_notice(Some(&input)) {
                card.context.push_str(&format!("\n{notice}"));
            }
        }
        if let Some((_, op)) = &mut card.memory {
            match (&*op, action) {
                (Edit::Lesson(_, p), Action::Lesson) => {
                    let suggestion = card.record.as_ref()
                        .and_then(|r| r.outcome.as_deref())
                        .and_then(crate::agent::lessons::suggestion);
                    let prompt = if let Some(text) = suggestion {
                        draft = text.into();
                        "Suggested lesson. Review this generic wording before sharing."
                    } else {
                        "Write a reusable lesson."
                    };
                    card.title = p.name().to_string();
                    card.message = format!(
                        "{prompt} Claude, Codex and other programs here can read it, its source and the time it was saved. The incident report and resolution stay private.\n{}",
                        p.root().display()
                    );
                    card.context.clear();
                }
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
                    if action == Action::Replace {
                        card.message.push_str("\nRidge keeps up to ten earlier versions locally.");
                    }
                    card.context.clear();
                }
                (Edit::Retire(id, p) | Edit::Replace(id, p), Action::Retire) => {
                    *op = Edit::Retire(*id, p.clone());
                    card.context = "Remove this entry from future lookups and clear its links and earlier versions. The original log stays in History until it expires.".into();
                }
                (Edit::Global(true) | Edit::Project(_, true), Action::Enable) => {
                    card.title = match op {
                        Edit::Project(p, _) => p.name().into(),
                        _ => "All projects".into(),
                    };
                    card.message = "Allow lookups of kept decisions and lessons again?".into();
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
        matches!(
            self.action,
            Action::Resume
                | Action::Retire
                | Action::Enable
                | Action::Link
                | Action::Unlink
                | Action::Conflict
                | Action::Supersede
        )
    }
    pub fn sharing(&self) -> bool {
        matches!(self.action, Action::Keep | Action::Lesson | Action::Replace)
    }
    pub fn limit_warning(&self) -> Option<&'static str> {
        if self.sharing() {
            if self.draft.trim().len() > crate::agent::memory::MAX_TEXT {
                return Some("Shorten the text to 800 bytes or less.");
            }
            return self
                .over_limit
                .then_some("Nothing added. Limit 800 bytes.");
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
    /// Measure the same wrapped lines for drawing and mouse input. Short
    /// confirmations only need a title, their text and the action row.
    pub fn layout(&self, panel: Rect, cache: &crate::render::glyphs::GlyphCache, scale: f32) -> EditorLayout {
        use super::card_text::{draft_tail, review_lines};
        let reading = self.action == Action::Inspect;
        let editing = !reading && !self.confirming();
        let width = if self.confirming() {
            464.0
        } else if reading {
            600.0
        } else {
            540.0
        };
        let w = (panel.w - 24.0).clamp(0.0, width);
        let room = (w - 40.0).max(0.0);
        let body = self.card.body();
        let mut lines: Vec<_> = body.lines().flat_map(|s| review_lines(cache, s, scale, room)).collect();
        // Already visible in the field? Avoid repeating the decision. A
        // clipped draft still gets a full, scrollable preview before saving.
        if self.sharing()
            && draft_tail(
                cache,
                &self.draft,
                super::needs_you::ListMetrics::OPTION_PX * scale,
                (room - 28.0).max(0.0) * scale,
            ) != self.draft
        {
            lines.extend(review_lines(cache, &self.draft, scale, room));
        }
        let overhead = if editing {
            196.0
        } else if self.warning.is_some() {
            135.0
        } else {
            111.0
        };
        let h = (overhead + 21.0 * lines.len().max(1) as f32).min((panel.h - 20.0).clamp(0.0, 380.0));
        let visible = ((h - overhead) / 21.0).max(0.0) as usize;
        let start = self.offset.min(lines.len().saturating_sub(visible));
        let pad = 20.0_f32.min(w / 8.0);
        let gap = 10.0_f32.min(w / 16.0);
        let button_room = (w - 2.0 * pad - gap).max(0.0);
        let cancel_w = (button_room * 0.4).min(84.0);
        let submit_w = (button_room - cancel_w).min(136.0);
        let outer = Rect {
            x: panel.x + (panel.w - w) / 2.0,
            y: panel.y + (panel.h - h) / 2.0,
            w,
            h,
        };
        let submit = Rect {
            x: outer.right() - pad - submit_w,
            y: outer.y + h - 54.0,
            w: submit_w,
            h: 34.0,
        };
        let cancel = Rect {
            x: submit.x - gap - cancel_w,
            w: cancel_w,
            ..submit
        };
        let field = Rect {
            x: outer.x + 20.0,
            y: outer.y + h - 114.0,
            w: room,
            h: 42.0,
        };
        EditorLayout {
            outer,
            field,
            submit,
            cancel,
            lines,
            start,
            visible,
        }
    }
}

fn kept_card(k: &Kept, revision: u64) -> Card {
    let mut card = from_row(None);
    card.title = format!("{} · {:?}", k.project.name(), k.via);
    card.at = k.at;
    card.message = k.text.clone();
    card.lesson = k.lesson;
    card.via = k.via;
    card.memory = Some((revision, Edit::Replace(k.id, k.project.clone())));
    card
}

/// Build a window's memory view only on request. Do not mix its cards
/// with the app-wide badge, the update count or session rows.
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
        "Saving and lookups are paused. Your saved decisions and lessons are still here."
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
        items.push(ListItem::Header("Open a Git project to manage its memory"));
        return items;
    };
    let off = memory.disabled_for(p);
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
        items.push(ListItem::Header("Keep an answer or incident lesson from History"));
    }
    let mut index = related::Index::new(inbox);
    for k in saved {
        let mut card = kept_card(k, memory.revision);
        index.decorate(&mut card, p, Some(k.id));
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
        "No saved items. Select Memory to go back."
    } else {
        "ALL SAVED ITEMS   ·   Select Memory to go back"
    }));
    for k in m.kept.iter().rev() {
        let mut card = kept_card(k, m.revision);
        card.context = k.project.root().display().to_string();
        card.memory = Some((m.revision, Edit::Retire(k.id, k.project.clone())));
        items.push(ListItem::Entry(card));
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::glyphs::GlyphCache;

    #[test]
    fn shared_checkout_is_only_a_notice_on_the_overview() {
        let mut state = crate::git::Checkouts::default();
        let root = std::sync::Arc::from(std::path::Path::new("/project"));
        state.refresh([(PaneId(1), &root), (PaneId(2), &root)].into_iter());
        let nav = Nav { shared: state.shared, ..Default::default() };
        for width in [320.0, 1200.0] {
            assert_eq!(nav.height(width), Nav::default().height(width) + 28.0);
        }
        for (view, changes) in [(View::All, false), (View::All, true), (View::Decisions, false), (View::History, false)] {
            let (items, count) = filtered(vec![ListItem::Nav(nav.clone())], view, &LastLook::default(), changes);
            let ListItem::Nav(nav) = &items[0] else { panic!() };
            assert_eq!(nav.shared.is_some(), view == View::All && !changes);
            assert_eq!(count, 0);
            assert!(items.iter().all(|i| matches!(i, ListItem::Nav(_) | ListItem::Header(_))));
        }
    }

    #[test]
    fn paired_incident_cards_leave_room_for_a_wrapped_lesson_above_the_buttons() {
        let cache = GlyphCache::new(13.0, 2.0);
        let mut card = from_row(None);
        card.message = "Export mismatch".into();
        card.background = "Related lesson  ·  Check the export row count against the manifest before publishing. Stop on mismatch.".into();
        let mut items = [ListItem::Entry(card), ListItem::Entry(from_row(None))];
        crate::chrome::card_text::prepare(&mut items, &[], 1280.0, 2.0, &cache);
        let ListItem::Entry(card) = &items[0] else { unreachable!() };
        assert_eq!(card.background_lines.len(), 2);
        assert!(card.background_lines[1].ends_with("mismatch."));
        assert_eq!(card.height(), 111.0 + 21.0 + 25.0 + 21.0);
    }

    #[test]
    fn short_editors_fit_the_text_and_long_drafts_can_be_reviewed() {
        let cache = GlyphCache::new(13.0, 2.0);
        let panel = Rect {
            x: 0.0,
            y: 46.0,
            w: 1408.0,
            h: 835.0,
        };
        let mut card = from_row(None);
        card.message = "Re-enable memory?".into();
        let mut global = card.clone();
        global.title = "Off".into();
        global.memory = Some((0, Edit::Global(true)));
        assert_eq!(Editor::new(global, Action::Enable).card.title, "All projects");
        let confirm = Editor::new(card.clone(), Action::Enable).layout(panel, &cache, 2.0);
        let reply = Editor::new(card.clone(), Action::Reply).layout(panel, &cache, 2.0);
        assert!(confirm.outer.h < 160.0 && confirm.outer.w < 500.0);
        assert!(reply.outer.h < 240.0 && reply.outer.w < 600.0);
        assert!(reply.field.y + reply.field.h < reply.submit.y);
        assert!(confirm.lines.len() <= confirm.visible);
        let mut edit = Editor::new(card, Action::Keep);
        edit.draft = "Beta only".into();
        let short = edit.layout(panel, &cache, 2.0);
        assert_eq!(short.lines, vec!["Re-enable memory?"]);
        edit.draft = "a long release decision ".repeat(30) + "last";
        for w in [320.0, 550.0, 1408.0] {
            let area = Rect { w, h: 314.0, ..panel };
            edit.offset = 0;
            let top = edit.layout(area, &cache, 2.0);
            assert!(top.visible > 0 && top.lines.len() > top.visible);
            assert!(top.outer.w <= w && top.outer.h <= area.h);
            assert!(top.cancel.x >= top.outer.x && top.cancel.right() < top.submit.x);
            assert!(top.submit.right() < top.outer.right());
            edit.offset = usize::MAX;
            let tail = edit.layout(area, &cache, 2.0);
            assert_eq!(tail.start + tail.visible, tail.lines.len());
            assert!(tail.lines.last().unwrap().ends_with("last"));
            assert_eq!(top.submit, tail.submit);
        }
    }
}
