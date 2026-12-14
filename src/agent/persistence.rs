//! Startup recovery and write deadlines for session data.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::sessions::{self, HistoryEntry, Snapshot};
use crate::pane::PaneId;

#[derive(Default)]
pub struct Startup {
    pub snapshot: Snapshot,
    pub backup: Option<PathBuf>,
}

/// Never treat an unreadable file as an empty session. If the JSON is
/// damaged, protect the original bytes and scrollback before reusing tab IDs.
pub fn load_session(home: &Path) -> io::Result<Startup> {
    let path = sessions::sessions_path(home);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Startup::default()),
        Err(e) => return Err(e),
    };
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes)
        && valid_snapshot(&value)
    {
        return Ok(Startup {
            snapshot: sessions::from_value(&value),
            backup: None,
        });
    }
    let dir = path.parent().expect("sessions path has a directory");
    let backup = recovery_dir(dir)?;
    let mut file = fs::File::create_new(backup.join("sessions.json"))?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    match fs::rename(dir.join("scrollback"), backup.join("scrollback")) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    Ok(Startup {
        snapshot: Snapshot::default(),
        backup: Some(backup),
    })
}

pub(super) fn valid_snapshot(value: &serde_json::Value) -> bool {
    value
        .get("windows")
        .and_then(|w| w.as_array())
        .is_some_and(|windows| {
            windows.iter().all(|w| {
                w.get("tabs")
                    .and_then(|t| t.as_array())
                    .is_some_and(|tabs| !tabs.is_empty() && tabs.iter().all(|t| t.is_object()))
            })
        })
}

/// Commit the last run to history before replacing sessions.json. Re-read
/// on retry so a temporary read failure cannot erase the older entries.
pub fn remember(
    home: &Path,
    entry: &HistoryEntry,
    history: &mut Vec<HistoryEntry>,
) -> io::Result<Option<PathBuf>> {
    let path = sessions::history_path(home);
    let bytes = match fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let older = bytes
        .as_deref()
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(sessions::history_from_json)
        .unwrap_or_default();
    *history = sessions::push_history(older.clone(), entry.clone());
    if *history == older {
        return Ok(None);
    }
    // Stage the replacement first. Never move the only copy out of the
    // way, even if the original contains both good and damaged entries.
    let tmp = sessions::stage_json(&path, &sessions::history_to_json(history))?;
    let mut backup = None;
    if let Some(bytes) = bytes {
        let intact = serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|v| {
                v.get("history")?.as_array().map(|list| {
                    list.len() == older.len()
                        && list
                            .iter()
                            .all(|e| e.get("snapshot").is_some_and(valid_snapshot))
                })
            })
            .unwrap_or(false);
        if !intact {
            let dir = recovery_dir(path.parent().expect("history has a directory"))?;
            let mut file = fs::File::create_new(dir.join("history.json"))?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            log::warn!("saved damaged history in {}", dir.display());
            backup = Some(dir);
        }
    }
    fs::rename(tmp, &path)?;
    Ok(backup)
}

/// History is unavailable. Preserve the last good session in place until
/// the new snapshot commits, plus an independent name for every old text.
/// Ridge replaces (never edits) .txt files. A crash during the backup
/// therefore leaves the original session and its scrollback intact.
pub fn preserve_previous(home: &Path) -> io::Result<PathBuf> {
    let path = sessions::sessions_path(home);
    let dir = path.parent().expect("session directory");
    let bytes = fs::read(&path)?;
    let backup = recovery_dir(dir)?;
    let result = (|| {
        let mut saved = fs::File::create_new(backup.join("sessions.json"))?;
        saved.write_all(&bytes)?;
        saved.sync_all()?;
        let entries = match fs::read_dir(dir.join("scrollback")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            other => other?,
        };
        let texts = backup.join("scrollback");
        fs::create_dir(&texts)?;
        for entry in entries {
            let entry = entry?;
            if entry.path().extension().is_some_and(|ext| ext == "txt") && entry.file_type()?.is_file() {
                let to = texts.join(entry.file_name());
                if fs::hard_link(entry.path(), &to).is_err() {
                    fs::copy(entry.path(), to)?;
                }
            }
        }
        Ok(())
    })();
    if let Err(err) = result {
        // Only this attempt's new directory. Never remove the original.
        let _ = fs::remove_dir_all(&backup);
        return Err(err);
    }
    Ok(backup)
}

fn recovery_dir(dir: &Path) -> io::Result<PathBuf> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    for n in 0..1000 {
        let backup = dir.join(format!("recovery-{stamp}-{n}"));
        match builder.create(&backup) {
            Ok(()) => return Ok(backup),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create a new recovery folder",
    ))
}

/// One follow-up after a successful write catches changes during the
/// throttle interval. If nothing changed, the event loop can sleep again.
#[derive(Default)]
pub struct SaveTimer {
    next: Option<Instant>,
    failures: u32,
}

impl SaveTimer {
    pub fn deadline(&self) -> Option<Instant> {
        self.next
    }

    pub fn due(&mut self, now: Instant) -> bool {
        if self.next.is_some_and(|due| due > now) {
            return false;
        }
        self.next = None;
        true
    }

    pub fn written(&mut self, now: Instant, delay: Duration) {
        self.next = Some(now + delay);
        self.failures = 0;
    }

    pub fn failed(&mut self, now: Instant) {
        let delay = (1u64 << self.failures.min(5)).min(30);
        self.next = Some(now + Duration::from_secs(delay));
        self.failures = self.failures.saturating_add(1);
    }

    pub fn retrying(&self) -> bool {
        self.failures > 0
    }

    pub fn persistently_failing(&self) -> bool {
        self.failures >= 3
    }
}

pub fn write_scrollback(
    home: &Path,
    seen: &mut HashMap<PaneId, u64>,
    changed: Vec<(PaneId, u64, String)>,
) -> io::Result<()> {
    for (id, bytes, text) in changed {
        sessions::save_scrollback(home, id.0, &text)?;
        seen.insert(id, bytes);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("ridge-recovery-{}-{n}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn recovery_keeps_exact_bytes_history_and_text_across_new_saves() {
        let home = scratch();
        assert!(load_session(&home).unwrap().backup.is_none());
        let path = sessions::sessions_path(&home);
        let history = sessions::history_path(&home);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&history, b"history untouched").unwrap();
        let mut archives = Vec::new();
        for damaged in [
            b"{\"windows\":[".as_slice(),
            b"\xff",
            b"{}",
            br#"{"windows":[{"tabs":[3]}]}"#,
        ] {
            sessions::save_scrollback(&home, 1, "previous run").unwrap();
            fs::write(&path, damaged).unwrap();
            let backup = load_session(&home).unwrap().backup.unwrap();
            assert!(!archives.contains(&backup));
            sessions::save(&path, &Snapshot::default()).unwrap();
            sessions::save_scrollback(&home, 1, "new run").unwrap();
            assert_eq!(fs::read(backup.join("sessions.json")).unwrap(), damaged);
            assert_eq!(
                fs::read(backup.join("scrollback/1.txt")).unwrap(),
                b"previous run"
            );
            assert_eq!(fs::read(&history).unwrap(), b"history untouched");
            assert!(load_session(&home).unwrap().backup.is_none());
            archives.push(backup);
        }
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_failed_history_save_keeps_the_readable_part_for_the_retry() {
        let home = scratch();
        let path = sessions::history_path(&home);
        let blocker = path.with_extension("json.tmp");
        fs::create_dir_all(&blocker).unwrap();
        let damaged = br#"{"history":[{},{"saved_at":1,"snapshot":{"windows":[{"tabs":[{}]}]}}]}"#;
        fs::write(&path, damaged).unwrap();
        let entry = HistoryEntry {
            saved_at: 2,
            snapshot: sessions::from_json(r#"{"windows":[{"tabs":[{},{}]}]}"#),
        };
        let mut history = vec![];
        assert!(remember(&home, &entry, &mut history).is_err());
        assert_eq!(fs::read(&path).unwrap(), damaged);
        fs::remove_dir(blocker).unwrap();
        let dir = remember(&home, &entry, &mut history).unwrap().unwrap();
        assert_eq!(fs::read(dir.join("history.json")).unwrap(), damaged);
        assert_eq!(history.len(), 2);
        assert_eq!(sessions::load_history(&path), history);
        assert!(remember(&home, &entry, &mut history).unwrap().is_none());
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn unreadable_is_distinct_from_missing_and_keeps_old_scrollback() {
        let home = scratch();
        let path = sessions::sessions_path(&home);
        fs::create_dir_all(&path).unwrap();
        sessions::save_scrollback(&home, 1, "untouched").unwrap();
        assert!(load_session(&home).is_err());
        assert_eq!(
            sessions::load_scrollback(&home, 1).as_deref(),
            Some("untouched")
        );
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn retries_wake_an_idle_loop_then_stop_after_a_clean_check() {
        let mut timer = SaveTimer::default();
        let mut now = Instant::now();
        for seconds in [1, 2, 4, 8, 16, 30, 30] {
            assert!(timer.due(now));
            timer.failed(now);
            assert!(!timer.due(now));
            now += Duration::from_secs(seconds);
            assert_eq!(timer.deadline(), Some(now));
        }
        assert!(timer.due(now));
        timer.written(now, Duration::from_secs(1));
        assert!(!timer.retrying());
        assert!(timer.due(now + Duration::from_secs(1)));
        assert_eq!(timer.deadline(), None);
    }

    #[test]
    fn only_successful_scrollback_writes_advance_the_byte_count() {
        let home = scratch();
        let mut seen = HashMap::new();
        let id = PaneId(9);
        let changed = || vec![(id, 123, "saved after retry".into())];
        fs::write(home.join(".config"), "not a directory").unwrap();
        assert!(write_scrollback(&home, &mut seen, changed()).is_err());
        assert!(!seen.contains_key(&id));
        fs::remove_file(home.join(".config")).unwrap();
        write_scrollback(&home, &mut seen, changed()).unwrap();
        assert_eq!(seen.get(&id), Some(&123));
        fs::remove_dir_all(home).unwrap();
    }
}
