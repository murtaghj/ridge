//! Explore connections inside Needs You without turning suggested matches
//! into stored relationships or marking other inbox cards as seen.
use super::{Action, Card, Edit, Editor, Inbox, Kind, ListItem, Nav, Project, from_row};
use crate::agent::{connections::Relation, memory::Memory, relevance::Match};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    project: Project,
    id: Option<u64>,
    matches: Vec<Match>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Role {
    #[default]
    None,
    Source(Box<Source>),
    Root(bool),
    Target {
        id: u64,
        revision: u64,
        label: &'static str,
        actions: Vec<Action>,
    },
    Prior,
}

impl Role {
    pub(super) fn label(&self) -> Option<&'static str> {
        match self {
            Self::Target { label, .. } => Some(label),
            Self::Prior => Some("Superseded"),
            _ => None,
        }
    }
    pub(super) fn controls(&self) -> Option<Vec<Action>> {
        match self {
            Self::Root(true) => Some(vec![Action::Back, Action::Browse]),
            Self::Root(false) => Some(vec![Action::Back]),
            Self::Target { actions, .. } => Some(actions.clone()),
            Self::Prior => Some(vec![Action::Inspect]),
            _ => None,
        }
    }
}

fn note(card: &mut Card, text: &str) {
    if !card.background.is_empty() {
        card.background.push_str("   ·   ");
    }
    card.background.push_str(text);
}

// Build the private adjacency list once per inbox update. Parse each kept
// entry at most once, and only in projects with a question to match.
#[derive(Default)]
pub(super) struct Index<'a> {
    memory: Option<&'a Memory>,
    links: HashMap<u64, Vec<(u64, Relation)>>,
    versions: HashMap<u64, usize>,
    projects: HashMap<Project, crate::agent::relevance::Corpus<'a>>,
}
impl<'a> Index<'a> {
    pub fn new(inbox: &'a Inbox) -> Self {
        let Some(m) = inbox.memory().filter(|m| !m.off && inbox.memory_error.is_none()) else {
            return Self::default();
        };
        let mut index = Self { memory: Some(m), ..Self::default() };
        let projects: HashMap<_, _> = inbox
            .records()
            .iter()
            .filter_map(|r| Some((r.id, r.project.as_ref()?)))
            .chain(m.kept.iter().map(|k| (k.id, &k.project)))
            .collect();
        for (a, b, relation) in m.connections.pairs() {
            if projects.contains_key(&a) && projects.get(&a) == projects.get(&b) {
                index.links.entry(a).or_default().push((b, relation));
                index.links.entry(b).or_default().push((a, relation));
            }
        }
        for id in m.connections.versions() {
            *index.versions.entry(id).or_default() += 1;
        }
        index
    }

    pub fn decorate(&mut self, card: &mut Card, p: &Project, id: Option<u64>) {
        let Some(memory) = self.memory.filter(|m| m.enabled(p)) else { return };
        let closed = card.record.as_ref().is_some_and(|r| r.outcome.is_some());
        let mut matches = if closed {
            vec![]
        } else {
            self.projects
                .entry(p.clone())
                .or_insert_with(|| crate::agent::relevance::Corpus::new(memory, p))
                .related(id, &card.message, card.record.as_ref().is_some_and(|r| r.kind == Kind::Incident))
        };
        if let Some(id) = id {
            let mut linked = 0;
            let mut conflict = false;
            for &(peer, relation) in self.links.get(&id).into_iter().flatten() {
                matches.retain(|m| m.id != peer);
                linked += 1;
                conflict |= relation == Relation::Conflict;
            }
            if conflict {
                note(card, "Flagged conflict");
            } else if linked > 0 {
                note(card, &format!("{linked} linked"));
            }
            let versions = self.versions.get(&id).copied().unwrap_or_default();
            if versions > 0 {
                note(
                    card,
                    &format!(
                        "{versions} earlier {}",
                        if versions == 1 { "version" } else { "versions" }
                    ),
                );
            }
        }
        if let Some(m) = matches.first()
            && let Some(k) = memory.saved(p, m.id)
        {
            let label = if m.possible_conflict
                && !card.lesson
                && !card.record.as_ref().is_some_and(|r| r.kind == Kind::Incident)
            {
                "Possible conflict"
            } else if k.lesson {
                "Related lesson"
            } else {
                "Related decision"
            };
            note(card, &format!("{label}  ·  {}", k.text));
        }
        if id.is_some() || !matches.is_empty() {
            card.related = Role::Source(Box::new(Source { project: p.clone(), id, matches }));
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Panel {
    stamp: (bool, u64),
    project: Project,
    id: Option<u64>,
    pub browse: bool,
    pub offset: f32,
    hidden: HashSet<u64>,
}

impl Panel {
    pub fn open(card: &Card, offset: f32) -> Option<Self> {
        let Role::Source(s) = &card.related else { return None };
        if !s.project.current() {
            return None;
        }
        Some(Self {
            stamp: card.stamp().0,
            project: s.project.clone(),
            id: s.id,
            browse: false,
            offset,
            hidden: HashSet::new(),
        })
    }

    pub fn hide(&mut self, card: &Card) {
        if let Role::Target { id, .. } = card.related {
            self.hidden.insert(id);
        }
    }

    pub fn items(&self, items: &[ListItem], inbox: &Inbox) -> Option<Vec<ListItem>> {
        let p = &self.project;
        let m = inbox.memory().filter(|m| m.enabled(p) && inbox.memory_error.is_none())?;
        let mut root = items.iter().find_map(|item| match item {
            ListItem::Entry(c)
                if c.stamp().0 == self.stamp
                    && matches!(&c.related, Role::Source(s) if s.project==*p && s.id==self.id) =>
            {
                Some(c.clone())
            }
            _ => None,
        })?;
        let Role::Source(s) = &root.related else { return None };
        let records: HashMap<_, _> = inbox
            .records()
            .iter()
            .filter(|r| r.project.as_ref() == Some(p))
            .map(|r| (r.id, r))
            .collect();
        let current = self.id.and_then(|id| m.saved(p, id));
        let origin = self.id.and_then(|id| records.get(&id).copied());
        let session = origin.map_or(root.session.as_str(), |r| r.session.as_str());
        let can_draft = root.suggested
            || root
                .record
                .as_ref()
                .is_some_and(|r| r.kind == Kind::Decision && r.outcome.is_none());
        let can_conflict =
            current.map_or_else(|| origin.is_some_and(|r| r.kind == Kind::Decision), |k| !k.lesson);
        let mut groups: [Vec<ListItem>; 5] = Default::default();
        let mut seen = HashSet::new();
        if let Some(id) = self.id {
            seen.insert(id);
        }
        let mut add = |id: u64, group: usize, label: &'static str, existing: Option<Relation>| {
            if !seen.insert(id) {
                return;
            }
            let kept = m.saved(p, id);
            let r = records.get(&id).copied();
            if kept.is_none() && r.is_none() {
                return;
            }
            let mut c = from_row(None);
            let mut actions = vec![];
            if let Some(k) = kept {
                c.message = k.text.clone();
                c.at = k.at;
                c.title = format!(
                    "{}  ·  {:?}",
                    if k.lesson { "Kept lesson" } else { "Kept decision" },
                    k.via
                );
                c.lesson = k.lesson;
                if can_draft {
                    actions.push(Action::UseDraft);
                }
            } else if let Some(r) = r {
                c.message = r.text.clone();
                c.context = r.outcome.clone().unwrap_or_default();
                c.at = r.at;
                c.title = if r.kind == Kind::Decision { "Decision" } else { "Incident" }.into();
            }
            if let Some(r) = r {
                if let Some(k) = kept {
                    let via = format!("{:?}", k.via);
                    if !r.title.to_lowercase().starts_with(&via.to_lowercase()) {
                        c.title.push_str(&format!("  ·  {}", r.title));
                    } else if let Some((_, task)) = r.title.split_once(" — ") {
                        c.title.push_str(&format!("  ·  {task}"));
                    }
                } else {
                    c.title.push_str(&format!("  ·  {}", r.title));
                }
                if r.session == session
                    && !session.is_empty()
                    && !session.starts_with("local-")
                    && group != 2
                {
                    note(&mut c, "Same session");
                }
            }
            if self.id.is_some() {
                if existing.is_some() {
                    actions.push(Action::Unlink);
                } else {
                    actions.push(Action::Link);
                    if can_conflict
                        && kept.map_or_else(
                            || r.is_some_and(|r| r.kind == Kind::Decision),
                            |k| !k.lesson,
                        )
                    {
                        actions.push(Action::Conflict);
                    }
                }
                if current.is_some_and(|k| !k.lesson) && kept.is_some_and(|k| !k.lesson) {
                    actions.push(Action::Supersede);
                }
            }
            if group == 1 {
                actions.push(Action::Hide);
            }
            if actions.is_empty() {
                actions.push(Action::Inspect);
            }
            c.related = Role::Target { id, revision: m.revision, label, actions };
            groups[group].push(ListItem::Entry(c));
        };
        if let Some(id) = self.id {
            if let Some(next) = m.connections.successor(id) {
                add(next, 0, "Current decision", None);
            }
            for (peer, kind) in m.connections.for_item(id) {
                add(
                    peer,
                    0,
                    if kind == Relation::Conflict { "Flagged conflict" } else { "Linked" },
                    Some(kind),
                );
            }
        }
        for hit in &s.matches {
            if !self.hidden.contains(&hit.id) {
                add(
                    hit.id,
                    1,
                    if hit.possible_conflict && (can_conflict || root.suggested) {
                        "Possible conflict"
                    } else {
                        "Suggested match"
                    },
                    None,
                );
            }
        }
        if !session.is_empty() && !session.starts_with("local-") {
            for r in inbox
                .records()
                .iter()
                .rev()
                .filter(|r| r.project.as_ref() == Some(p) && r.session == session)
            {
                add(r.id, 2, "Same session", None);
            }
        }
        if self.browse {
            for k in m.kept.iter().rev().filter(|k| k.project == *p) {
                add(k.id, 4, "Project memory", None);
            }
            for r in inbox.records().iter().rev().filter(|r| r.project.as_ref() == Some(p)) {
                add(r.id, 4, "Project history", None);
            }
        }
        if let Some(id) = self.id {
            for prev in m.connections.history(id) {
                let mut c = from_row(None);
                c.at = prev.at;
                c.message = prev.text.clone();
                c.title = format!("{:?}  ·  Local history", prev.via);
                c.related = Role::Prior;
                groups[3].push(ListItem::Entry(c));
            }
        }
        root.related = Role::Root(!self.browse);
        root.background = format!("{}  ·  Links and previous versions are private", p.name());
        if let Some(k) = current
            && root.record.is_some()
        {
            let outcome = root.record.as_ref().and_then(|r| r.outcome.as_deref());
            if outcome != Some(k.text.as_str()) {
                if !root.context.is_empty() {
                    root.context.push(' ');
                }
                root.context.push_str(&format!("Kept wording  ·  {}", k.text));
            }
        }
        let mut out = vec![
            ListItem::Nav(Nav { memory: true, ..Default::default() }),
            ListItem::Header("RELATED"),
            ListItem::Entry(root),
        ];
        for (header, group) in [
            "LINKED",
            "SUGGESTED  ·  CHECK BEFORE USING",
            "FROM THIS SESSION",
            "PREVIOUS VERSIONS",
            "OTHER PROJECT ITEMS",
        ]
        .into_iter()
        .zip(groups)
        {
            if !group.is_empty() {
                out.push(ListItem::Header(header));
                out.extend(group);
            }
        }
        if out.len() == 3 {
            out.push(ListItem::Header(if self.browse {
                "No other items in this project."
            } else {
                "No matches. Browse the project to find related items."
            }));
        }
        Some(out)
    }

    /// A suggested match can populate a draft only for the original open turn.
    /// Edits are separately confirmed and the store rechecks the revision on commit.
    pub fn editor(
        &self,
        items: &[ListItem],
        target: &Card,
        action: Action,
        memory: &Memory,
    ) -> Option<Editor> {
        let Role::Target { id, revision, actions, .. } = &target.related else { return None };
        if !actions.contains(&action)
            || *revision != memory.revision
            || !memory.enabled(&self.project)
            || !self.project.current()
        {
            return None;
        }
        let mut root = items.iter().find_map(|item| match item {
            ListItem::Entry(c)
                if matches!(c.related, Role::Root(_)) && c.stamp().0 == self.stamp =>
            {
                Some(c.clone())
            }
            _ => None,
        })?;
        let p = self.project.clone();
        if action == Action::UseDraft {
            let k = memory.saved(&p, *id)?;
            if k.text != target.message {
                return None;
            }
            let draft = if root.direct {
                Action::Reply
            } else if root.pane.is_some() {
                Action::Draft
            } else {
                Action::Record
            };
            let mut editor = Editor::new(root, draft);
            editor.insert(&k.text);
            return Some(editor);
        }
        let source = self.id?;
        let (op, reason) = match action {
            Action::Link => (
                Edit::Link(p, source, *id, Some(Relation::Related)),
                "Link these two items privately?",
            ),
            Action::Conflict => (
                Edit::Link(p, source, *id, Some(Relation::Conflict)),
                "Flag these decisions for review? This does not change what agents can read.",
            ),
            Action::Unlink => (
                Edit::Link(p, source, *id, None),
                "Remove this private link? Both items will remain.",
            ),
            Action::Supersede => (
                Edit::Supersede(p, source, *id),
                "Use the first decision going forward? The second moves to private history and leaves agent lookups.",
            ),
            _ => return None,
        };
        let first =
            memory.saved(&self.project, source).map_or(root.message.as_str(), |k| k.text.as_str());
        root.message = format!("{reason}\n\n1. {first}\n\n2. {}", target.message);
        root.title = self.project.name().into();
        root.context.clear();
        root.memory = Some((*revision, op));
        Some(Editor::new(root, action))
    }
}
