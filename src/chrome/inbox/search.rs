//! Search is local to the window. It can read the private log, so neither
//! its query nor its results participate in the program-facing lookup.
use super::super::needs_you::NeedsYouMenu;
use super::{Card, Edit, Inbox, Kind, ListItem, Nav, Project, Rect, View};
use crate::agent::memory::Origin;
use std::collections::HashMap;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Project,
    Kind,
    Agent,
    Time,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Field,
    Reset,
    Filter(Group),
    Choose(Group, usize),
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Search {
    pub query: String,
    pub focused: bool,
    pub open: Option<Group>,
    local: bool,
    kind: usize,
    via: usize,
    days: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    pub hits: usize,
    pub total: usize,
    pub active: bool,
    pub memory: bool,
    pub project_filter: bool,
    pub open: Option<Group>,
}

pub struct Layout {
    pub field: Rect,
    pub reset: Option<Rect>,
    pub buttons: Vec<(Rect, Hit, &'static str, bool)>,
}

impl Bar {
    fn groups(&self) -> &'static [Group] {
        use Group::*;
        if self.project_filter {
            &[Project, Kind, Agent, Time]
        } else {
            &[Kind, Agent, Time]
        }
    }
    fn stacked(&self, width: f32) -> bool {
        width < 320.0 + self.groups().len() as f32 * 122.0
    }
    pub fn height(&self, width: f32) -> f32 {
        48.0 + if self.stacked(width) { 38.0 } else { 0.0 }
            + if self.open.is_some() { 38.0 } else { 0.0 }
    }

    pub fn layout(&self, search: &Search, nav: Rect) -> Layout {
        let top = nav.y + Nav::tabs_height(nav.w);
        let groups = self.groups();
        let count = groups.len() as f32;
        let stacked = self.stacked(nav.w);
        let pitch = if stacked {
            ((nav.w + 6.0) / count).min(122.0)
        } else {
            122.0
        };
        let width = if stacked {
            nav.w
        } else {
            nav.w - count * pitch
        };
        let field = Rect {
            x: nav.x,
            y: top,
            w: width,
            h: 36.0,
        };
        let reset = (self.active || !search.query.is_empty()).then_some(Rect {
            x: field.right() - 34.0,
            w: 34.0,
            ..field
        });
        let x = if stacked { nav.x } else { field.right() + 6.0 };
        let y = top + if stacked { 42.0 } else { 2.0 };
        let mut buttons = vec![];
        for (i, &g) in groups.iter().enumerate() {
            let rect = Rect {
                x: x + pitch * i as f32,
                y,
                w: (pitch - 6.0).max(0.0),
                h: 32.0,
            };
            let n = search.value(g);
            let labels = self.labels(g, rect.w < 104.0);
            let label = labels.get(n).copied().unwrap_or(labels[0]);
            buttons.push((rect, Hit::Filter(g), label, n > 0 || self.open == Some(g)));
        }
        if let Some(g) = self.open {
            let labels = self.labels(g, nav.w < 428.0);
            let step = ((nav.w + 6.0) / labels.len() as f32).min(128.0);
            let edge = buttons
                .iter()
                .find(|b| b.1 == Hit::Filter(g))
                .map_or(nav.x, |b| b.0.x);
            let left = edge
                .min(nav.right() + 6.0 - step * labels.len() as f32)
                .max(nav.x);
            for (n, label) in labels.iter().enumerate() {
                let rect = Rect {
                    x: left + step * n as f32,
                    y: y + 38.0,
                    w: (step - 6.0).max(0.0),
                    h: 31.0,
                };
                buttons.push((rect, Hit::Choose(g, n), *label, search.value(g) == n));
            }
        }
        Layout {
            field,
            reset,
            buttons,
        }
    }

    fn labels(&self, g: Group, short: bool) -> &'static [&'static str] {
        match (g, short) {
            (Group::Project, false) => &["All projects", "This project"],
            (Group::Project, true) => &["Projects", "Current"],
            (Group::Agent, false) => &["Any agent", "Claude", "Codex", "Ridge"],
            (Group::Agent, true) => &["Agent", "Claude", "Codex", "Ridge"],
            (Group::Time, false) => &["Any time", "Last 24h", "Last 7 days", "Last 30 days"],
            (Group::Time, true) => &["Time", "24h", "7 days", "30 days"],
            (Group::Kind, false) if self.memory => &["All types", "Decisions", "Lessons"],
            (Group::Kind, true) if self.memory => &["Types", "Decisions", "Lessons"],
            (Group::Kind, false) => &["All types", "Decisions", "Lessons", "Incidents"],
            (Group::Kind, true) => &["Types", "Decisions", "Lessons", "Incidents"],
        }
    }
}

impl Layout {
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if self.reset.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::Reset);
        }
        if self.field.contains(x, y) {
            return Some(Hit::Field);
        }
        self.buttons
            .iter()
            .find(|(r, ..)| r.contains(x, y))
            .map(|b| b.1)
    }
}

impl Search {
    pub fn active(&self) -> bool {
        !self.query.trim().is_empty()
            || self.local
            || self.kind != 0
            || self.via != 0
            || self.days != 0
    }

    fn value(&self, group: Group) -> usize {
        match group {
            Group::Project => usize::from(self.local),
            Group::Kind => self.kind,
            Group::Agent => self.via,
            Group::Time => self.days,
        }
    }

    pub fn click(&mut self, hit: Hit) {
        let open = self.open.take();
        self.focused = true;
        match hit {
            Hit::Field => {}
            Hit::Reset => {
                *self = Self {
                    focused: true,
                    ..Self::default()
                }
            }
            Hit::Filter(g) => self.open = (open != Some(g)).then_some(g),
            Hit::Choose(g, n) => match g {
                Group::Project => self.local = n == 1,
                Group::Kind => self.kind = n,
                Group::Agent => self.via = n,
                Group::Time => self.days = n,
            },
        }
    }

    pub fn insert(&mut self, text: &str) {
        self.open = None;
        let room = 128usize.saturating_sub(self.query.chars().count());
        self.query.extend(
            text.chars()
                .map(|c| if c.is_whitespace() { ' ' } else { c })
                .filter(|c| {
                    !c.is_control()
                        && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                })
                .take(room),
        );
    }

    pub fn backspace(&mut self, clear: bool) {
        self.open = None;
        if clear {
            self.query.clear();
        } else if let Some((i, _)) = self.query.grapheme_indices(true).next_back() {
            self.query.truncate(i);
        }
    }

    fn accepts(&self, c: &Card, project: Option<&Project>, now: u64) -> bool {
        let kind = if c.lesson {
            2
        } else if c.record.as_ref().is_some_and(|r| r.kind == Kind::Incident) {
            3
        } else {
            1
        };
        let via = match c.via {
            Origin::Claude => 1,
            Origin::Codex => 2,
            Origin::Ridge => 3,
        };
        (!self.local || project.is_some() && c.project() == project)
            && (self.kind == 0 || self.kind == kind)
            && (self.via == 0 || self.via == via)
            && (self.days == 0
                || [0_u64, 1, 7, 30]
                    .get(self.days)
                    .is_some_and(|days| now.saturating_sub(c.at) <= days * 86400))
    }
}

// Only one edit in a long alphabetic word. Identifiers like M-42 and K7
// must never acquire a near neighbour through spelling correction.
fn typo(a: &str, b: &str) -> bool {
    if a.len() < 5
        || b.len() < 4
        || a.len().abs_diff(b.len()) > 1
        || !a
            .bytes()
            .chain(b.bytes())
            .all(|ch| ch.is_ascii_alphabetic())
    {
        return false;
    }
    let (a, b) = if a.len() >= b.len() {
        (a.as_bytes(), b.as_bytes())
    } else {
        (b.as_bytes(), a.as_bytes())
    };
    let Some(i) = a.iter().zip(b).position(|(x, y)| x != y) else {
        return true;
    };
    if a.len() != b.len() {
        return a[i + 1..] == b[i..];
    }
    a[i + 1..] == b[i + 1..]
        || (i + 1 < a.len() && a[i] == b[i + 1] && a[i + 1] == b[i] && a[i + 2..] == b[i + 2..])
}

fn related(word: &str) -> Option<u8> {
    Some(match word {
        "deploy" | "deployment" | "release" | "rollout" => 1,
        "login" | "signin" | "auth" | "authentication" => 2,
        "retry" | "retries" | "retrying" => 3,
        "failure" | "failed" | "error" | "incident" | "outage" => 4,
        "rollback" | "revert" | "undo" => 5,
        "database" | "db" => 6,
        "shipping" | "shipment" | "parcel" | "package" => 7,
        "weight" | "grams" | "kilograms" => 8,
        "permissions" | "permission" | "access" => 9,
        "tests" | "testing" | "checks" => 10,
        _ => return None,
    })
}

fn score(query: &str, text: &str) -> Option<u8> {
    if query.is_empty() {
        return Some(0);
    }
    let text = text.to_lowercase();
    if text.contains(query) {
        return Some(0);
    }
    let words = || {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
    };
    let mut rank = 1;
    for term in query.split_whitespace() {
        if text.contains(term) {
            continue;
        }
        if term.len() > 3
            && term
                .strip_suffix('s')
                .is_some_and(|base| words().any(|word| word == base))
        {
            continue;
        }
        let group = related(term);
        if group.is_some() && words().any(|word| related(word) == group) {
            rank = rank.max(2);
        } else if words().any(|word| typo(term, word)) {
            rank = 3;
        } else {
            return None;
        }
    }
    Some(rank)
}

fn saved(item: &ListItem) -> bool {
    matches!(item, ListItem::Entry(c) if matches!(c.memory, Some((_,Edit::Replace(..) | Edit::Retire(..)))))
}

fn searchable(item: &ListItem) -> bool {
    matches!(item, ListItem::Entry(c) if c.record.is_some()) || saved(item)
}

impl NeedsYouMenu {
    pub fn search_enabled(&self) -> bool {
        matches!(self.view, View::History | View::Memory)
            && self.related.is_none()
            && self.review.is_none()
            && self.editor.is_none()
            && self.typing().is_none()
    }

    pub fn search_changed(&mut self) {
        self.show_changes(false);
        self.offset = 0.0;
        // Refining the query can leave the same result set. In that case
        // set_items is skipped, so keep Enter usable on the first match.
        self.selected = self.items.iter().position(searchable);
        self.invalidate_frame();
    }

    pub fn search_text(&mut self, text: &str) {
        self.search.insert(text);
        self.search_changed();
    }

    pub fn search_click(&mut self, hit: Hit) {
        self.search.click(hit);
        self.search_changed();
    }

    /// Assemble the full source list before filtering. Related can then
    /// return to the same query, including a hit from a different project.
    pub fn contents(&mut self, mut items: Vec<ListItem>, inbox: &Inbox) -> Vec<ListItem> {
        let memory = self.view == View::Memory;
        let history = self.view == View::History;
        let active = (memory || history) && self.search.active();
        if active && let Some(ListItem::Nav(nav)) = items.first_mut() {
            nav.shared = None;
        }
        if memory || history && active {
            let records: HashMap<_, _> = items
                .iter()
                .filter_map(|item| {
                    let ListItem::Entry(c) = item else {
                        return None;
                    };
                    Some((c.record.as_ref()?.id, c))
                })
                .collect();
            let mut kept = if self.manage_saved && memory {
                super::manage_saved(inbox)
            } else if memory {
                super::memory_items(inbox, self.project.as_ref())
            } else {
                let mut more = Vec::new();
                if let Some(m) = inbox
                    .memory()
                    .filter(|m| !m.off && inbox.memory_error.is_none())
                {
                    let mut index = super::related::Index::new(inbox);
                    for k in m.kept.iter().rev().filter(|k| m.enabled(&k.project)) {
                        // An unchanged kept answer is already on the original card.
                        if !k.lesson
                            && records.get(&k.id).is_some_and(|c| {
                                c.project() == Some(&k.project)
                                    && c.record.as_ref().and_then(|r| r.outcome.as_ref())
                                        == Some(&k.text)
                            })
                        {
                            continue;
                        }
                        let mut c = super::kept_card(k, m.revision);
                        index.decorate(&mut c, &k.project, Some(k.id));
                        more.push(ListItem::Entry(c));
                    }
                }
                more
            };
            for item in &mut kept {
                if let ListItem::Entry(c) = item
                    && let Some((_, Edit::Replace(id, p))) = &c.memory
                    && let Some(source) = records.get(id).filter(|s| {
                        s.project() == Some(p)
                            && s.via == c.via
                            && s.record
                                .as_ref()
                                .is_some_and(|r| (r.kind == Kind::Incident) == c.lesson)
                    })
                {
                    c.session.clone_from(&source.session);
                    c.pane = source.pane;
                }
            }
            if memory {
                items = kept;
            } else {
                items.extend(kept);
            }
        }
        if let Some(related) = self
            .related
            .as_ref()
            .and_then(|panel| panel.items(&items, inbox))
        {
            return related;
        }
        self.leave_related();
        if !memory && !history {
            return self.filtered(items);
        }
        if !memory && !active {
            items = self.filtered(items);
        }
        let total = items.iter().filter(|i| searchable(i)).count();
        if active {
            let now = crate::agent::inbox::now();
            let q = self.search.query.trim().to_lowercase();
            let mut matches = vec![];
            let mut rest = vec![];
            for item in items {
                if let ListItem::Entry(ref c) = item
                    && searchable(&item)
                {
                    if !self.search.accepts(c, self.project.as_ref(), now) {
                        continue;
                    }
                    let project = c.project().map_or("", Project::name);
                    let text = format!(
                        "{} {} {} {} {:?}",
                        c.message, c.context, c.title, project, c.via
                    );
                    if let Some(rank) = score(&q, &text) {
                        matches.push((rank, std::cmp::Reverse(c.at), item));
                    }
                } else if matches!(item, ListItem::Nav(_)) || memory && total == 0 {
                    rest.push(item);
                }
            }
            matches.sort_by_key(|(rank, when, _)| (*rank, *when));
            if matches.is_empty() && (total > 0 || !memory) {
                rest.push(ListItem::Header(
                    "No matches. Try another word or clear the filters.",
                ));
            }
            rest.extend(matches.into_iter().map(|(_, _, item)| item));
            items = rest;
        }
        let hits = items.iter().filter(|i| searchable(i)).count();
        if let Some(ListItem::Nav(nav)) = items.first_mut() {
            nav.search = Some(Bar {
                hits,
                total,
                active,
                memory,
                project_filter: self.project.is_some() && (!memory || self.manage_saved),
                open: self.search.open,
            });
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_identifiers_typos_and_aliases_have_distinct_ranks() {
        let line = "Parcel export preflight M-42 checks row count and manifest";
        assert_eq!(score("parcel export", line), Some(0));
        assert_eq!(score("manifest preflight", line), Some(1));
        assert_eq!(score("row counts", line), Some(1));
        assert_eq!(score("shipping", line), Some(2));
        assert_eq!(score("parcle", line), Some(3));
        assert_eq!(score("prcel", line), Some(3));
        assert_eq!(score("parecel", line), Some(3));
        assert_eq!(score("preflxght", line), Some(3));
        assert_eq!(score("M-43", "M-42"), None);
        assert_eq!(score("id-23453", "ID-23456"), None);
        assert_eq!(score("retry deploy", "Deployment retries"), Some(2));
        assert_eq!(score("parcel security", line), None);
        assert_eq!(score("résumé", "RÉSUMÉ"), Some(0));
    }

    #[test]
    fn search_controls_are_inside_nav_and_have_unique_hit_targets() {
        for w in [254., 312., 426., 684., 807., 848., 1200.] {
            for project_filter in [true, false] {
                let mut bar = Bar {
                    hits: 1,
                    total: 3,
                    active: true,
                    memory: false,
                    project_filter,
                    open: None,
                };
                for g in bar.groups() {
                    bar.open = Some(*g);
                    let nav = Nav {
                        search: Some(bar),
                        ..Default::default()
                    };
                    let r = Rect {
                        x: 30.,
                        y: 51.,
                        w,
                        h: nav.height(w),
                    };
                    let s = Search::default();
                    let l = bar.layout(&s, r);
                    assert!(nav.tabs(r).iter().all(|(_, _, t)| t.y + t.h <= l.field.y));
                    for (rect, hit, _, _) in &l.buttons {
                        assert!(
                            rect.x >= r.x
                                && rect.right() <= r.right() + 0.01
                                && rect.y + rect.h <= r.y + r.h
                        );
                        let (x, y) = rect.centre();
                        assert_eq!(l.hit(x, y), Some(*hit));
                    }
                    assert_eq!(l.hit(l.field.x + 2., l.field.y + 2.), Some(Hit::Field));
                    assert_eq!(
                        l.hit(l.field.right() - 3., l.field.y + 2.),
                        Some(Hit::Reset)
                    );
                }
            }
        }
    }

    #[test]
    fn filters_intersect_and_dates_are_rolling() {
        let mut c = super::super::from_row(None);
        c.via = Origin::Claude;
        c.lesson = true;
        c.at = 500;
        let mut s = Search::default();
        s.click(Hit::Choose(Group::Kind, 2));
        s.click(Hit::Choose(Group::Agent, 1));
        s.click(Hit::Choose(Group::Time, 1));
        assert!(s.accepts(&c, None, 500 + 86400));
        assert!(!s.accepts(&c, None, 501 + 86400));
        s.click(Hit::Choose(Group::Time, 2));
        assert!(s.accepts(&c, None, 501 + 86400));
        c.via = Origin::Codex;
        assert!(!s.accepts(&c, None, 501));
        s.click(Hit::Reset);
        assert!(!s.active() && s.accepts(&c, None, 501));
    }

    #[test]
    fn query_bound_and_grapheme_backspace() {
        let mut s = Search::default();
        s.insert("error\n🔍e\u{301}");
        s.backspace(false);
        assert_eq!(s.query, "error 🔍");
        s.insert(&"λ".repeat(160));
        assert_eq!(s.query.chars().count(), 128);
        s.backspace(true);
        assert!(!s.active());
    }
}
