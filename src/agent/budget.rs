//! Optional monthly estimate for Claude profiles without a reported budget.
//! Only the status-line process writes costs. The terminal reads a snapshot
//! when opening Needs You, never when rendering a frame.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::usage::{Period, SpendLimit, Usage};

const HELP: &str = "usage: ridge claude budget [LIMIT_USD [--spent MONTH_TO_DATE_USD] | off]";
const SCALE: f64 = 1_000_000.0;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn next_month(now: u64) -> u64 {
    let t = now as libc::time_t;
    // SAFETY: gmtime_r initializes our local tm. timegm normalizes December
    // into January of the next year. Neither uses the user's time zone.
    unsafe {
        let mut tm = std::mem::zeroed();
        if libc::gmtime_r(&t, &mut tm).is_null() {
            return now;
        }
        tm.tm_mday = 1;
        tm.tm_mon += 1;
        tm.tm_hour = 0;
        tm.tm_min = 0;
        tm.tm_sec = 0;
        libc::timegm(&mut tm) as u64
    }
}

fn key(value: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

pub(crate) fn profile(home: &Path) -> u64 {
    key(super::claude_addon::user_settings_path(home))
}

fn path(home: &Path, profile: u64) -> io::Result<PathBuf> {
    let name = format!("claude-budget-{profile:016x}.json");
    Ok(super::storage::support_dir(home)?.join(name))
}

// Keep sub-cent costs without adding rounding errors on each update.
fn micros(value: f64) -> Option<u64> {
    let amount = (value * SCALE).round();
    (value >= 0.0 && amount < u64::MAX as f64).then_some(amount as u64)
}

#[derive(Serialize, Deserialize)]
struct Budget {
    limit: u64,
    spent: u64,
    reset: u64,
    // An opaque tag per session, never prompts, transcripts or credentials.
    high: BTreeMap<u64, u64>,
}

impl Budget {
    fn new(limit: u64, spent: u64, now: u64) -> Self {
        Self {
            limit,
            spent,
            reset: next_month(now),
            high: BTreeMap::new(),
        }
    }

    fn roll(&mut self, now: u64) {
        if self.reset <= now {
            *self = Self::new(self.limit, 0, now);
        }
    }

    fn record(&mut self, id: &str, cost: u64) -> bool {
        use std::collections::btree_map::Entry;
        match self.high.entry(key(id)) {
            // A resumed session may include charges from before the user
            // set the starting balance, or from the previous month.
            Entry::Vacant(e) => {
                e.insert(cost);
            }
            Entry::Occupied(mut e) if cost > *e.get() => {
                self.spent = self.spent.saturating_add(cost - e.insert(cost));
            }
            _ => return false,
        }
        true
    }

    fn reading(&self) -> SpendLimit {
        SpendLimit {
            used_percentage: self.spent as f64 * 100.0 / self.limit as f64,
            used_usd: Some(self.spent as f64 / SCALE),
            limit_usd: Some(self.limit as f64 / SCALE),
            resets_at: self.reset,
            period: Some(Period::Monthly),
        }
    }
}

fn read(path: &Path, now: u64) -> io::Result<Option<Budget>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let mut data = Vec::new();
    file.take(8 * 1024 * 1024).read_to_end(&mut data)?;
    let mut b: Budget = serde_json::from_slice(&data)?;
    if b.limit == 0 {
        return Err(io::Error::other("invalid monthly limit"));
    }
    b.roll(now);
    Ok(Some(b))
}

// A separate advisory lock survives atomic replacement. Concurrent status
// lines in different windows must never overwrite one another's deltas.
fn edit(
    path: &Path,
    change: impl FnOnce(&mut Option<Budget>, u64) -> bool,
) -> io::Result<Option<Budget>> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    let now = now();
    let mut budget = read(path, now)?;
    if change(&mut budget, now) {
        if let Some(ref b) = budget {
            let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
            serde_json::to_writer(&mut temp, b)?;
            temp.persist(path).map_err(|e| e.error)?;
        } else {
            fs::remove_file(path)?;
        }
    }
    Ok(budget)
}

/// The CLI sees the shell's CLAUDE_CONFIG_DIR, which may differ from
/// Ridge's. Never present one profile's estimate as a combined balance.
#[derive(Default)]
pub struct Snapshot {
    cached: Option<(u64, Option<SpendLimit>)>,
}

impl Snapshot {
    pub fn get(&mut self, home: &Path, tabs: &[Usage]) -> Option<SpendLimit> {
        let mut profiles = tabs.iter().filter_map(|u| u.claude_profile);
        let id = profiles.next().unwrap_or_else(|| profile(home));
        if profiles.any(|other| other != id) {
            return None;
        }
        let now = now();
        if let Some((cached_id, reading)) = self.cached
            && id == cached_id
            && reading.is_none_or(|b| b.resets_at > now)
        {
            return reading;
        }
        let reading = match path(home, id).and_then(|p| read(&p, now)) {
            Ok(b) => b.map(|b| b.reading()),
            Err(err) => {
                log::warn!("could not read Claude budget: {err}");
                None
            }
        };
        self.cached = Some((id, reading));
        reading
    }
}

pub fn record(home: &Path, compact: &str) -> io::Result<()> {
    let path = path(home, profile(home))?;
    if !path.try_exists()? {
        return Ok(());
    }
    let data: serde_json::Value = serde_json::from_str(compact)?;
    let Some(id) = data["session_id"].as_str().filter(|id| !id.is_empty()) else {
        return Ok(());
    };
    let Some(cost) = data["usage"]["cost"].as_f64().and_then(micros) else {
        return Ok(());
    };
    edit(&path, |b, _| b.as_mut().is_some_and(|b| b.record(id, cost)))?;
    Ok(())
}

pub fn command(home: &Path, args: &[String]) -> Result<String, String> {
    let path = path(home, profile(home)).map_err(|e| e.to_string())?;
    let amount = |s: &str| {
        s.parse::<f64>()
            .ok()
            .and_then(micros)
            .ok_or_else(|| HELP.to_string())
    };
    let budget = match args {
        [] => read(&path, now()),
        [off] if off == "off" => edit(&path, |b, _| b.take().is_some()),
        [limit, rest @ ..] => {
            let cap = amount(limit)?;
            if cap == 0 {
                return Err(HELP.into());
            }
            let baseline = match rest {
                [] => None,
                [flag, value] if flag == "--spent" => Some(amount(value)?),
                _ => return Err(HELP.into()),
            };
            edit(&path, |b, now| {
                match (b.as_mut(), baseline) {
                    (Some(b), None) => b.limit = cap,
                    _ => *b = Some(Budget::new(cap, baseline.unwrap_or(0), now)),
                }
                true
            })
        }
    }
    .map_err(|e| format!("couldn't update the Claude budget: {e}"))?;
    Ok(match budget {
        None => format!("Local monthly estimate is off. {HELP}"),
        Some(b) => {
            let reading = b.reading();
            format!(
                "{} ({:.1}%). Resets monthly at 00:00 UTC.\nCounts increases after each session’s first report on this device. Use --spent to sync from Claude Settings → Usage.",
                reading.detail(true).unwrap(),
                reading.used_percentage
            )
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simultaneous_tab_updates_preserve_both_costs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.json");
        edit(&path, |b, now| {
            *b = Some(Budget::new(100, 0, now));
            true
        })
        .unwrap();
        std::thread::scope(|s| {
            for id in ["one", "two"] {
                let path = &path;
                s.spawn(move || {
                    for amount in [0, 1, 2, 4, 3, 4, 8] {
                        edit(path, |b, _| b.as_mut().unwrap().record(id, amount)).unwrap();
                    }
                });
            }
        });
        assert_eq!(read(&path, now()).unwrap().unwrap().spent, 16);
    }

    #[test]
    fn december_rolls_over_without_charging_last_month_again() {
        let jan = 1_798_761_600; // 1 Jan 2027 UTC
        let mut b = Budget::new(100, 60, jan - 1);
        assert_eq!(b.reset, jan);
        b.record("resumed", 70);
        b.roll(jan);
        assert_eq!((b.limit, b.spent, b.reset), (100, 0, jan + 31 * 86400));
        b.record("resumed", 72);
        b.record("resumed", 76);
        assert_eq!(b.spent, 4);
    }
}
