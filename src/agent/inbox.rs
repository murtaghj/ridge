//! The latest turn is transient. Only explicit decisions, failures and
//! the user's own log entries are kept across launches.
use super::{board::AgentRow, hooks::cleaned};
use crate::pane::PaneId;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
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
        let mut fence = false;
        // Require a deliberate label. Ordinary question marks (and examples
        // in code blocks) must never populate the decision log.
        for line in message.lines() {
            let line = line.trim();
            if line.starts_with("```") || line.starts_with("~~~") {
                fence = !fence;
                list = false;
                continue;
            }
            if fence || line.is_empty() {
                continue;
            }
            let bullet = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).or_else(|| {
                let (num, text) = line.split_once(". ")?;
                num.parse::<u16>().ok().map(|_| text)
            });
            let label = bullet.unwrap_or(line).trim_start_matches(['#', ' ', '*']);
            if label
                .trim_end_matches(['*', ':', ' '])
                .eq_ignore_ascii_case("open decisions")
            {
                list = true;
                continue;
            }
            let question = if let Some((key, text)) = label.split_once(':')
                && (key.eq_ignore_ascii_case("decision") || key.eq_ignore_ascii_case("open decision"))
            {
                text.trim_start_matches(['*', ' '])
            } else if list && bullet.is_some() {
                label
            } else {
                list = false;
                continue;
            };
            let question = plain(question, 400);
            if !question.is_empty() && !decisions.contains(&question) {
                decisions.push(question);
            }
            if decisions.len() == 8 {
                break;
            }
        }
        Self {
            text: plain(message, 1200),
            decisions,
            ..Default::default()
        }
    }

    pub fn from_stop(report: &serde_json::Value) -> Option<Self> {
        let mut info = if let Some(saved) = report.get("ridge_summary") {
            serde_json::from_value(saved.clone()).ok()?
        } else {
            let mut info = Self::capture(report["last_assistant_message"].as_str().unwrap_or_default());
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
    pub kind: Kind,
    pub session: String,
    pub title: String,
    pub text: String,
    pub at: u64,
    pub count: u32,
    pub acknowledged: Option<u64>,
    pub outcome: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Acknowledge,
    Close,
    Reopen,
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Log {
    next: u64,
    entries: Vec<Record>,
}

impl Log {
    fn add(&mut self, kind: Kind, session: &str, title: &str, text: &str) {
        let text = plain(text, 1200);
        if text.is_empty() {
            return;
        }
        if let Some(old) = self
            .entries
            .iter_mut()
            .find(|e| e.session == session && e.kind == kind && e.text == text && e.outcome.is_none())
        {
            if kind == Kind::Incident {
                old.count = old.count.saturating_add(1);
                old.version += 1;
                old.at = now();
            }
            return;
        }
        self.next += 1;
        self.entries.push(Record {
            id: self.next,
            version: 1,
            kind,
            session: session.into(),
            title: plain(title, 160),
            text,
            at: now(),
            count: 1,
            acknowledged: None,
            outcome: None,
        });
    }

    fn edit(&mut self, id: u64, version: u64, change: Change, note: &str) -> bool {
        let Some(e) = self.entries.iter_mut().find(|e| e.id == id && e.version == version) else {
            return false;
        };
        match change {
            Change::Acknowledge if e.kind == Kind::Incident && e.outcome.is_none() && e.acknowledged.is_none() => {
                e.acknowledged = Some(now())
            }
            Change::Close if e.outcome.is_none() && !note.trim().is_empty() => e.outcome = Some(plain(note, 1200)),
            Change::Reopen if e.outcome.is_some() => {
                // Keep the prior resolution in History.
                let prior = e.clone();
                self.add(prior.kind, &prior.session, &prior.title, &prior.text);
                return true;
            }
            _ => return false,
        }
        e.version += 1;
        e.at = now();
        true
    }
}

#[derive(Default)]
pub struct Inbox {
    log: Log,
    dir: Option<PathBuf>,
    seen: HashMap<PaneId, u64>,
    pub unsaved: bool,
    pub deliveries: HashMap<u64, Delivery>,
}

pub struct Delivery {
    pub pane: PaneId,
    pub since: Instant,
    pub result: Option<bool>,
    pub session: String,
    pub answer: Option<(u64, u64, String)>,
}
pub const ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

impl Inbox {
    pub fn open(home: &Path) -> Self {
        #[cfg(unix)]
        if let Ok(dir) = super::storage::support_dir(home) {
            return match read(&dir) {
                Ok(log) => Self {
                    log,
                    dir: Some(dir),
                    ..Self::default()
                },
                Err(_) => Self {
                    unsaved: true,
                    ..Self::default()
                },
            };
        }
        Self {
            unsaved: true,
            ..Self::default()
        }
    }

    pub fn records(&self) -> &[Record] {
        &self.log.entries
    }

    // Re-read under a separate lock so a second running Ridge never
    // silently clobbers entries made in the first. On damage or write
    // failure, stay in memory and leave the original file untouched.
    fn change(&mut self, apply: impl Fn(&mut Log) -> bool) -> bool {
        #[cfg(unix)]
        if let Some(dir) = &self.dir {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let setup = || -> io::Result<_> {
                let lock = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(dir.join("inbox.lock"))?;
                lock.try_lock()?;
                Ok((lock, read(dir)?))
            };
            if let Ok((_lock, mut log)) = setup() {
                let changed = apply(&mut log);
                if changed {
                    let mut remaining = 300usize;
                    log.entries.reverse();
                    log.entries.retain(|e| {
                        e.outcome.is_none() || {
                            let keep = remaining > 0;
                            remaining = remaining.saturating_sub(1);
                            keep
                        }
                    });
                    log.entries.reverse();
                    let write = || -> io::Result<()> {
                        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
                        let data = serde_json::to_vec(&log)?;
                        if data.len() > MAX_LOG {
                            return Err(io::Error::other("inbox full"));
                        }
                        tmp.write_all(&data)?;
                        tmp.as_file().sync_all()?;
                        tmp.persist(dir.join("inbox.json"))?;
                        Ok(())
                    };
                    if write().is_err() {
                        self.dir = None;
                        self.unsaved = true;
                    }
                }
                self.log = log;
                return changed;
            }
            self.dir = None;
            self.unsaved = true;
        }
        apply(&mut self.log)
    }

    pub fn edit(&mut self, id: u64, version: u64, change: Change, note: &str) -> bool {
        self.change(|log| log.edit(id, version, change, note))
    }

    pub fn pin(&mut self, session: &str, title: &str, text: &str) {
        self.change(|log| {
            log.add(Kind::Decision, session, title, text);
            true
        });
    }

    pub fn observe(&mut self, row: &AgentRow) {
        let Some(update) = &row.source.update else { return };
        if self.seen.insert(row.pane, update.id) == Some(update.id) {
            return;
        }
        if !update.failure && update.summary.decisions.is_empty() {
            return;
        }
        let session = key(row);
        self.change(|log| {
            if update.failure {
                log.add(Kind::Incident, &session, &row.title, &update.summary.text);
            }
            for text in &update.summary.decisions {
                log.add(Kind::Decision, &session, &row.title, text);
            }
            true
        });
    }

    pub fn sync(&mut self, rows: &[AgentRow]) {
        self.deliveries
            .retain(|_, d| d.since.elapsed() < std::time::Duration::from_secs(120));
        if self.seen.len() > rows.len() + 16 {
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
        if accepted && let Some((id, version, text)) = d.answer.take() {
            self.edit(id, version, Change::Close, &text);
        }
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

#[cfg(unix)]
const MAX_LOG: usize = 4 * 1024 * 1024;

#[cfg(unix)]
fn read(dir: &Path) -> io::Result<Log> {
    use std::{
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("inbox.json"))
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Log::default()),
        result => result?,
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.mode() & 0o077 != 0 || meta.len() > MAX_LOG as u64 {
        return Err(io::Error::other("unsafe inbox"));
    }
    Ok(serde_json::from_reader(file.take(MAX_LOG as u64))?)
}
