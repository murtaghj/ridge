//! The latest turn is transient. Only explicit decisions, failures and
//! the user's own log entries are kept across launches.
use super::{
    board::AgentRow,
    hooks::cleaned,
    memory::{Edit, Memory, Project},
};
use crate::pane::PaneId;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub text: String,
    pub decisions: Vec<String>,
    /// An inferred request for input. Only an explicit pin saves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
    pub tasks: Option<usize>,
    pub schedules: Option<usize>,
}

fn plain(s: &str, limit: usize) -> String {
    let safe = s
        .chars()
        .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect::<String>();
    cleaned(safe.trim(), limit)
}

impl Summary {
    pub fn capture(message: &str) -> Self {
        let mut decisions = Vec::new();
        let mut list = false;
        let mut list_indent = None;
        let mut fence = false;
        // Require a deliberate label. Ordinary question marks (and examples
        // in code blocks) must never populate the decision log.
        for line in message.lines() {
            let indent = line.len() - line.trim_start().len();
            let line = line.trim();
            if line.starts_with("```") || line.starts_with("~~~") {
                fence = !fence;
                list = false;
                continue;
            }
            if fence || line.is_empty() {
                continue;
            }
            let bullet = line
                .strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))
                .or_else(|| {
                    let (num, text) = line.split_once(". ")?;
                    num.parse::<u16>().ok().map(|_| text)
                });
            let label = bullet.unwrap_or(line).trim_start_matches(['#', ' ', '*']);
            if label
                .trim_end_matches(['*', ':', ' '])
                .eq_ignore_ascii_case("open decisions")
            {
                list = true;
                list_indent = None;
                continue;
            }
            if list && bullet.is_some() {
                let base = list_indent.get_or_insert(indent);
                if indent > *base {
                    continue;
                }
                *base = indent;
            }
            let question = if let Some((key, text)) = label.split_once(':')
                && (key.eq_ignore_ascii_case("decision")
                    || key.eq_ignore_ascii_case("open decision"))
            {
                text.trim_start_matches(['*', ' '])
            } else if list && bullet.is_some() {
                label
            } else {
                list = false;
                continue;
            };
            // A decision already taken, a "None" placeholder and a list
            // of possible answers are not outstanding questions.
            let question = question.trim_end_matches(['*', ' ', '_']);
            let Some(subject) = question.strip_suffix(['?', '？']) else {
                continue;
            };
            if matches!(
                subject.trim().to_ascii_lowercase().as_str(),
                "" | "none" | "n/a" | "na"
            ) {
                continue;
            }
            let question = plain(question, 400);
            if !question.is_empty() && !decisions.contains(&question) {
                decisions.push(question);
            }
            if decisions.len() == 8 {
                break;
            }
        }
        // Capture the request before compaction. Keep the complete question
        // within the same preview budget even after a very long explanation.
        let (text, suggestion) = if decisions.is_empty()
            && !fence
            && let Some((before, request, followup)) = super::suggestions::closing_request(message)
        {
            let question = plain(request, 400);
            let followup = plain(followup, 480);
            let remaining = 1199
                - question.chars().count()
                - followup.chars().count()
                - usize::from(!followup.is_empty());
            let mut text = plain(before, remaining);
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&question);
            if !followup.is_empty() {
                text.push(' ');
                text.push_str(&followup);
            }
            (text, Some(question))
        } else {
            (plain(message, 1200), None)
        };
        Self {
            text,
            suggestion,
            decisions,
            ..Default::default()
        }
    }

    pub fn from_stop(report: &serde_json::Value) -> Option<Self> {
        let mut info = if let Some(saved) = report.get("ridge_summary") {
            serde_json::from_value(saved.clone()).ok()?
        } else {
            let mut info = Self::capture(
                report["last_assistant_message"]
                    .as_str()
                    .unwrap_or_default(),
            );
            info.tasks = report["background_tasks"].as_array().map(Vec::len);
            info.schedules = report["session_crons"].as_array().map(Vec::len);
            info
        };
        info.bound();
        (info != Self::default()).then_some(info)
    }

    pub fn bound(&mut self) {
        self.text = plain(&self.text, 1200);
        self.decisions.truncate(8);
        for question in &mut self.decisions {
            *question = plain(question, 400);
        }
        self.decisions.retain(|q| !q.is_empty());
        self.suggestion = self.suggestion.take().map(|q| plain(&q, 400)).filter(|q| {
            self.decisions.is_empty() && super::suggestions::matches_preview(&self.text, q)
        });
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Update {
    pub id: u64,
    pub at: u64,
    pub summary: Summary,
    pub failure: bool,
}

impl Update {
    pub fn new(summary: Summary, failure: bool) -> Arc<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Arc::new(Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            at: now(),
            summary,
            failure,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Source {
    pub session: Option<String>,
    pub update: Option<Arc<Update>>,
    pub can_reply: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Decision,
    Incident,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub id: u64,
    pub version: u64,
    /// Oldest version with the same user edits. Repeat reports update
    /// the activity stamp, but do not invalidate a resolution in progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_since: Option<u64>,
    pub kind: Kind,
    pub session: String,
    pub title: String,
    pub text: String,
    pub at: u64,
    pub count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acknowledged: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    // Break ties between resolutions within the same second, even after restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<Project>,
}

impl Record {
    pub fn dismissed(&self) -> bool {
        self.kind == Kind::Decision && self.outcome.as_deref() == Some("")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Acknowledge,
    Dismiss,
    Close,
    Reopen,
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct Log {
    pub next: u64,
    pub entries: Vec<Record>,
    #[serde(skip)]
    pub memory: Memory,
}

impl Log {
    fn add(
        &mut self,
        kind: Kind,
        session: &str,
        title: &str,
        text: &str,
        project: Option<Project>,
    ) {
        let text = plain(text, 1200);
        if text.is_empty() {
            return;
        }
        if let Some(old) = self.entries.iter_mut().find(|e| {
            e.session == session
                && e.project == project
                && e.kind == kind
                && e.text == text
                && e.outcome.is_none()
        }) {
            if kind == Kind::Incident {
                old.acknowledged = None;
                old.repeat_since.get_or_insert(old.version);
                old.count = old.count.saturating_add(1);
                old.version += 1;
                old.at = now();
            }
            return;
        }
        // A retained decision may outlive a cleared history file.
        self.next = self.next.max(self.memory.high_water());
        self.next += 1;
        self.entries.push(Record {
            id: self.next,
            version: 1,
            repeat_since: None,
            kind,
            session: session.into(),
            title: plain(title, 160),
            text,
            at: now(),
            count: 1,
            acknowledged: None,
            outcome: None,
            resolution: None,
            project,
        });
    }

    fn edit(&mut self, id: u64, version: u64, change: Change, note: &str) -> bool {
        let sequence = self
            .entries
            .iter()
            .filter_map(|e| e.resolution)
            .max()
            .unwrap_or_default()
            .saturating_add(1);
        let Some(e) = self.entries.iter_mut().find(|e| e.id == id) else {
            return false;
        };
        if e.version != version
            && !(e.kind == Kind::Incident
                && matches!(change, Change::Acknowledge | Change::Close)
                && e.repeat_since
                    .is_some_and(|first| (first..e.version).contains(&version)))
        {
            return false;
        }
        match change {
            Change::Acknowledge
                if e.kind == Kind::Incident && e.outcome.is_none() && e.acknowledged.is_none() =>
            {
                e.acknowledged = Some(now())
            }
            Change::Dismiss if e.kind == Kind::Decision && e.outcome.is_none() => {
                // An empty outcome is reserved for a dismissal. It can be
                // reopened from History, never kept as a project answer.
                e.resolution = Some(sequence);
                e.outcome = Some(String::new());
            }
            Change::Close if e.outcome.is_none() => {
                let answer = plain(note, 1200);
                if answer.trim().is_empty() {
                    return false;
                }
                e.resolution = Some(sequence);
                e.outcome = Some(answer)
            }
            Change::Reopen if e.outcome.is_some() => {
                // Keep the prior resolution in History.
                let prior = e.clone();
                self.add(
                    prior.kind,
                    &prior.session,
                    &prior.title,
                    &prior.text,
                    prior.project,
                );
                return true;
            }
            _ => return false,
        }
        e.repeat_since = None;
        e.version += 1;
        e.at = now();
        true
    }

    // Bound closed history by resolution time. Never evict pending work.
    fn trim(&mut self) {
        let mut closed: Vec<_> = self
            .entries
            .iter()
            .filter(|e| e.outcome.is_some())
            .map(|e| (e.resolution, e.at, e.id))
            .collect();
        if closed.len() > 300 {
            closed.sort_unstable();
            let expired: std::collections::HashSet<_> =
                closed[..closed.len() - 300].iter().map(|e| e.2).collect();
            self.entries.retain(|e| !expired.contains(&e.id));
        }
    }

    // Keep room for one full UTF-8 answer, its metadata and repeat counters.
    // Under pressure retire the oldest closed history first. Never sacrifice
    // open work or the resolution the user is currently saving.
    fn encode(&mut self, edit: Option<Change>) -> io::Result<Vec<u8>> {
        self.trim();
        self.validate()?;
        let bytes = serde_json::to_vec(self)?;
        let limit = match edit {
            Some(Change::Close | Change::Dismiss) => MAX_LOG,
            // A run of acknowledgements must still leave room for a
            // 1,200-character resolution and its metadata.
            Some(Change::Acknowledge) => MAX_LOG - ANSWER_RESERVE,
            Some(Change::Reopen) | None => MAX_LOG - EDIT_RESERVE,
        };
        if bytes.len() <= limit {
            return Ok(bytes);
        }
        let mut closed: Vec<_> = self
            .entries
            .iter()
            .filter(|r| r.outcome.is_some())
            .collect();
        closed.sort_unstable_by_key(|r| (r.resolution, r.at, r.id));
        if matches!(edit, Some(Change::Close | Change::Dismiss)) {
            closed.pop();
        }
        let mut drop_ids = std::collections::HashSet::new();
        let mut size = bytes.len();
        for record in closed {
            if size <= limit {
                break;
            }
            size = size.saturating_sub(serde_json::to_vec(record)?.len() + 1);
            drop_ids.insert(record.id);
        }
        if size > limit {
            return Err(io::Error::other("inbox full"));
        }
        self.entries.retain(|r| !drop_ids.contains(&r.id));
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() > limit {
            return Err(io::Error::other("inbox full"));
        }
        Ok(bytes)
    }

    pub(super) fn validate(&self) -> io::Result<()> {
        let mut ids = std::collections::HashSet::new();
        if !self.memory.valid()
            || self.next >= i64::MAX as u64
            || self.entries.iter().any(|r| {
                r.version == 0
                    || r.repeat_since
                        .is_some_and(|first| first == 0 || first >= r.version)
                    || r.version >= i64::MAX as u64
                    || r.id == 0
                    || r.id > self.next
                    || !ids.insert(r.id)
            })
        {
            return Err(io::Error::other("invalid log"));
        }
        Ok(())
    }
}

#[derive(Default)]
enum Store {
    #[default]
    Memory,
    #[cfg(unix)]
    Legacy(PathBuf),
    #[cfg(unix)]
    Encrypted(std::rc::Rc<super::encrypted::Database>),
    Unavailable,
}

#[derive(Default)]
pub struct Inbox {
    log: Log,
    store: Store,
    revision: u64,
    #[cfg(unix)]
    watch: Option<Watch>,
    seen: HashMap<PaneId, ObservedTurn>,
    origins: HashMap<PaneId, (u64, Project)>,
    pending: VecDeque<Observation>,
    pins: Vec<Pin>,
    retry: super::persistence::SaveTimer,
    pub unsaved: bool,
    pub overflow: bool,
    pub memory_error: Option<&'static str>,
    pub deliveries: HashMap<u64, Delivery>,
}

struct Pin {
    session: String,
    title: String,
    text: String,
    project: Option<Project>,
    source: Option<(PaneId, u64)>,
}

// Plain profiles can have several windows owned by separate processes.
// Atomic writes replace the inode. Only reload on a real change, and
// sample before the initial read so a concurrent write cannot be missed.
#[cfg(unix)]
struct Watch {
    next: Instant,
    stamps: [Option<(u64, u64, i64, i64)>; 2],
}

#[cfg(unix)]
impl Watch {
    fn sample(dir: &Path, now: Instant) -> Self {
        use std::os::unix::fs::MetadataExt;
        let stamps = ["inbox.json", "project-memory.json"].map(|name| {
            let m = dir.join(name).symlink_metadata().ok()?;
            Some((m.dev(), m.ino(), m.ctime(), m.ctime_nsec()))
        });
        Self { next: now + std::time::Duration::from_secs(3), stamps }
    }
}

/// Shared by windows for one turn. No dismissal data goes into the log.
struct ObservedTurn {
    id: u64,
    dismissed: bool,
    incident_saved: bool,
}

struct Observation {
    pane: PaneId,
    project: Option<Project>,
    session: String,
    title: String,
    update: Arc<Update>,
}

pub struct Delivery {
    pub pane: PaneId,
    pub since: Instant,
    pub result: Option<bool>,
    pub session: String,
    pub answer: Option<(u64, u64, String)>,
}

impl Delivery {
    pub fn recording_failed(&self) -> bool {
        self.result == Some(true) && self.answer.is_some()
    }
}

pub const ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

impl Inbox {
    pub fn open(home: &Path) -> Self {
        #[cfg(unix)]
        if let Ok(dir) = super::storage::support_dir(home) {
            let watch = Some(Watch::sample(&dir, Instant::now()));
            let log = read(&dir);
            return Self {
                watch,
                store: Store::Legacy(dir),
                unsaved: log.is_err(),
                log: log.unwrap_or_default(),
                ..Self::default()
            };
        }
        Self {
            store: Store::Unavailable,
            unsaved: true,
            ..Self::default()
        }
    }

    #[cfg(unix)]
    pub(super) fn encrypted(db: std::rc::Rc<super::encrypted::Database>, log: Log) -> Self {
        Self {
            store: Store::Encrypted(db),
            log,
            ..Self::default()
        }
    }

    pub fn records(&self) -> &[Record] {
        &self.log.entries
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn pending_pin(&self) -> Option<&str> {
        self.pins.first().map(|p| p.title.as_str())
    }

    pub(crate) fn unrecorded(&self, record: &Record) -> Option<&str> {
        if record.outcome.is_some() { return None; }
        self.deliveries.values().find_map(|d| {
            let (id, version, text) = d.answer.as_ref()?;
            (d.recording_failed() && d.session == record.session && *id == record.id
                && *version == record.version).then_some(text.as_str())
        })
    }

    pub fn memory(&self) -> Option<&Memory> {
        if matches!(self.store, Store::Memory | Store::Unavailable) {
            return None;
        }
        Some(&self.log.memory)
    }

    // A separate Ridge may have changed a plain profile. Read its current
    // policy under the writer lock, never fall back to cached grants.
    pub fn lookup(&self, project: &Project, query: &str) -> String {
        self.memory_request(project, Some(query))
    }

    pub fn memory_request(&self, project: &Project, query: Option<&str>) -> String {
        self.memory_answer(project, query).map_or_else(|| "[]".into(), |a| a.json)
    }

    pub(crate) fn memory_answer(&self, project: &Project, query: Option<&str>) -> Option<super::memory::Answer> {
        self.try_memory_answer(project, query).ok().flatten()
    }

    pub(crate) fn try_memory_answer(&self, project: &Project, query: Option<&str>) -> io::Result<Option<super::memory::Answer>> {
        match &self.store {
            #[cfg(unix)]
            Store::Legacy(dir) => {
                let _guard = lock(dir)?;
                Ok(read_memory(dir)?.answer(project, query))
            }
            #[cfg(unix)]
            Store::Encrypted(_) => Ok(self.log.memory.answer(project, query)),
            _ => Ok(None),
        }
    }

    pub fn refresh(&mut self) {
        #[cfg(unix)]
        if let Store::Legacy(dir) = &self.store {
            match lock(dir).and_then(|_guard| Ok((read(dir)?, Watch::sample(dir, Instant::now())))) {
                Ok((log, watch)) => {
                    self.watch = Some(watch);
                    self.revision += 1;
                    self.log = log;
                    self.memory_error = None;
                }
                Err(_) => {
                    self.memory_error = Some("Could not refresh memory. Reopen Needs You to retry.")
                }
            }
        }
    }

    pub(crate) fn refresh_deadline(&self) -> Option<Instant> {
        #[cfg(unix)]
        if let Some(watch) = &self.watch { return Some(watch.next); }
        None
    }

    #[cfg(unix)]
    fn poll_changes(&mut self, now: Instant) {
        let (Store::Legacy(dir), Some(old)) = (&self.store, &mut self.watch) else { return };
        if now < old.next { return; }
        let current = Watch::sample(dir, now);
        old.next = current.next;
        if current.stamps == old.stamps { return; }
        // If the writer still holds its lock, keep the old stamps and retry.
        if let Ok(_guard) = lock(dir) {
            match read(dir) {
                Ok(log) => {
                    self.log = log;
                    self.memory_error = None;
                    self.revision += 1;
                    *old = current;
                }
                Err(_) => self.memory_error = Some("Could not refresh memory. Check the saved files."),
            }
        }
    }

    pub fn edit_memory(
        &mut self,
        revision: u64,
        edit: &Edit,
        text: &str,
    ) -> Result<(), &'static str> {
        if self.memory().is_none() {
            return Err("Project memory unavailable.");
        }
        const FAILED: &str = "Could not save. The previous setting is still in effect.";
        let mut save = || {
            #[cfg(unix)]
            let _guard;
            #[cfg(unix)]
            if let Store::Legacy(dir) = &self.store {
                _guard = lock(dir).map_err(|_| FAILED)?;
                self.log = read(dir).map_err(|_| FAILED)?;
            }
            // A stale view can revoke access, never grant it or overwrite an edit.
            if self.log.memory.revision != revision
                && !matches!(edit, Edit::Global(false) | Edit::Project(_, false))
            {
                return Err("Memory changed. Check the latest entry.");
            }
            let mut next = self.log.memory.clone();
            next.apply(edit, text, &self.log.entries)?;
            if next == self.log.memory {
                return Ok(());
            }
            if !next.valid() {
                return Err(FAILED);
            }
            let bytes = serde_json::to_vec(&next).map_err(|_| FAILED)?;
            // Leave space for turning projects off even after a large save.
            let limit = match edit {
                Edit::Keep(..)
                | Edit::Replace(..)
                | Edit::Lesson(..)
                | Edit::Link(..)
                | Edit::Supersede(..) => MAX_LOG - 64 * 1024,
                _ => MAX_LOG,
            };
            if bytes.len() > limit
                && bytes.len()
                    > serde_json::to_vec(&self.log.memory)
                        .map_err(|_| FAILED)?
                        .len()
            {
                return Err("Memory full. Retire decisions first.");
            }
            match &self.store {
                #[cfg(unix)]
                Store::Legacy(dir) => write_json(dir, "project-memory.json", &bytes),
                #[cfg(unix)]
                Store::Encrypted(db) => db.save_memory(&next),
                _ => return Err(FAILED),
            }
            .map_err(|_| FAILED)?;
            self.log.memory = next;
            Ok(())
        };
        let result = save();
        self.revision += 1;
        self.memory_error = result.as_ref().err().copied();
        result
    }

    // A user edit succeeds only after commit. An automatic observation
    // can be retried independently without repeating any provider action.
    fn commit(&mut self, edit: Option<Change>, apply: impl FnOnce(&mut Log) -> bool) -> io::Result<bool> {
        #[cfg(unix)]
        let _lock;
        let mut next = match &self.store {
            Store::Unavailable => return Err(io::Error::other("log unavailable")),
            #[cfg(unix)]
            Store::Legacy(dir) => {
                _lock = lock(dir)?;
                read(dir)?
            }
            _ => self.log.clone(),
        };
        let changed = apply(&mut next);
        if changed {
            let bytes = next.encode(edit)?;
            match &self.store {
                #[cfg(unix)]
                Store::Legacy(dir) => write_json(dir, "inbox.json", &bytes)?,
                #[cfg(unix)]
                Store::Encrypted(db) => db.save_log(&self.log, &next)?,
                _ => {}
            }
        }
        self.revision += 1;
        #[cfg(unix)]
        if let Store::Legacy(dir) = &self.store {
            self.watch = Some(Watch::sample(dir, Instant::now()));
        }
        self.log = next;
        Ok(changed)
    }

    fn change(&mut self, edit: Option<Change>, apply: impl FnOnce(&mut Log) -> bool) -> bool {
        let result = self.commit(edit, apply);
        self.unsaved = result.is_err() || !self.pending.is_empty() || !self.pins.is_empty();
        result.unwrap_or(false)
    }

    pub fn edit(&mut self, id: u64, version: u64, change: Change, note: &str) -> bool {
        self.change(Some(change), |log| log.edit(id, version, change, note))
    }

    pub fn pin(&mut self, session: &str, title: &str, text: &str) {
        self.pin_from(session, title, text, None);
    }

    pub fn dismiss_suggestion(&mut self, pane: PaneId, update: u64) {
        if let Some(turn) = self.seen.get_mut(&pane)
            && turn.id == update
        {
            turn.dismissed = true;
            self.revision += 1;
        }
    }

    pub fn suggestion_dismissed(&self, pane: PaneId, update: u64) -> bool {
        self.seen.get(&pane).is_some_and(|turn| turn.id == update && turn.dismissed)
    }

    pub fn origin(&self, pane: PaneId, update: u64) -> Option<&Project> {
        self.origins.get(&pane).filter(|(turn, _)| *turn == update).map(|(_, p)| p)
    }

    pub fn pin_from(
        &mut self,
        session: &str,
        title: &str,
        text: &str,
        source: Option<(PaneId, u64)>,
    ) {
        let project = source.and_then(|(id, turn)| {
            self.origins
                .get(&id)
                .filter(|(t, _)| *t == turn)
                .map(|(_, p)| p.clone())
        });
        if self.pins.iter().any(|p| p.session == session && p.project == project && p.text == text) {
            return;
        }
        if self.pins.len() >= 128 {
            self.overflow = true;
            return;
        }
        self.pins.push(Pin { session: session.into(), title: plain(title, 160),
            text: text.into(), project, source });
        // The panel may already be showing a generic save failure. Publish
        // the pin title even when the next commit cannot acquire the lock.
        self.revision += 1;
        self.flush(true);
    }

    pub fn observe(&mut self, row: &AgentRow) {
        self.observe_in(row, None)
    }

    pub fn observe_in(&mut self, row: &AgentRow, project: Option<Project>) {
        let Some(update) = &row.source.update else {
            return;
        };
        if self.seen.get(&row.pane).is_some_and(|turn| turn.id == update.id) {
            return;
        }
        self.seen.insert(row.pane, ObservedTurn { id: update.id, dismissed: false, incident_saved: false });
        self.origins.remove(&row.pane);
        if let Some(p) = &project {
            self.origins.insert(row.pane, (update.id, p.clone()));
        }
        if !update.failure && update.summary.decisions.is_empty() {
            return;
        }
        if self.pending.len() >= 128 {
            self.overflow = true;
            return;
        }
        self.pending.push_back(Observation {
            pane: row.pane,
            project,
            session: key(row),
            title: plain(&row.title, 160),
            update: update.clone(),
        });
        self.flush(false);
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.retry.deadline()
    }

    pub fn flush(&mut self, force: bool) {
        let now = Instant::now();
        if (self.pending.is_empty() && self.pins.is_empty()) || (!force && !self.retry.due(now)) {
            return;
        }
        let batch = std::mem::take(&mut self.pending);
        let pins = std::mem::take(&mut self.pins);
        if self.change(None, |log| {
            for pin in &pins {
                log.add(Kind::Decision, &pin.session, &pin.title, &pin.text, pin.project.clone());
            }
            for Observation {
                project,
                session,
                title,
                update,
                ..
            } in &batch
            {
                if update.failure {
                    let reason = plain(&update.summary.text, 1200);
                    let reason = if reason.is_empty() { "Failed without a message" } else { &reason };
                    log.add(Kind::Incident, session, title, reason, project.clone());
                }
                for text in &update.summary.decisions {
                    log.add(Kind::Decision, session, title, text, project.clone());
                }
            }
            true
        }) {
            for pin in pins {
                if let Some((pane, update)) = pin.source {
                    self.dismiss_suggestion(pane, update);
                }
            }
            for item in batch {
                if item.update.failure && let Some(turn) = self.seen.get_mut(&item.pane)
                    && turn.id == item.update.id {
                    turn.incident_saved = true;
                }
            }
            self.retry = Default::default();
        } else {
            self.pending = batch;
            self.pins = pins;
            self.retry.failed(now);
        }
    }

    pub fn sync(&mut self, rows: &[AgentRow]) {
        #[cfg(unix)]
        self.poll_changes(Instant::now());
        self.flush(false);
        let len = self.deliveries.len();
        self.deliveries
            .retain(|_, d| d.since.elapsed() < std::time::Duration::from_secs(120)
                || (d.recording_failed() && d.answer.as_ref().is_some_and(|(id,v,_)|
                    self.log.entries.iter().any(|r| r.id == *id && r.version == *v && r.outcome.is_none()))));
        if len != self.deliveries.len() { self.revision += 1; }
        if self.seen.len() > rows.len() + 16 {
            self.origins
                .retain(|p, _| rows.iter().any(|r| r.pane == *p));
            self.seen.retain(|p, _| rows.iter().any(|r| r.pane == *p));
        }
        for row in rows {
            self.observe(row);
        }
    }

    pub fn received(&mut self, ticket: u64, pane: PaneId, session: &str, accepted: bool) {
        let Some(d) = self.deliveries.get_mut(&ticket) else {
            return;
        };
        if d.pane != pane || session != d.session || d.result.is_some() {
            return;
        }
        d.result = Some(accepted);
        self.revision += 1;
        if accepted
            && let Some((id, version, text)) = d.answer.take()
            && !self.edit(id, version, Change::Close, &text)
        {
            self.deliveries.get_mut(&ticket).unwrap().answer = Some((id, version, text));
        }
    }

    /// The log owns the count only after this exact failure has committed.
    /// From then on acknowledging or resolving it also silences the live row.
    pub(crate) fn incident_saved(&self, row: &AgentRow) -> bool {
        row.mark == super::status::Mark::Failed && row.source.update.as_ref().is_some_and(|u|
            u.failure && self.seen.get(&row.pane).is_some_and(|turn| turn.id == u.id && turn.incident_saved))
    }

    pub fn waiting_count(&self, rows: &[AgentRow]) -> usize {
        self.attention() + rows.iter().filter(|row|
            super::board::needs_answer(row) && !self.incident_saved(row)).count()
    }

    pub fn attention(&self) -> usize {
        self.records()
            .iter()
            .filter(|e| e.outcome.is_none() && e.acknowledged.is_none())
            .count()
    }
}

pub fn key(row: &AgentRow) -> String {
    if let (Some(provider), Some(id)) = (row.provider, row.source.session.as_deref())
        && super::valid_session_id(id)
    {
        return format!("{}-{id}", provider.program());
    }
    static RUN: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    let run = RUN.get_or_init(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    });
    format!("local-{run}-{}", row.pane.0)
}

pub(super) const MAX_LOG: usize = 4 * 1024 * 1024;
const ANSWER_RESERVE: usize = 5 * 1024;
const EDIT_RESERVE: usize = 8 * 1024;

#[cfg(unix)]
pub(super) fn write_json(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(dir.join(name))?;
    Ok(())
}

#[cfg(unix)]
pub(super) fn read(dir: &Path) -> io::Result<Log> {
    let mut log = read_history(dir)?;
    log.memory = read_memory(dir)?;
    Ok(log)
}

// Older Ridge versions rewrite inbox.json without unknown fields. Keep
// policy and reviewed text independent of their history retention.
#[cfg(unix)]
fn read_memory(dir: &Path) -> io::Result<Memory> {
    let m: Memory = read_json(&dir.join("project-memory.json"))?;
    if !m.valid() {
        return Err(io::Error::other("invalid project memory"));
    }
    Ok(m)
}

#[cfg(unix)]
fn read_history(dir: &Path) -> io::Result<Log> {
    let log: Log = read_json(&dir.join("inbox.json"))?;
    log.validate()?;
    Ok(log)
}

#[cfg(unix)]
fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    use std::{
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
        result => result?,
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.mode() & 0o077 != 0 || meta.len() > MAX_LOG as u64 {
        return Err(io::Error::other("unsafe inbox"));
    }
    Ok(serde_json::from_reader(io::BufReader::new(
        file.take(MAX_LOG as u64),
    ))?)
}

// A concurrently spawning child can still hold a duplicate of the file
// description until exec. Release our lock at the end of the transaction
// instead of waiting for the last descriptor to close.
#[cfg(unix)]
pub(super) struct InboxLock(std::fs::File);

#[cfg(unix)]
impl Drop for InboxLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[cfg(unix)]
pub(super) fn lock(dir: &Path) -> io::Result<InboxLock> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("inbox.lock"))?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("unsafe inbox lock"));
    }
    file.try_lock()?;
    Ok(InboxLock(file))
}

#[cfg(all(unix, test))]
#[test]
fn a_locked_pin_is_retried_once_and_other_instances_follow_changes() {
    let home = tempfile::tempdir().unwrap();
    let mut a = Inbox::open(home.path());
    let mut b = Inbox::open(home.path());
    let dir = super::storage::support_dir(home.path()).unwrap();
    let guard = lock(&dir).unwrap();
    a.unsaved = true;
    let before = a.revision();
    for _ in 0..2 {
        a.pin("codex-test", "Review", "Ready?");
    }
    assert_ne!(before, a.revision());
    assert_eq!(a.pending_pin(), Some("Review"));
    assert!(a.unsaved && a.deadline().is_some());
    assert_eq!(a.pins.len(), 1);
    drop(guard);
    a.flush(true);
    assert!(!a.unsaved && a.pending_pin().is_none());
    b.poll_changes(b.refresh_deadline().unwrap());
    assert_eq!(b.attention(), 1);
    let revision = b.revision();
    b.poll_changes(b.refresh_deadline().unwrap());
    assert_eq!(b.revision(), revision);
    assert!(a.edit(1, 1, Change::Close, "Yes"));
    b.poll_changes(b.refresh_deadline().unwrap());
    assert_eq!(b.attention(), 0);
}

#[cfg(all(unix, test))]
#[test]
fn completed_inbox_transaction_releases_lock_even_with_a_duplicate_descriptor() {
    let dir = tempfile::tempdir().unwrap();
    let guard = lock(dir.path()).unwrap();
    let duplicate = guard.0.try_clone().unwrap();
    assert!(lock(dir.path()).is_err());
    drop(guard);
    let next = lock(dir.path()).unwrap();
    drop(duplicate);
    assert!(lock(dir.path()).is_err());
    drop(next);
}

#[test]
fn even_a_full_log_leaves_room_for_answers_without_losing_open_questions() {
    let mut log = Log::default();
    let question = "🌍".repeat(1190);
    let mut bytes = 0;
    while bytes < MAX_LOG - EDIT_RESERVE - 5200 {
        log.add(
            Kind::Decision,
            "session",
            "title",
            &format!("{}{question}", log.next),
            None,
        );
        bytes += serde_json::to_vec(log.entries.last().unwrap())
            .unwrap()
            .len()
            + 1;
    }
    let open = log.entries.len();
    let mut size = log.encode(None).unwrap().len();
    assert!(size <= MAX_LOG - EDIT_RESERVE);
    let mut extra = log.clone();
    for i in 0..3 {
        extra.add(
            Kind::Incident,
            "other",
            "title",
            &format!("{i}{question}"),
            None,
        );
    }
    assert!(extra.encode(None).is_err());
    let mut acknowledged = log.clone();
    for incident in &mut acknowledged.entries {
        size -= serde_json::to_vec(incident).unwrap().len();
        incident.kind = Kind::Incident;
        incident.acknowledged = Some(now());
        size += serde_json::to_vec(incident).unwrap().len();
        if size > MAX_LOG - ANSWER_RESERVE {
            break;
        }
    }
    assert!(size < MAX_LOG);
    assert!(acknowledged.encode(Some(Change::Acknowledge)).is_err());
    for id in 1..=8 {
        assert!(log.edit(id, 1, Change::Close, &question));
        let bytes = log.encode(Some(Change::Close)).unwrap();
        assert!(bytes.len() <= MAX_LOG);
        assert_eq!(
            log.entries.iter().filter(|r| r.outcome.is_none()).count(),
            open - id as usize
        );
        assert!(
            log.entries
                .iter()
                .any(|r| r.id == id && r.outcome.as_ref() == Some(&question))
        );
    }
}
