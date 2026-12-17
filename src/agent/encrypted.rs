//! Opt-in, single-writer SQLCipher profile. Only the GUI process owns
//! the unlocked connection. No key travels over a hook or into a pane.
use super::{
    inbox::{self, Log, Record},
    persistence::valid_snapshot,
    sessions::{self, HistoryEntry, Snapshot},
    storage,
};
use crate::pane::PaneId;
use rusqlite::{Connection, OpenFlags, OptionalExtension, ffi, params};
use std::{
    cell::Cell,
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

const SCHEMA: i64 = 1;
const FILE: &str = "ridge.db";
const LOCKED: &str = "Cannot unlock Ridge. Check the passphrase or restore a known good backup.";
const INVALID: &str = "Invalid Ridge profile. Nothing was imported or reset.";
const MAX_INPUT: u64 = 32 * 1024 * 1024;

fn error(s: &'static str) -> io::Error {
    io::Error::other(s)
}
fn sql(err: rusqlite::Error) -> io::Error {
    // Keep diagnostics useful without including SQL or bound values.
    match err.sqlite_error_code() {
        Some(ffi::ErrorCode::DiskFull) => error("Not enough disk space for Ridge."),
        Some(ffi::ErrorCode::DatabaseCorrupt) => error("Damaged Ridge database."),
        Some(ffi::ErrorCode::NotADatabase) => locked(),
        Some(ffi::ErrorCode::ReadOnly) => error("Ridge database is read-only."),
        Some(ffi::ErrorCode::DatabaseBusy) => error("Ridge database is busy."),
        _ => error("Ridge database operation failed"),
    }
}

fn locked() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, LOCKED)
}

pub(crate) struct Database {
    conn: Connection,
    // Drop the connection before allowing another process to start.
    _lock: File,
    first_snapshot: Cell<bool>,
}

#[derive(Default)]
pub(super) struct Data {
    pub log: Log,
    pub snapshot: Snapshot,
    pub history: Vec<HistoryEntry>,
    pub running: bool,
}

fn directory(home: &Path) -> io::Result<PathBuf> {
    Ok(storage::support_dir(home)?.join("encrypted"))
}

fn exists(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

// A missing database in an enabled profile is damage, never a request
// to create a new one or write into the legacy profile.
pub(super) fn enabled(home: &Path) -> io::Result<bool> {
    let root = storage::support_dir(home)?;
    if exists(&root.join("encrypted.enabled"))? {
        return Ok(true);
    }
    let dir = root.join("encrypted");
    if !exists(&dir)? {
        return Ok(false);
    }
    storage::check_directory(&dir, 0o077)?;
    exists(&dir.join(FILE))
}

// Local launches take a shared lock for their lifetime. Exclusive creation
// spans the mode check, legacy reads and publication, including fresh starts.
pub(super) fn gate(home: &Path, creating: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(storage::support_dir(home)?.join("storage.lock"))?;
    if !file.metadata()?.is_file() {
        return Err(error(INVALID));
    }
    if creating {
        file.try_lock()
            .map_err(|_| error("Quit other Ridge windows before enabling encryption."))?;
        let dir = storage::socket_dir(home)?;
        let alive = |pid: u32| {
            i32::try_from(pid).is_ok_and(|pid| {
                // SAFETY: signal zero probes process existence without signalling.
                (unsafe { libc::kill(pid, 0) }) == 0
            })
        };
        if !crate::hook_server::other_ridges(&dir, std::process::id(), alive).is_empty()
            || crate::hook_server::another_ridge_is_running() {
            return Err(error(
                "Quit other Ridge windows before enabling encryption.",
            ));
        }
    } else {
        file.try_lock_shared()
            .map_err(|_| error("Ridge storage setup in progress. Try again when it finishes."))?;
    }
    Ok(file)
}

fn lock(dir: &Path) -> io::Result<File> {
    storage::check_directory(dir, 0o077)?;
    let lock = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("profile.lock"))?;
    if !lock.metadata()?.is_file() {
        return Err(error(INVALID));
    }
    lock.try_lock()
        .map_err(|_| error("Encrypted Ridge is already open. Quit the other instance first."))?;
    Ok(lock)
}

fn keyed(path: &Path, pass: &str) -> io::Result<Connection> {
    if pass.trim().is_empty() || pass.len() > 4096 || pass.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Enter your Ridge passphrase.",
        ));
    }
    let meta = path.symlink_metadata()?;
    // SAFETY: geteuid takes no arguments.
    if !meta.is_file()
        || meta.mode() & 0o077 != 0
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.nlink() != 1
    {
        return Err(error("Unsafe Ridge database file."));
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(sql)?;
    // Domain separation also prevents a passphrase shaped like x'...' from
    // being interpreted as a raw key and skipping SQLCipher's passphrase KDF.
    let mut key = Zeroizing::new(Vec::with_capacity(pass.len() + 32));
    key.extend_from_slice(b"Ridge profile v1:");
    let mut utf8 = Zeroizing::new([0u8; 4]);
    for c in pass.nfc() {
        key.extend_from_slice(c.encode_utf8(&mut *utf8).as_bytes());
    }
    // SAFETY: conn is exclusively owned here. sqlite3_key copies the bytes
    // synchronously. The length is bounded above and the pointer is live.
    let rc = unsafe { ffi::sqlite3_key(conn.handle(), key.as_ptr().cast(), key.len() as i32) };
    drop(key);
    if rc != ffi::SQLITE_OK {
        return Err(locked());
    }
    let version: String = conn
        .query_row("PRAGMA cipher_version", [], |r| r.get(0))
        .map_err(sql)?;
    if !version.starts_with("4.") {
        return Err(error("SQLCipher 4 required."));
    }
    conn.execute_batch(
        "PRAGMA cipher_compatibility = 4;
        PRAGMA temp_store = MEMORY;
        PRAGMA trusted_schema = OFF;
        PRAGMA fullfsync = ON;
        PRAGMA synchronous = FULL;",
    )
    .map_err(|_| locked())?;
    conn.busy_timeout(Duration::from_millis(100)).map_err(sql)?;
    Ok(conn)
}

fn parse_snapshot(text: &str) -> io::Result<Snapshot> {
    let v = serde_json::from_str(text).map_err(|_| error(INVALID))?;
    if !valid_snapshot(&v) {
        return Err(error(INVALID));
    }
    Ok(sessions::from_value(&v))
}

fn parse_history(text: &str) -> io::Result<Vec<HistoryEntry>> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|_| error(INVALID))?;
    let rows = v["history"].as_array().ok_or_else(|| error(INVALID))?;
    let history = sessions::history_from_json(text);
    if rows.len() != history.len() || !rows.iter().all(|r| valid_snapshot(&r["snapshot"])) {
        return Err(error(INVALID));
    }
    Ok(history)
}

fn read_legacy(path: &Path) -> io::Result<Option<String>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    let meta = file.metadata()?;
    // SAFETY: geteuid takes no arguments.
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.len() > MAX_INPUT {
        return Err(error(INVALID));
    }
    let mut text = String::new();
    file.take(MAX_INPUT + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_INPUT {
        return Err(error(INVALID));
    }
    Ok(Some(text))
}

fn import(home: &Path, conn: &Connection) -> io::Result<Data> {
    let mut data = Data {
        log: inbox::read(&storage::support_dir(home)?)?,
        ..Default::default()
    };
    let config = home.join(".config");
    let ridge = config.join("ridge");
    let scroll = ridge.join("scrollback");
    for dir in [&config, &ridge, &scroll] {
        if exists(dir)? {
            storage::check_directory(dir, 0o022)?;
        }
    }
    if let Some(text) = read_legacy(&sessions::sessions_path(home))? {
        data.snapshot = parse_snapshot(&text)?;
        data.running = !data.snapshot.windows.is_empty();
        for id in data
            .snapshot
            .windows
            .iter()
            .flat_map(|w| &w.tabs)
            .filter(|t| t.agent.is_none())
            .filter_map(|t| t.id)
        {
            if let Some(text) = read_legacy(&scroll.join(format!("{id}.txt")))? {
                conn.execute("INSERT INTO scrollback VALUES(?1, ?2)", params![id, text])
                    .map_err(sql)?;
            }
        }
    }
    if let Some(text) = read_legacy(&sessions::history_path(home))? {
        data.history = parse_history(&text)?;
    }
    Ok(data)
}

fn upsert(conn: &Connection, e: &Record) -> io::Result<()> {
    let bytes = serde_json::to_vec(e)?;
    conn.execute(
        "INSERT INTO inbox(id, record) VALUES(?1, ?2) ON CONFLICT(id) DO UPDATE SET record=excluded.record",
        params![e.id, bytes],
    )
    .map_err(sql)?;
    Ok(())
}

// Keep project policy and curated notes in the same transaction and
// encrypted profile as the log. Older profiles acquire the table lazily.
fn save_memory(conn: &Connection, memory: &super::memory::Memory) -> io::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS project_memory(
            slot INTEGER PRIMARY KEY CHECK(slot=1), data BLOB NOT NULL
        )",
    )
    .map_err(sql)?;
    conn.execute(
        "INSERT OR REPLACE INTO project_memory VALUES(1,?1)",
        [serde_json::to_vec(memory)?],
    )
    .map_err(sql)?;
    Ok(())
}

impl Database {
    // Publish only a committed, re-opened and verified database. Aborting at
    // any earlier point leaves the legacy files authoritative and unchanged.
    pub(super) fn create(home: &Path, pass: &str, copy: bool) -> io::Result<()> {
        if pass.trim().nfc().count() < 15 {
            return Err(error("Passphrase too short."));
        }
        let _gate = gate(home, true)?;
        let root = storage::support_dir(home)?;
        let _inbox = copy.then(|| inbox::lock(&root)).transpose()?;
        let dir = directory(home)?;
        storage::create_directory(&dir, 0o077)?;
        let _guard = lock(&dir)?;
        if enabled(home)? {
            return Err(error(
                "Ridge encryption is already enabled. Use ridge --unlock.",
            ));
        }
        // Never let SQLite recover a new database using another profile's
        // journal. Preserve the old files for recovery, even dangling links.
        for suffix in ["-journal", "-wal", "-shm"] {
            if exists(&dir.join(format!("{FILE}{suffix}")))? {
                return Err(error("Old database files found. Back up the encrypted folder and recover the previous profile before creating a new one."));
            }
        }
        let staged = tempfile::Builder::new()
            .prefix(".creating-")
            .tempfile_in(&dir)?;
        {
            let mut conn = keyed(staged.path(), pass)?;
            let tx = conn.transaction().map_err(sql)?;
            tx.execute_batch("PRAGMA application_id = 1380533319;
                PRAGMA user_version = 1;
                CREATE TABLE inbox(id INTEGER PRIMARY KEY, record BLOB NOT NULL);
                CREATE TABLE sessions(slot INTEGER PRIMARY KEY CHECK(slot=1), highwater INTEGER NOT NULL,
                    snapshot TEXT NOT NULL, history TEXT NOT NULL, running INTEGER NOT NULL);
                CREATE TABLE scrollback(pane INTEGER PRIMARY KEY, content TEXT NOT NULL);").map_err(sql)?;
            let data = if copy {
                import(home, &tx)?
            } else {
                Data::default()
            };
            save_memory(&tx, &data.log.memory)?;
            for record in &data.log.entries {
                upsert(&tx, record)?;
            }
            tx.execute(
                "INSERT INTO sessions VALUES(1,?1,?2,?3,?4)",
                params![
                    data.log.next,
                    sessions::to_json(&data.snapshot),
                    sessions::history_to_json(&data.history),
                    data.running
                ],
            )
            .map_err(sql)?;
            tx.commit().map_err(sql)?;
        }
        Self::verify(&keyed(staged.path(), pass)?)?;
        staged.as_file().sync_all()?;
        staged.persist_noclobber(dir.join(FILE))?;
        let finish = || -> io::Result<()> {
            File::open(dir)?.sync_all()?;
            File::create_new(root.join("encrypted.enabled"))?.sync_all()?;
            File::open(root)?.sync_all()
        };
        finish().map_err(|_|error("Encrypted database published but setup could not finish. Do not create again. Check disk space and use ridge --unlock."))?;
        Ok(())
    }

    /// An offline copy under the same writer lock. Recover a hot journal
    /// before copying, then independently decrypt and verify the staged file.
    pub(super) fn backup(home: &Path, pass: &str, destination: &Path) -> io::Result<()> {
        let dir = directory(home)?;
        let _guard = lock(&dir)?;
        let source = dir.join(FILE);
        let conn = keyed(&source, pass)?;
        Self::verify(&conn)?;
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .map_err(sql)?;
        if mode != "delete" {
            return Err(error("Unsupported journal mode. Backup cancelled."));
        }
        let destination = std::path::absolute(destination)?;
        let parent = destination
            .parent()
            .ok_or_else(|| error("Supply a new backup file name."))?
            .canonicalize()?;
        if parent == dir {
            return Err(error("Save backups outside the active profile directory."));
        }
        let mut tmp = tempfile::NamedTempFile::new_in(&parent)?;
        io::copy(&mut File::open(&source)?, tmp.as_file_mut())?;
        tmp.as_file().sync_all()?;
        Self::verify(&keyed(tmp.path(), pass)?)?;
        tmp.persist_noclobber(destination)?;
        File::open(parent).and_then(|dir|dir.sync_all()).map_err(|_|error(
            "Encrypted backup published but directory sync failed. Verify the copy on a local disk."
        ))?;
        Ok(())
    }

    fn verify(conn: &Connection) -> io::Result<Data> {
        let app: i64 = conn
            .query_row("PRAGMA application_id", [], |r| r.get(0))
            .map_err(|_| locked())?;
        let schema: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(sql)?;
        if app != 1380533319 || schema != SCHEMA {
            return Err(error("Unsupported Ridge database or schema."));
        }
        let check: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .map_err(sql)?;
        if check != "ok" {
            return Err(error(INVALID));
        }
        let (next, snapshot, history, running): (u64, String, String, bool) = conn
            .query_row(
                "SELECT highwater,snapshot,history,running FROM sessions WHERE slot=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(sql)?;
        conn.prepare("SELECT pane,content FROM scrollback")
            .map_err(sql)?;
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='project_memory')",
            [],
            |r|r.get(0),
        ).map_err(sql)?;
        let memory = if exists {
            let bytes: Vec<u8> = conn
                .query_row("SELECT data FROM project_memory WHERE slot=1", [], |r| {
                    r.get(0)
                })
                .map_err(sql)?;
            if bytes.len() > super::inbox::MAX_LOG {
                return Err(error(INVALID));
            }
            serde_json::from_slice(&bytes).map_err(|_| error(INVALID))?
        } else {
            Default::default()
        };
        let mut log = Log {
            memory,
            next,
            entries: vec![],
        };
        let mut stmt = conn
            .prepare("SELECT id,record FROM inbox ORDER BY id")
            .map_err(sql)?;
        let mut rows = stmt.query([]).map_err(sql)?;
        while let Some(row) = rows.next().map_err(sql)? {
            let bytes: Vec<u8> = row.get(1).map_err(sql)?;
            let record: Record = serde_json::from_slice(&bytes).map_err(|_| error(INVALID))?;
            if row.get::<_, u64>(0).map_err(sql)? != record.id {
                return Err(error(INVALID));
            }
            log.entries.push(record);
        }
        log.validate()?;
        Ok(Data {
            log,
            snapshot: parse_snapshot(&snapshot)?,
            history: parse_history(&history)?,
            running,
        })
    }

    pub(super) fn unlock(home: &Path, pass: &str) -> io::Result<(Self, Data)> {
        let dir = directory(home)?;
        let guard = lock(&dir)?;
        let file = dir.join(FILE);
        if file.symlink_metadata()?.len() == 0 {
            return Err(error(INVALID));
        }
        let conn = keyed(&file, pass)?;
        let data = Self::verify(&conn)?;
        conn.execute("UPDATE sessions SET running=1 WHERE slot=1", [])
            .map_err(sql)?;
        Ok((
            Self {
                conn,
                _lock: guard,
                first_snapshot: Cell::new(true),
            },
            data,
        ))
    }

    pub(super) fn save_memory(&self, memory: &super::memory::Memory) -> io::Result<()> {
        let tx = self.conn.unchecked_transaction().map_err(sql)?;
        save_memory(&tx, memory)?;
        tx.commit().map_err(sql)
    }

    pub(super) fn save_log(&self, old: &Log, new: &Log) -> io::Result<()> {
        let tx = self.conn.unchecked_transaction().map_err(sql)?;
        let mut previous: HashMap<_, _> = old.entries.iter().map(|r| (r.id, r)).collect();
        for entry in &new.entries {
            if previous.remove(&entry.id) != Some(entry) {
                upsert(&tx, entry)?;
            }
        }
        for id in previous.keys() {
            tx.execute("DELETE FROM inbox WHERE id=?1", [id])
                .map_err(sql)?;
        }
        tx.execute("UPDATE sessions SET highwater=?1 WHERE slot=1", [new.next])
            .map_err(sql)?;
        tx.commit().map_err(sql)
    }

    pub(super) fn remember(&self, history: &[HistoryEntry]) -> io::Result<()> {
        self.conn
            .execute(
                "UPDATE sessions SET history=?1 WHERE slot=1",
                [sessions::history_to_json(history)],
            )
            .map_err(sql)?;
        Ok(())
    }

    pub(super) fn save(
        &self,
        snapshot: &Snapshot,
        text: &[(PaneId, u64, String)],
    ) -> io::Result<()> {
        let tx = self.conn.unchecked_transaction().map_err(sql)?;
        // Pane numbers restart with each process. Old text must never appear
        // under a new pane if the process dies between these two save timers.
        if self.first_snapshot.get() {
            tx.execute("DELETE FROM scrollback", []).map_err(sql)?;
        }
        let open: Vec<_> = snapshot
            .windows
            .iter()
            .flat_map(|w| &w.tabs)
            .filter(|t| t.agent.is_none())
            .filter_map(|t| t.id)
            .collect();
        Self::update_text(&tx, text, &open)?;
        tx.execute(
            "UPDATE sessions SET snapshot=?1 WHERE slot=1",
            [sessions::to_json(snapshot)],
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)?;
        self.first_snapshot.set(false);
        Ok(())
    }

    pub(super) fn load_text(&self, id: u64) -> io::Result<Option<String>> {
        self.conn
            .query_row("SELECT content FROM scrollback WHERE pane=?1", [id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(sql)
    }

    pub(super) fn write_text(
        &self,
        changed: &[(PaneId, u64, String)],
        open: &[u64],
    ) -> io::Result<()> {
        if self.first_snapshot.get() {
            return Err(error("Snapshot not yet committed."));
        }
        let tx = self.conn.unchecked_transaction().map_err(sql)?;
        Self::update_text(&tx, changed, open)?;
        tx.commit().map_err(sql)
    }

    fn update_text(
        tx: &Connection,
        changed: &[(PaneId, u64, String)],
        open: &[u64],
    ) -> io::Result<()> {
        for (id, _, text) in changed {
            tx.execute(
                "INSERT OR REPLACE INTO scrollback VALUES(?1,?2)",
                params![id.0, text],
            )
            .map_err(sql)?;
        }
        let ids = tx
            .prepare("SELECT pane FROM scrollback")
            .map_err(sql)?
            .query_map([], |r| r.get::<_, u64>(0))
            .map_err(sql)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(sql)?;
        for id in ids {
            if !open.contains(&id) {
                tx.execute("DELETE FROM scrollback WHERE pane=?1", [id])
                    .map_err(sql)?;
            }
        }
        Ok(())
    }

    pub(super) fn clean(&self) -> io::Result<()> {
        self.conn
            .execute("UPDATE sessions SET running=0 WHERE slot=1", [])
            .map_err(sql)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::inbox::{Change, Inbox};
    use std::{fs, rc::Rc};

    const PASS: &str = "test-only synthetic password";
    const SECRET: &str = "never_plain_marker_04e34a690c";

    #[test]
    fn create_preserves_orphaned_recovery_files() {
        for suffix in ["-journal", "-wal", "-shm"] {
            let home = tempfile::tempdir().unwrap();
            let dir = directory(home.path()).unwrap();
            storage::create_directory(&dir, 0o077).unwrap();
            let file = dir.join(format!("{FILE}{suffix}"));
            std::fs::write(&file, b"pending").unwrap();
            let err = Database::create(home.path(), PASS, false).unwrap_err();
            assert!(err.to_string().contains("Old database files"));
            assert_eq!(std::fs::read(file).unwrap(), b"pending");
            assert!(!enabled(home.path()).unwrap());
        }
    }

    fn snapshot() -> Snapshot {
        let snap = sessions::from_value(&serde_json::json!({"windows":[{
            "tabs":[{"id":7,"cwd":"/tmp","title":SECRET},{"id":8,"name":"Review"}],
            "teams":{"version":1,"groups":[{"lead":0,"members":[1],"folded":true}]}
        }]}));
        assert_eq!(snap.windows[0].teams.len(), 1);
        snap
    }

    fn no_plaintext(dir: &Path) {
        for entry in fs::read_dir(dir).unwrap() {
            let bytes = fs::read(entry.unwrap().path()).unwrap();
            for needle in [SECRET, PASS, "SQLite format 3"] {
                assert!(!bytes.windows(needle.len()).any(|w| w == needle.as_bytes()));
            }
        }
    }

    #[test]
    fn project_policy_and_reviewed_text_import_and_survive_unlock() {
        use crate::agent::memory::{Edit, Project};
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let repo = home.join("sample");
        fs::create_dir_all(repo.join(".git/objects")).unwrap();
        fs::create_dir(repo.join(".git/refs")).unwrap();
        fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main").unwrap();
        let p = Project::at(&repo).unwrap();
        let root = storage::support_dir(home).unwrap();
        let mut log = Log {
            next: 1,
            ..Default::default()
        };
        log.memory.kept.push(crate::agent::memory::Kept {
            id: 1,
            lesson: false,
            project: p.clone(),
            text: "initial".into(),
            via: crate::agent::memory::Origin::Codex,
            at: 42,
        });
        log.memory.off = true;
        super::inbox::write_json(&root, "inbox.json", &serde_json::to_vec(&log).unwrap()).unwrap();
        super::inbox::write_json(
            &root,
            "project-memory.json",
            &serde_json::to_vec(&log.memory).unwrap(),
        )
        .unwrap();
        Database::create(home, PASS, true).unwrap();
        let load = || {
            let (db, data) = Database::unlock(home, PASS).unwrap();
            Inbox::encrypted(Rc::new(db), data.log)
        };
        let mut inbox = load();
        assert_eq!(inbox.lookup(&p, ""), "[]");
        inbox.edit_memory(0, &Edit::Global(true), "").unwrap();
        assert!(inbox.lookup(&p, "").contains("initial"));
        inbox
            .edit_memory(1, &Edit::Replace(1, p.clone()), SECRET)
            .unwrap();
        inbox
            .edit_memory(2, &Edit::Project(p.clone(), false), "")
            .unwrap();
        drop(inbox);
        assert!(Database::unlock(home, "wrong").is_err());
        let mut inbox = load();
        assert_eq!(inbox.lookup(&p, ""), "[]");
        inbox
            .edit_memory(3, &Edit::Project(p.clone(), true), "")
            .unwrap();
        assert!(inbox.lookup(&p, "").contains(SECRET));
        assert!(!inbox.lookup(&p, "").contains("initial"));
        assert_eq!(inbox.memory().unwrap().connections.history(1).next().unwrap().text, "initial");
        drop(inbox);
        no_plaintext(&directory(home).unwrap());
        assert!(
            !fs::read_to_string(root.join("project-memory.json"))
                .unwrap()
                .contains(SECRET)
        );
    }

    #[test]
    fn encrypted_log_history_and_scrollback_survive_and_do_not_mix_runs() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        Database::create(home, PASS, false).unwrap();
        let dir = directory(home).unwrap();
        assert_eq!(dir.metadata().unwrap().mode() & 0o777, 0o700);
        assert_eq!(dir.join(FILE).metadata().unwrap().mode() & 0o777, 0o600);
        let (db, data) = Database::unlock(home, PASS).unwrap();
        assert!(!data.running);
        assert!(Database::unlock(home, PASS).is_err());
        assert_eq!(
            db.conn
                .query_row("PRAGMA temp_store", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
        let db = Rc::new(db);
        let mut inbox = Inbox::encrypted(db.clone(), data.log);
        inbox.pin("a", "Title", SECRET);
        assert!(inbox.edit(1, 1, Change::Close, "answered"));
        inbox.pin("b", "Title", "Another?");
        db.remember(&[HistoryEntry {
            saved_at: 7,
            snapshot: snapshot(),
        }])
        .unwrap();
        db.save(&snapshot(), &[]).unwrap();
        db.write_text(
            &[
                (PaneId(7), 100, SECRET.into()),
                (PaneId(10), 100, SECRET.into()),
            ],
            &[7],
        )
        .unwrap();
        assert_eq!(db.load_text(10).unwrap(), None);
        let tx = db.conn.unchecked_transaction().unwrap();
        tx.execute("UPDATE scrollback SET content='other'", [])
            .unwrap();
        assert!(dir.join("ridge.db-journal").exists());
        no_plaintext(&dir);
        tx.rollback().unwrap();
        assert!(!sessions::sessions_path(home).exists());
        assert!(!sessions::history_path(home).exists());
        assert!(!dir.parent().unwrap().join("inbox.json").exists());
        drop(inbox);
        drop(db);
        let (db, data) = Database::unlock(home, PASS).unwrap();
        assert!(data.running);
        assert_eq!(data.log.entries.len(), 2);
        assert_eq!(data.log.entries[0].text, SECRET);
        assert_eq!(data.log.entries[0].outcome.as_deref(), Some("answered"));
        assert_eq!(data.history[0].snapshot, snapshot());
        assert_eq!(data.snapshot, snapshot());
        assert_eq!(db.load_text(7).unwrap().as_deref(), Some(SECRET));
        assert!(
            db.write_text(&[(PaneId(7), 5, "wrong".into())], &[7])
                .is_err()
        );
        assert_eq!(db.load_text(7).unwrap().as_deref(), Some(SECRET));
        db.save(&snapshot(), &[]).unwrap();
        assert_eq!(db.load_text(7).unwrap(), None);
        db.clean().unwrap();
        drop(db);
        assert!(!Database::unlock(home, PASS).unwrap().1.running);
        no_plaintext(&dir);
    }

    #[test]
    fn unlock_never_creates_resets_or_downgrades() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        assert!(Database::unlock(home, PASS).is_err());
        assert!(!enabled(home).unwrap());
        Database::create(home, PASS, false).unwrap();
        let path = directory(home).unwrap().join(FILE);
        let bytes = fs::read(&path).unwrap();
        for wrong in ["", "wrong", "\0"] {
            assert!(Database::unlock(home, wrong).is_err());
        }
        assert!(Database::create(home, PASS, true).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let mut damaged = bytes.clone();
        damaged[100] ^= 1;
        fs::write(&path, &damaged).unwrap();
        assert!(Database::unlock(home, PASS).is_err());
        assert_eq!(fs::read(&path).unwrap(), damaged);
        fs::write(&path, bytes).unwrap();
        keyed(&path, PASS)
            .unwrap()
            .execute_batch("PRAGMA user_version=99")
            .unwrap();
        assert!(Database::unlock(home, PASS).is_err());
        fs::remove_file(&path).unwrap();
        assert!(enabled(home).unwrap());
        assert!(Database::unlock(home, PASS).is_err());
        assert!(Database::create(home, PASS, false).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn import_is_all_or_nothing_and_never_changes_the_source() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let mut inbox = Inbox::open(home);
        inbox.pin("alpha", "test", SECRET);
        let path = sessions::history_path(home);
        sessions::save(&sessions::sessions_path(home), &snapshot()).unwrap();
        sessions::save_scrollback(home, 7, SECRET).unwrap();
        fs::write(&path, "broken").unwrap();
        assert!(Database::create(home, PASS, true).is_err());
        assert!(!enabled(home).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "broken");
        sessions::save_history(
            &path,
            &[HistoryEntry {
                saved_at: 2,
                snapshot: snapshot(),
            }],
        )
        .unwrap();
        Database::create(home, PASS, true).unwrap();
        assert!(Database::create(home, PASS, true).is_err());
        let (db, data) = Database::unlock(home, PASS).unwrap();
        assert_eq!(data.log.entries, inbox.records());
        assert_eq!(data.history[0].snapshot, snapshot());
        assert_eq!(data.snapshot, snapshot());
        assert_eq!(db.load_text(7).unwrap().as_deref(), Some(SECRET));
        assert_eq!(sessions::load_scrollback(home, 7).as_deref(), Some(SECRET));
        assert_eq!(Inbox::open(home).records(), inbox.records());
        assert_eq!(sessions::load_history(&path), data.history);
        no_plaintext(&directory(home).unwrap());
    }

    #[test]
    fn encrypted_backups_reopen_without_overwriting_and_normalize_unicode() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let backup = home.join("backup.db");
        let pass = "démo-only Ridge passphrase";
        let equivalent = "de\u{301}mo-only Ridge passphrase";
        let shared = gate(home, false).unwrap();
        assert!(Database::create(home, pass, true).is_err());
        drop(shared);
        let writer = inbox::lock(&storage::support_dir(home).unwrap()).unwrap();
        assert!(Database::create(home, pass, true).is_err());
        drop(writer);
        Database::create(home, pass, false).unwrap();
        let (db, _) = Database::unlock(home, equivalent).unwrap();
        db.save(&snapshot(), &[(PaneId(7), 42, SECRET.into())])
            .unwrap();
        assert!(Database::backup(home, pass, &backup).is_err());
        drop(db);
        assert!(Database::backup(home, "wrong", &backup).is_err());
        assert!(!backup.exists());
        Database::backup(home, pass, &backup).unwrap();
        let bytes = fs::read(&backup).unwrap();
        assert!(!bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()));
        assert_eq!(backup.metadata().unwrap().mode() & 0o777, 0o600);
        assert!(Database::backup(home, pass, &backup).is_err());
        assert_eq!(fs::read(&backup).unwrap(), bytes);
        let restored = tempfile::tempdir().unwrap();
        let dir = directory(restored.path()).unwrap();
        storage::create_directory(&dir, 0o077).unwrap();
        fs::copy(backup, dir.join(FILE)).unwrap();
        let (db, data) = Database::unlock(restored.path(), pass).unwrap();
        assert_eq!(data.snapshot, snapshot());
        assert_eq!(db.load_text(7).unwrap().as_deref(), Some(SECRET));
    }

    #[test]
    fn failed_database_writes_preserve_both_log_and_snapshot_then_retry() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        Database::create(home, PASS, false).unwrap();
        let (db, data) = Database::unlock(home, PASS).unwrap();
        let db = Rc::new(db);
        let mut inbox = Inbox::encrypted(db.clone(), data.log);
        inbox.pin("alpha", "title", "question");
        db.save(&snapshot(), &[(PaneId(7), 1, SECRET.into())])
            .unwrap();
        db.conn.execute_batch("PRAGMA query_only=ON").unwrap();
        assert!(!inbox.edit(1, 1, Change::Close, "test"));
        assert!(inbox.unsaved);
        assert_eq!(inbox.attention(), 1);
        assert!(db.save(&Snapshot::default(), &[]).is_err());
        assert!(db.remember(&[]).is_err());
        assert!(
            db.write_text(&[(PaneId(7), 2, "other".into())], &[7])
                .is_err()
        );
        assert_eq!(db.load_text(7).unwrap().as_deref(), Some(SECRET));
        db.conn.execute_batch("PRAGMA query_only=OFF").unwrap();
        assert!(inbox.edit(1, 1, Change::Close, "test"));
        assert!(!inbox.unsaved);
        drop(inbox);
        drop(db);
        let (_, data) = Database::unlock(home, PASS).unwrap();
        assert_eq!(data.log.entries[0].outcome.as_deref(), Some("test"));
        assert_eq!(data.snapshot, snapshot());
    }

    #[test]
    fn repeated_unclean_relaunches_preserve_the_right_text_until_restore() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        Database::create(home, PASS, false).unwrap();
        let (db, _) = Database::unlock(home, PASS).unwrap();
        db.save(&snapshot(), &[(PaneId(7), 1, "previous".into())])
            .unwrap();
        drop(db);
        for (before, after) in [
            ("previous", "restored once"),
            ("restored once", "restored twice"),
        ] {
            let (db, data) = Database::unlock(home, PASS).unwrap();
            assert!(data.running);
            let mut keeper = sessions::Keeper::new(data.snapshot);
            keeper.require_initial_save();
            assert!(keeper.to_save(snapshot(), true).is_none());
            assert!(
                db.write_text(&[(PaneId(7), 2, "new run".into())], &[7])
                    .is_err()
            );
            let old = keeper.answer();
            let pane = old.windows[0].tabs[0].id.unwrap();
            assert_eq!(db.load_text(pane).unwrap().as_deref(), Some(before));
            let current = keeper.to_save(snapshot(), true).unwrap();
            db.save(current, &[(PaneId(pane), 3, after.into())])
                .unwrap();
            keeper.saved();
            // Drop without a clean marker, as after an abrupt shutdown.
        }
        let (db, data) = Database::unlock(home, PASS).unwrap();
        assert!(data.running);
        assert_eq!(db.load_text(7).unwrap().as_deref(), Some("restored twice"));
    }

    #[test]
    fn killed_writer_rolls_back_without_mixing_scrollback() {
        const CHILD: &str = "RIDGE_SQLCIPHER_TEST_CHILD";
        if let Some(home) = std::env::var_os(CHILD) {
            let home = Path::new(&home);
            let (db, _) = Database::unlock(home, PASS).unwrap();
            let tx = db.conn.unchecked_transaction().unwrap();
            tx.execute_batch(
                "PRAGMA cache_size=2; DELETE FROM scrollback; UPDATE sessions SET snapshot='{}';",
            )
            .unwrap();
            tx.execute(
                "INSERT INTO scrollback VALUES(7,?1)",
                ["other".repeat(100_000)],
            )
            .unwrap();
            File::create_new(home.join("ready")).unwrap();
            std::thread::sleep(Duration::from_secs(30));
            panic!("child not stopped");
        }
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        Database::create(home, PASS, false).unwrap();
        let (db, _) = Database::unlock(home, PASS).unwrap();
        db.save(&snapshot(), &[(PaneId(7), 7, SECRET.into())])
            .unwrap();
        drop(db);
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "agent::encrypted::tests::killed_writer_rolls_back_without_mixing_scrollback",
            ])
            .env(CHILD, home)
            .env("HOME", home)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        while !home.join("ready").is_file() {
            assert!(child.try_wait().unwrap().is_none());
            if start.elapsed() > Duration::from_secs(15) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("child failed to reach transaction");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let busy = Database::unlock(home, PASS).is_err();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(busy);
        no_plaintext(&directory(home).unwrap());
        let (db, data) = Database::unlock(home, PASS).unwrap();
        assert!(data.running);
        assert_eq!(data.snapshot, snapshot());
        assert_eq!(db.load_text(7).unwrap().as_deref(), Some(SECRET));
    }
}
