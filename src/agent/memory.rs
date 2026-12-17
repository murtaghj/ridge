//! Only reviewed answers and lessons become project memory. No transcript or
//! request text is part of the query result.
use super::connections::{Connections, Relation};
mod lookup;
pub(crate) use lookup::Lookup;
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Project {
    root: PathBuf,
    dev: u64,
    inode: u64,
    created: Option<std::time::SystemTime>,
}

impl Project {
    pub fn name(&self) -> &str {
        self.root.file_name().and_then(|n| n.to_str()).unwrap_or("project")
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn current(&self) -> bool {
        Self::at(&self.root).as_ref() == Some(self)
    }

    #[cfg(not(unix))]
    pub fn at(_: &Path) -> Option<Self> {
        None
    }

    /// A .git file alone cannot bind an unrelated checkout to a project.
    /// Check both sides of the worktree registration and the common directory.
    #[cfg(unix)]
    pub fn at(cwd: &Path) -> Option<Self> {
        use std::{fs, os::unix::fs::MetadataExt};
        if !cwd.is_absolute() {
            return None;
        }
        let cwd = cwd.canonicalize().ok()?;
        for root in cwd.ancestors().take(64) {
            let dot = root.join(".git");
            let meta = match dot.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                r => r.ok()?,
            };
            let common = if meta.is_dir() {
                dot
            } else if meta.is_file() {
                let admin = pointer(&dot, "gitdir: ")?;
                let common = pointer(&admin.join("commondir"), "")?;
                if common.file_name()? != ".git"
                    || admin.parent()? != common.join("worktrees")
                    || pointer(&admin.join("gitdir"), "")? != dot
                    || !admin.join("HEAD").symlink_metadata().ok()?.is_file()
                {
                    return None;
                }
                common
            } else {
                return None;
            };
            let m = fs::symlink_metadata(&common).ok()?;
            if !m.is_dir()
                || !common.join("HEAD").symlink_metadata().ok()?.is_file()
                || !common.join("objects").symlink_metadata().ok()?.is_dir()
                || !common.join("refs").symlink_metadata().ok()?.is_dir()
            {
                return None;
            }
            let root = common.parent()?;
            if root.to_str()?.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            }) {
                return None;
            }
            return Some(Self {
                root: root.into(),
                dev: m.dev(),
                inode: m.ino(),
                created: m.created().ok(),
            });
        }
        None
    }
}

#[cfg(unix)]
fn pointer(file: &Path, prefix: &str) -> Option<PathBuf> {
    use std::{io::Read, os::unix::fs::OpenOptionsExt};
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file)
        .ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    f.take(4097).read_to_string(&mut text).ok()?;
    if text.len() > 4096 {
        return None;
    }
    let path = text.trim_end_matches(['\n', '\r']).strip_prefix(prefix)?;
    if path.is_empty() || path.contains(['\n', '\r']) {
        return None;
    }
    file.parent()?.join(path).canonicalize().ok()
}

pub const LIMIT: usize = 50;
pub const MAX_TEXT: usize = 800;
pub const MAX_QUERY: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub id: u64,
    #[serde(default)]
    pub lesson: bool,
    pub project: Project,
    pub text: String,
    pub at: u64,
    pub via: Origin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Origin {
    Claude,
    Codex,
    Ridge,
}

impl Origin {
    pub fn from_session(session: &str) -> Self {
        if session.starts_with("claude-") {
            Self::Claude
        } else if session.starts_with("codex-") {
            Self::Codex
        } else {
            Self::Ridge
        }
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    pub revision: u64,
    pub off: bool,
    pub disabled: Vec<Project>,
    pub kept: Vec<Kept>,
    #[serde(default)]
    pub connections: Connections,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Global(bool),
    Project(Project, bool),
    Keep(u64, Project),
    Lesson(u64, Project),
    Replace(u64, Project),
    Retire(u64, Project),
    Link(Project, u64, u64, Option<Relation>),
    Supersede(Project, u64, u64),
}

impl Memory {
    // A mount can acquire a different device number. Revocations follow
    // the canonical path, while granting access to notes still requires
    // the full identity of the original checkout.
    pub fn disabled_for(&self, p: &Project) -> bool {
        self.disabled.iter().any(|old| old.root == p.root)
    }

    pub fn enabled(&self, p: &Project) -> bool {
        !self.off && !self.disabled_for(p)
    }

    pub fn valid(&self) -> bool {
        let mut seen = std::collections::HashSet::new();
        let mut counts = std::collections::HashMap::new();
        self.connections.valid(&self.kept)
            && self.kept.iter().all(|e| {
                let n = counts.entry(&e.project).or_insert(0);
                *n += 1;
                e.id > 0
                    && e.id < i64::MAX as u64
                    && seen.insert(e.id)
                    && *n <= LIMIT
                    && valid_text(&e.text)
            })
    }

    pub fn apply(
        &mut self,
        edit: &Edit,
        draft: &str,
        records: &[super::inbox::Record],
    ) -> Result<(), &'static str> {
        use Edit::*;
        const CHANGED: &str = "Project or decision changed. Reopen Needs You.";
        let revision = self.revision.checked_add(1).ok_or(CHANGED)?;
        match edit {
            Global(on) => self.off = !on,
            Project(p, on) => {
                if !p.current() {
                    return Err(CHANGED);
                }
                self.disabled.retain(|old| old.root != p.root);
                if !on {
                    self.disabled.push(p.clone())
                }
            }
            Link(p, a, b, kind) => self.connect(p, *a, *b, *kind, records)?,
            Supersede(p, current, old) => self.supersede(p, *current, *old, records)?,
            Keep(id, p) | Lesson(id, p) | Replace(id, p) | Retire(id, p) => {
                if !matches!(edit, Retire(..)) && (!p.current() || !self.enabled(p)) {
                    return Err(CHANGED);
                }
                let text = draft.trim();
                if !matches!(edit, Retire(..)) && !shareable(text) {
                    return Err("Use a single line of up to 800 bytes without hidden characters.");
                }
                let mut lesson = matches!(edit, Lesson(..));
                let via = if matches!(edit, Keep(..) | Lesson(..)) {
                    let record = records
                        .iter()
                        .find(|r| {
                            r.id == *id
                                && r.project.as_ref() == Some(p)
                                && (r.kind == super::inbox::Kind::Incident) == lesson
                                && r.outcome.is_some()
                                && !r.dismissed()
                        })
                        .ok_or(CHANGED)?;
                    if self.kept.iter().any(|k| k.id == *id)
                        || self.connections.successor(*id).is_some()
                    {
                        return Err(CHANGED);
                    }
                    if self.kept.iter().filter(|k| k.project == *p).count() >= LIMIT {
                        return Err("Project full. Retire an item in Memory first.");
                    }
                    Origin::from_session(&record.session)
                } else {
                    let i = self
                        .kept
                        .iter()
                        .position(|k| k.id == *id && k.project == *p)
                        .ok_or(CHANGED)?;
                    if matches!(edit, Replace(..)) && self.kept[i].text == text {
                        return Ok(());
                    }
                    let old = self.kept.remove(i);
                    lesson = old.lesson;
                    if matches!(edit, Retire(..)) {
                        self.connections.remove(*id);
                    } else if old.text != text {
                        self.connections.archive(*id, &old);
                    }
                    old.via
                };
                if !matches!(edit, Retire(..)) {
                    self.kept.push(Kept {
                        id: *id,
                        lesson,
                        project: p.clone(),
                        text: text.into(),
                        at: super::inbox::now(),
                        via,
                    });
                }
            }
        }
        self.revision = revision;
        Ok(())
    }

    pub fn query(&self, p: &Project, term: &str) -> String {
        self.answer(p, Some(term)).map_or_else(|| "[]".into(), |a| a.json)
    }

    pub(super) fn answer(&self, p: &Project, term: Option<&str>) -> Option<Answer> {
        if !self.enabled(p) || !p.current() {
            return None;
        }
        let revision = self.revision;
        let Some(term) = term else {
            return Some(Answer { json: "true".into(), count: 0, revision });
        };
        if term.len() > MAX_QUERY {
            return Some(Answer { json: "[]".into(), count: 0, revision });
        }
        let mut rows = Vec::new();
        for k in self.ranked(p, term).into_iter().filter(|k| shareable(&k.text)) {
            // Explicit wire format. Never serialize the storage object or private metadata.
            let field = if k.lesson { "lesson" } else { "decision" };
            rows.push(serde_json::json!({(field):k.text,"via":k.via,"unix_time":k.at}));
            if serde_json::to_string(&rows).unwrap().len() > 2048 {
                rows.pop();
                break;
            }
        }
        Some(Answer { json: serde_json::to_string(&rows).unwrap(), count: rows.len(), revision })
    }
}

// The count and revision travel with the exact wire response, even if
// another Ridge process has edited the plain profile since the last refresh.
pub(crate) struct Answer {
    pub json: String,
    count: usize,
    revision: u64,
}

// Preserve access to older profiles so a user can edit or retire an old
// entry. Apply the stricter display rules on new saves and agent reads.
#[test]
fn a_device_change_does_not_unmute_a_project_or_reidentify_notes() {
    let mut p = Project { root: "/repo".into(), dev: 1, inode: 2, created: None };
    let mut m = Memory::default();
    m.disabled.push(p.clone());
    p.dev += 1;
    assert_ne!(p, m.disabled[0]);
    assert!(!m.enabled(&p));
    p.root = "/elsewhere".into();
    assert!(m.enabled(&p));
}

fn shareable(text: &str) -> bool {
    text.len() <= MAX_TEXT && super::command::displayable(text)
}

pub(super) fn valid_text(t: &str) -> bool {
    !t.trim().is_empty()
        && t.len() <= MAX_TEXT
        && !t
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
