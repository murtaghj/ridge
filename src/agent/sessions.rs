//! Agent sessions that outlive Ridge: which ones were open, kept in a file
//! so the next launch can offer to reopen them.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::claude_launch::ClaudeLaunch;
use super::teams::SavedTeam;

/// One agent session in a tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedSession {
    /// The agent's program name ("claude").
    pub agent: String,
    /// Its own id for the conversation, when its hooks reported one.
    pub session: Option<String>,
    /// The folder it was started in.
    pub cwd: PathBuf,
    /// A small allowlist of per-conversation options. Empty for other agents.
    pub claude: ClaudeLaunch,
}

impl SavedSession {
    pub fn capture(agent: &str, session: Option<&str>, cwd: PathBuf, argv: &[String]) -> Self {
        let (claude, target) = if agent == "claude" { ClaudeLaunch::capture(argv) } else { Default::default() };
        Self { agent: agent.to_owned(), session: session.map(str::to_owned).or(target), cwd, claude }
    }

    pub fn restore_notice(&self, input: Option<&RestoreInput>) -> Option<&'static str> {
        if self.agent != "claude" || input.is_some_and(|i| i.run) { return None; }
        Some(if input.is_none() {
            "Ridge couldn’t safely resume Claude.\nCheck the original folder and session."
        } else if self.claude.needs_review() {
            "Claude’s settings changed or couldn’t be restored in full.\nCheck permissions before pressing Enter."
        } else {
            "No session ID. Claude will open this folder’s latest chat.\nCheck permissions before pressing Enter."
        })
    }

    fn bypasses_permissions(&self) -> bool {
        self.agent == "claude" && self.claude.bypasses_permissions()
    }
}

/// The shell command that picks `saved` up again, or `None` for an agent
/// Ridge can't resume or an id that isn't safe to type into a shell.
pub fn resume_command(saved: &SavedSession) -> Option<String> {
    use super::Provider;
    let provider = Provider::named(&saved.agent)?;
    let id = saved.session.as_deref();
    if id.is_some_and(|id| !super::valid_session_id(id)) { return None; }
    let mut args = vec![saved.agent.clone()];
    match provider {
        Provider::Codex => args.push("resume".into()),
        Provider::Claude => args.push(if id.is_some() { "--resume" } else { "--continue" }.into()),
    }
    if let Some(id) = id { args.push(id.to_owned()); }
    if provider == Provider::Claude { saved.claude.append_to(&mut args); }
    shell_line(&args)
}

/// One tab as it was: its folder, its agent session if it had one, and
/// otherwise the program that was running in it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct TabSnap {
    pub cwd: Option<PathBuf>,
    pub agent: Option<SavedSession>,
    /// The foreground program's command line, when it wasn't the shell.
    pub command: Option<Vec<String>>,
    /// The key its scrollback was saved under.
    pub id: Option<u64>,
    /// What it said it was doing (the title it set), if anything.
    pub title: Option<String>,
    /// The name the person gave it (`ridge tab name`, `tab new --name`),
    /// kept apart from the title the program sets.
    pub name: Option<String>,
}

/// How many lines of each tab's text are kept for restoring.
pub const SCROLLBACK_KEEP_LINES: usize = 2000;

fn scrollback_dir(home: &Path) -> PathBuf {
    home.join(".config").join("ridge").join("scrollback")
}

/// Keep `text` as tab `id`'s scrollback. Private to the user: terminal
/// output can hold anything.
pub fn save_scrollback(home: &Path, id: u64, text: &str) -> std::io::Result<()> {
    let dir = scrollback_dir(home);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{id}.txt"));
    let tmp = dir.join(format!("{id}.tmp"));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        file.write_all(text.as_bytes())?;
    }
    #[cfg(not(unix))]
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

pub fn load_scrollback(home: &Path, id: u64) -> Option<String> {
    std::fs::read_to_string(scrollback_dir(home).join(format!("{id}.txt"))).ok()
}

/// Delete the scrollback of every tab but `keep`.
pub fn prune_scrollback(home: &Path, keep: &[u64]) {
    let Ok(entries) = std::fs::read_dir(scrollback_dir(home)) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        // Only Ridge's own files: "<id>.txt".
        let id = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse::<u64>().ok());
        let ours = path.extension().is_some_and(|e| e == "txt");
        if let (true, Some(id)) = (ours, id)
            && !keep.contains(&id) {
                let _ = std::fs::remove_file(path);
            }
    }
}

/// What to type into a restored tab's shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreInput {
    pub text: String,
    /// Press Enter too. Only for commands that pick a conversation back
    /// up; anything else is left at the prompt for the user to decide.
    pub run: bool,
}

/// What a restored `tab` starts with, if anything.
pub fn restore_input(tab: &TabSnap) -> Option<RestoreInput> {
    if let Some(agent) = &tab.agent {
        if let Some(text) = resume_command(agent) {
            // A missing folder falls back to HOME. And --continue can pick
            // another tab's conversation. Never auto-bypass in either case.
            let exact = agent.agent == "claude" && agent.claude.needs_exact_target();
            if (exact || (agent.agent == "claude" && agent.session.is_none()))
                && !tab.cwd.as_deref().is_some_and(|cwd| cwd.is_absolute() && cwd.is_dir()) {
                return None;
            }
            let review = agent.agent == "claude" && agent.claude.needs_review();
            return Some(RestoreInput { text, run: !review && (!exact || agent.session.is_some()) });
        }
        // TODO: check these against the real tools, then let them run.
        let text = match agent.agent.as_str() {
            "opencode" => "opencode --continue",
            "gemini" => "gemini --resume",
            _ => return None,
        };
        return Some(RestoreInput { text: text.to_string(), run: false });
    }
    let args = tab.command.as_ref()?;
    // A nested login shell ("-zsh") isn't worth typing.
    if args.first().is_none_or(|program| program.starts_with('-')) {
        return None;
    }
    Some(RestoreInput { text: shell_line(args)?, run: false })
}

/// `args` as one shell command line, or `None` if it can't be typed
/// safely (control characters would act as key presses).
pub fn shell_line(args: &[String]) -> Option<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_=./:,+@%".contains(c);
    let mut words = Vec::new();
    for arg in args {
        if arg.chars().any(char::is_control) {
            return None;
        }
        if !arg.is_empty() && arg.chars().all(plain) {
            words.push(arg.clone());
        } else {
            words.push(format!("'{}'", arg.replace('\'', "'\\''")));
        }
    }
    let line = words.join(" ");
    (!line.is_empty() && line.len() <= 2000).then_some(line)
}

/// One window's tabs, in order, and which was in front.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct WindowSnap {
    pub tabs: Vec<TabSnap>,
    pub teams: Vec<SavedTeam>,
    pub splits: Vec<crate::splits::Group>,
    pub active: usize,
    /// Where the window was and how big.
    pub frame: Option<WindowFrame>,
}

/// A window's place on the desktop, in physical pixels: its outer
/// top-left corner and its inner size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowFrame {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Whether a window put back at `frame` could be reached: enough of its
/// top strip must be on one of `screens` (each x, y, w, h). A display that
/// has since been unplugged must not swallow the window.
pub fn frame_reachable(frame: WindowFrame, screens: &[(i32, i32, u32, u32)]) -> bool {
    // The strip's row, and how much of it must show to be grabbed.
    const STRIP: i64 = 40;
    const GRAB: i64 = 120;
    if frame.w == 0 || frame.h == 0 {
        return false;
    }
    let (left, right, top) = (frame.x as i64, frame.x as i64 + frame.w as i64, frame.y as i64);
    screens.iter().any(|&(sx, sy, sw, sh)| {
        let (sx, sy, sw, sh) = (sx as i64, sy as i64, sw as i64, sh as i64);
        let across = right.min(sx + sw) - left.max(sx);
        across >= GRAB && top >= sy && top + STRIP <= sy + sh
    })
}

/// Everything that was open: the windows, front one first.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Snapshot {
    pub windows: Vec<WindowSnap>,
}

impl Snapshot {
    pub fn tab_count(&self) -> usize {
        self.windows.iter().map(|w| w.tabs.len()).sum()
    }

    pub fn agent_count(&self) -> usize {
        self.windows.iter().flat_map(|w| &w.tabs).filter(|t| t.agent.is_some()).count()
    }

    /// Whether bringing this back would give the user anything: more than
    /// the single idle tab every launch starts with.
    pub fn worth_offering(&self) -> bool {
        self.tab_count() > 1 || self.windows.iter().flat_map(|w| &w.tabs).any(|t| t.agent.is_some() || t.command.is_some())
    }
}

/// Where the snapshot is kept.
/// The marker a running Ridge leaves and a clean quit takes away.
pub fn running_path(home: &Path) -> PathBuf {
    home.join(".config").join("ridge").join("running")
}

/// Whether the last Ridge to run went without quitting (it crashed, or
/// was killed, or the machine went down under it).
pub fn ended_badly(home: &Path) -> bool {
    running_path(home).exists()
}

/// Note that a Ridge is running.
pub fn mark_running(home: &Path) -> std::io::Result<()> {
    let path = running_path(home);
    std::fs::create_dir_all(path.parent().expect("has a folder"))?;
    std::fs::write(path, "Ridge is running. If it isn't, it did not quit cleanly.\n")
}

/// Note that Ridge is quitting as it should.
pub fn mark_clean(home: &Path) {
    let _ = std::fs::remove_file(running_path(home));
}

/// A saved tab's name in a list (`claude — ridge`), and what it was doing.
pub fn tab_label(tab: &TabSnap) -> (String, Option<String>) {
    let what = match (&tab.agent, &tab.command) {
        (Some(saved), _) => saved.agent.clone(),
        (None, Some(args)) if !args.is_empty() => args.join(" "),
        _ => "shell".to_string(),
    };
    let folder = tab.cwd.as_deref().and_then(|cwd| cwd.file_name()).map(|name| name.to_string_lossy().into_owned());
    let name = match (tab.name.as_deref().map(str::trim).filter(|n| !n.is_empty()), folder) {
        // A name the person gave says what the tab is on its own.
        (Some(given), _) => given.to_string(),
        (None, Some(folder)) => format!("{what} — {folder}"),
        (None, None) => what,
    };
    let name = match tab.agent.as_ref() {
        Some(a) if a.bypasses_permissions() && a.claude.needs_review() => format!("Bypass · Review settings · {name}"),
        Some(a) if a.bypasses_permissions() => format!("Bypass · {name}"),
        Some(a) if a.claude.needs_review() => match a.claude.mode() {
            Some(mode) => format!("Review settings · {mode} · {name}"),
            None => format!("Review settings · {name}"),
        },
        _ => name,
    };
    (name, tab.title.clone().filter(|t| !t.trim().is_empty()))
}

/// When a run was saved, as a person would say it: `Today 09:20`,
/// `Yesterday 23:30`, `8 Dec 09:30`. `east` is the local time's offset
/// from UTC in seconds.
pub fn when(then: u64, now: u64, east: i64) -> String {
    const DAY: i64 = 86_400;
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let local = |t: u64| i64::try_from(t).unwrap_or(i64::MAX - DAY) + east;
    let (then, now) = (local(then), local(now));
    let (day, today) = (then.div_euclid(DAY), now.div_euclid(DAY));
    let minutes = then.rem_euclid(DAY) / 60;
    let time = format!("{:02}:{:02}", minutes / 60, minutes % 60);
    match today - day {
        0 => format!("Today {time}"),
        1 => format!("Yesterday {time}"),
        _ => {
            // Days since 1970 to a date (Howard Hinnant's civil_from_days).
            let z = day + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z.rem_euclid(146_097);
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = doy - (153 * mp + 2) / 5 + 1;
            let m = if mp < 10 { mp + 3 } else { mp - 9 };
            let _ = era;
            format!("{d} {} {time}", MONTHS[(m - 1) as usize])
        },
    }
}

/// The local time's offset from UTC now, in seconds east.
pub fn local_offset() -> i64 {
    // SAFETY: localtime_r fills the `tm` it is given and touches nothing else.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() { 0 } else { tm.tm_gmtoff as i64 }
    }
}

pub fn sessions_path(home: &Path) -> PathBuf {
    home.join(".config").join("ridge").join("sessions.json")
}

pub fn to_json(snapshot: &Snapshot) -> String {
    serde_json::to_string_pretty(&to_value(snapshot)).unwrap_or_default() + "\n"
}

fn to_value(snapshot: &Snapshot) -> Value {
    let windows: Vec<Value> = snapshot
        .windows
        .iter()
        .map(|w| {
            let tabs: Vec<Value> = w
                .tabs
                .iter()
                .map(|t| {
                    let mut tab = json!({
                        "cwd": t.cwd.as_ref().map(|c| c.to_string_lossy()),
                        "agent": t.agent.as_ref().map(|a| &a.agent),
                        "session": t.agent.as_ref().and_then(|a| a.session.as_ref()),
                        "command": t.command,
                        "id": t.id,
                        "title": t.title,
                        "name": t.name,
                    });
                    if let Some(a) = &t.agent && a.agent == "claude" && a.claude != ClaudeLaunch::default() {
                        tab["claude"] = json!(a.claude);
                    }
                    tab
                })
                .collect();
            let mut window = json!({ "active": w.active, "tabs": tabs, "frame": w.frame.map(|f| json!([f.x, f.y, f.w, f.h])) });
            if !w.splits.is_empty() {
                window["splits"] = json!({ "version": 1, "groups": w.splits });
            }
            if !w.teams.is_empty() {
                window["teams"] = json!({ "version": 1, "groups": w.teams });
            }
            window
        })
        .collect();
    json!({ "windows": windows })
}

/// The snapshot in `text`; anything unreadable is skipped.
pub fn from_json(text: &str) -> Snapshot {
    serde_json::from_str::<Value>(text).map(|value| from_value(&value)).unwrap_or_default()
}

pub(super) fn from_value(value: &Value) -> Snapshot {
    let Some(list) = value.get("windows").and_then(Value::as_array) else { return Snapshot::default() };
    let tab = |entry: &Value| {
        let entry = entry.as_object()?;
        let cwd = entry.get("cwd").and_then(Value::as_str).map(PathBuf::from);
        let agent = entry.get("agent").and_then(Value::as_str).zip(cwd.clone()).map(|(agent, cwd)| SavedSession {
            agent: agent.to_string(),
            session: entry.get("session").and_then(Value::as_str).map(str::to_string),
            claude: entry.get("claude").filter(|_| agent == "claude").map(ClaudeLaunch::from_saved).unwrap_or_default(),
            cwd,
        });
        let command = entry.get("command").and_then(Value::as_array).map(|args| args.iter().filter_map(Value::as_str).map(str::to_string).collect());
        Some(TabSnap { cwd, agent, command, id: entry.get("id").and_then(Value::as_u64), title: entry.get("title").and_then(Value::as_str).map(str::to_string), name: entry.get("name").and_then(Value::as_str).and_then(crate::agent::command::name_of) })
    };
    let windows = list
        .iter()
        .filter_map(|w| {
            let entries = w.get("tabs")?.as_array()?;
            let tabs: Vec<TabSnap> = entries.iter().filter_map(tab).collect();
            // If parsing skipped a tab, every following position could have shifted.
            let splits = w.get("splits").filter(|_| entries.len() == tabs.len())
                .and_then(|v| crate::splits::Group::read(v, &tabs)).unwrap_or_default();
            let teams = w.get("teams").filter(|_| entries.len() == tabs.len())
                .and_then(|layout| SavedTeam::read(layout, tabs.len())).unwrap_or_default();
            let active = w.get("active").and_then(Value::as_u64).unwrap_or(0) as usize;
            let frame = w.get("frame").and_then(Value::as_array).and_then(|f| {
                let n = |i: usize| f.get(i).and_then(Value::as_i64);
                Some(WindowFrame { x: n(0)? as i32, y: n(1)? as i32, w: u32::try_from(n(2)?).ok()?, h: u32::try_from(n(3)?).ok()? })
            });
            (!tabs.is_empty()).then(|| WindowSnap { active: active.min(tabs.len() - 1), tabs, frame, teams, splits })
        })
        .collect();
    Snapshot { windows }
}

/// Write `snapshot` to `path`, replacing the file in one step.
pub fn save(path: &Path, snapshot: &Snapshot) -> std::io::Result<()> {
    std::fs::rename(stage_json(path, &to_json(snapshot))?, path)
}

pub(super) fn stage_json(path: &Path, text: &str) -> std::io::Result<PathBuf> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    Ok(tmp)
}

/// The snapshot saved at `path`: empty if there is no file.
pub fn load(path: &Path) -> Snapshot {
    std::fs::read_to_string(path).map(|text| from_json(&text)).unwrap_or_default()
}

/// (heading, body) offering to bring `snapshot` back.
pub fn offer_text(snapshot: &Snapshot) -> (String, String) {
    let count = |n: usize, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
    let (windows, tabs, agents) = (snapshot.windows.len(), snapshot.tab_count(), snapshot.agent_count());
    let mut parts = Vec::new();
    if windows > 1 {
        parts.push(count(windows, "window"));
    }
    if tabs > 1 {
        parts.push(count(tabs, if snapshot.windows.iter().any(|w| !w.splits.is_empty()) { "pane" } else { "tab" }));
    }
    if agents > 0 {
        let all_claude = snapshot.windows.iter().flat_map(|w| &w.tabs).filter_map(|t| t.agent.as_ref()).all(|a| a.agent == "claude");
        parts.push(count(agents, if all_claude { "Claude session" } else { "agent session" }));
    }
    if parts.is_empty() {
        parts.push(count(tabs, "tab"));
    }
    let mut body = parts.join(", ");
    // A lone session: say where.
    if tabs == 1 {
        let folder = snapshot.windows.iter().flat_map(|w| &w.tabs).filter_map(|t| t.cwd.as_ref()).filter_map(|c| c.file_name()).next();
        if let Some(folder) = folder {
            body = format!("{body}, in {}", folder.to_string_lossy());
        }
    }
    let claude = snapshot.windows.iter().flat_map(|w| &w.tabs)
        .filter_map(|t| t.agent.as_ref()).filter(|a| a.agent == "claude");
    let bypass = claude.clone().filter(|a| a.bypasses_permissions()).count();
    let review: Vec<_> = claude.filter(|a| a.claude.needs_review()).collect();
    let warning = match (bypass, review.as_slice()) {
        (0, []) => None,
        (0, [one]) => Some(match one.claude.mode() {
            Some(mode) => format!("Review Claude permissions · {mode}"),
            None => "Review Claude settings before running".to_string(),
        }),
        (0, many) => Some(format!("Review settings in {} Claude tabs", many.len())),
        (n, []) => Some(format!("{} with permission bypass", count(n, "Claude tab"))),
        (n, tabs) => Some(format!("Claude · {n} with bypass · {} for review", tabs.len())),
    };
    if let Some(warning) = warning {
        body = format!("{warning}\n{body}");
    }
    ("Reopen where you left off?".to_string(), body)
}

/// A snapshot from an earlier run, and when Ridge found it (Unix seconds).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub saved_at: u64,
    pub snapshot: Snapshot,
}

/// How many earlier snapshots are kept.
pub const HISTORY_KEEP: usize = 5;

pub fn history_path(home: &Path) -> PathBuf {
    home.join(".config").join("ridge").join("history.json")
}

/// `history` (newest first) with `entry` added at the front: not twice
/// running, and only the newest [`HISTORY_KEEP`] kept.
pub fn push_history(history: Vec<HistoryEntry>, entry: HistoryEntry) -> Vec<HistoryEntry> {
    // The same arrangement, whatever ids its tabs had that run.
    let layout = |s: &Snapshot| {
        let mut s = s.clone();
        s.windows.iter_mut().flat_map(|w| &mut w.tabs).for_each(|t| (t.id, t.title) = (None, None));
        s
    };
    if history.first().is_some_and(|newest| layout(&newest.snapshot) == layout(&entry.snapshot)) {
        return history;
    }
    let mut out = vec![entry];
    out.extend(history);
    out.truncate(HISTORY_KEEP);
    out
}

pub fn history_to_json(history: &[HistoryEntry]) -> String {
    let list: Vec<Value> = history.iter().map(|e| json!({ "saved_at": e.saved_at, "snapshot": to_value(&e.snapshot) })).collect();
    serde_json::to_string_pretty(&json!({ "history": list })).unwrap_or_default() + "\n"
}

pub fn history_from_json(text: &str) -> Vec<HistoryEntry> {
    let Ok(value) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let Some(list) = value.get("history").and_then(Value::as_array) else { return Vec::new() };
    list.iter()
        .filter_map(|e| Some(HistoryEntry { saved_at: e.get("saved_at")?.as_u64()?, snapshot: from_value(e.get("snapshot")?) }))
        .filter(|e| !e.snapshot.windows.is_empty())
        .collect()
}

pub fn load_history(path: &Path) -> Vec<HistoryEntry> {
    std::fs::read_to_string(path).map(|text| history_from_json(&text)).unwrap_or_default()
}

pub fn save_history(path: &Path, history: &[HistoryEntry]) -> std::io::Result<()> {
    std::fs::rename(stage_json(path, &history_to_json(history))?, path)
}

/// How long ago `then` was, seen from `now` (both Unix seconds).
pub fn ago(now: u64, then: u64) -> String {
    let plural = |n: u64, unit: &str| if n == 1 { format!("1 {unit} ago") } else { format!("{n} {unit}s ago") };
    match now.saturating_sub(then) {
        s if s < 60 => "just now".to_string(),
        s if s < 3600 => plural(s / 60, "minute"),
        s if s < 86_400 => plural(s / 3600, "hour"),
        s if s < 2 * 86_400 => "yesterday".to_string(),
        s => plural(s / 86_400, "day"),
    }
}

/// (heading, body) offering entry `index` (0 is the newest) of `total`.
pub fn history_offer_text(entry: &HistoryEntry, now: u64, index: usize, total: usize) -> (String, String) {
    let (_, what) = offer_text(&entry.snapshot);
    // A permission warning already takes one of the two body lines.
    let page = format!("{} of {total}", index + 1);
    let body = match what.split_once('\n') {
        Some((warning, summary)) => format!("{warning}\n{page} · {summary}"),
        None => format!("{what}\n{page}"),
    };
    (format!("Reopen from {}?", ago(now, entry.saved_at)), body)
}

/// Decides when the sessions file is rewritten, so that what was open
/// last time isn't lost before the user has been asked about it, nor when
/// Ridge is quitting and its tabs are closing.
#[derive(Default)]
pub struct Keeper {
    /// Last time's sessions, until the user answers the offer.
    pending: Snapshot,
    include_single_pane: bool,
    /// What the file is known to hold.
    saved: Snapshot,
    /// What was last handed out to write, not yet known to have landed.
    offered: Snapshot,
    /// The last write error that was reported.
    last_error: Option<String>,
}

impl Keeper {
    /// Start from what the file held at launch.
    pub fn new(loaded: Snapshot) -> Keeper {
        Keeper { pending: loaded.clone(), saved: loaded, ..Keeper::default() }
    }

    /// Pane IDs restart at launch. Rebind encrypted scrollback even
    /// when the new window layout exactly matches the previous one.
    pub(crate) fn require_initial_save(&mut self) {
        self.saved = Snapshot::default();
        self.include_single_pane = true;
    }

    pub(crate) fn awaiting_answer(&self) -> bool {
        self.pending.worth_offering() || (self.include_single_pane && !self.pending.windows.is_empty())
    }

    /// Last time's snapshot, while the offer is unanswered (empty after).
    pub fn pending(&self) -> &Snapshot {
        &self.pending
    }

    /// The offer was answered: take last time's sessions.
    pub fn answer(&mut self) -> Snapshot {
        std::mem::take(&mut self.pending)
    }

    /// Titles can change every spinner tick and frames on every drag.
    /// Carry them on the next material save or clean quit instead of
    /// forcing a durable SQLCipher commit just for presentation.
    pub(crate) fn only_presentation_changed(&self, current: &Snapshot) -> bool {
        let saved = &self.saved.windows;
        current.windows.len() == saved.len() && current.windows.iter().zip(saved).all(|(a, b)| {
            a.active == b.active && a.teams == b.teams && a.splits == b.splits && a.tabs.len() == b.tabs.len() &&
                a.tabs.iter().zip(&b.tabs).all(|(new, old)| {
                    let TabSnap { cwd, agent, command, id, title: _, name } = new;
                    cwd == &old.cwd && agent == &old.agent && command == &old.command
                        && id == &old.id && name == &old.name
                })
        })
    }

    /// What to write now that `current` sessions are open, if anything.
    /// It stays due until `saved` says the write worked.
    pub fn to_save(&mut self, current: Snapshot, any_windows: bool) -> Option<&Snapshot> {
        if current == self.saved {
            self.last_error = None;
        }
        if self.awaiting_answer() || !any_windows || current == self.saved {
            return None;
        }
        self.offered = current;
        Some(&self.offered)
    }

    /// The snapshot from `to_save` was written.
    pub fn saved(&mut self) {
        self.saved = self.offered.clone();
        self.last_error = None;
    }

    /// The write failed. True if this error is new and worth logging.
    pub fn failed(&mut self, error: &str) -> bool {
        let new = self.last_error.as_deref() != Some(error);
        if new {
            self.last_error = Some(error.to_owned());
        }
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_layout_round_trips_without_changing_launch_data() {
        use crate::{pane::PaneId, splits::{Axis, Group}};
        let base = json!({"windows":[{"tabs":[
            {"id":11,"name":"Left","cwd":"/project","command":["git","status"]},
            {"id":21,"cwd":"/project","agent":"claude","session":"xyz"},
            {"id":31,"name":"Three"},{"id":41,"name":"Four"}
        ]}]});
        let flat = from_value(&base);
        let mut snap = flat.clone();
        let mut group = Group::team(&[PaneId(11),PaneId(21)], Axis::Right);
        group.resize(Some((1, 634)));
        group.zoom = true;
        snap.windows[0].splits.push(group);
        assert!(offer_text(&snap).1.contains("4 panes"));
        assert_eq!(from_json(&to_json(&snap)), snap);
        let mut keeper = Keeper::new(flat.clone());
        keeper.answer();
        assert!(!keeper.only_presentation_changed(&snap));
        let mut old = to_value(&snap);
        let splits = old["windows"][0].as_object_mut().unwrap().remove("splits").unwrap();
        assert_eq!(from_value(&old), flat);
        let good = &splits["groups"][0];
        for invalid in [
            json!({"version":2,"groups":[good]}),
            json!({"version":1,"groups":[good,good]}),
            json!({"version":1,"groups":[{"root":{"Pane":11},"focus":11,"zoom":true}]}),
        ] {
            let mut bad = base.clone();
            bad["windows"][0]["splits"] = invalid;
            assert_eq!(from_value(&bad), flat);
        }
        for (path, value) in [
            ("/groups/0/root/Pair/children/0/Pane", 99),
            ("/groups/0/root/Pair/children/1/Pane", 11),
            ("/groups/0/root/Pair/share", 0),
            ("/groups/0/root/Pair/share", 1001),
            ("/groups/0/focus", 31),
        ] {
            let mut bad = to_value(&snap);
            *bad["windows"][0]["splits"].pointer_mut(path).unwrap() = json!(value);
            assert_eq!(from_value(&bad), flat);
        }
        let mut duplicate = to_value(&snap);
        duplicate["windows"][0]["tabs"][2]["id"] = json!(11);
        let window = &from_value(&duplicate).windows[0];
        assert_eq!(window.tabs.len(), 4);
        assert!(window.splits.is_empty());
    }

    #[test]
    fn team_layout_survives_history_and_changes_force_a_durable_save() {
        use crate::{agent::teams::Teams, pane::PaneId};
        let mut group = Teams::default();
        group.join(PaneId(21), PaneId(20));
        let mut snap = two_windows();
        let ids = [PaneId(20), PaneId(21), PaneId(22)];
        snap.windows[0].teams = group.snapshot(ids.into_iter());
        let mut keeper = Keeper::new(snap.clone());
        keeper.answer();
        group.toggle_fold(PaneId(20));
        snap.windows[0].teams = group.snapshot(ids.into_iter());
        assert!(!keeper.only_presentation_changed(&snap));
        assert_eq!(from_json(&to_json(&snap)), snap);
        let history = vec![HistoryEntry { saved_at: 9, snapshot: snap }];
        assert_eq!(history_from_json(&history_to_json(&history)), history);
    }

    #[test]
    fn broken_or_unknown_groups_do_not_hide_tabs_or_change_launch_commands() {
        let base = json!({"windows":[{"tabs":[{"name":"A"}, {"name":"B"}, {"name":"C"}]}]});
        let flat = from_value(&base);
        assert!(to_value(&flat)["windows"][0].get("teams").is_none());
        for teams in [
            json!({"version":2,"groups":[{"lead":0,"members":[1]}]}),
            json!({"version":1,"groups":[{"lead":0,"members":[0]}]}),
            json!({"version":1,"groups":[{"lead":0,"members":[3]}]}),
            json!({"version":1,"groups":[{"lead":0,"members":[1,1]}]}),
            json!({"version":1,"groups":[{"lead":0,"members":[1]}, {"lead":1,"members":[2]}]}),
            json!({"version":1,"groups":[{"lead":0,"members":"bad"}]}),
        ] {
            let mut value = base.clone();
            value["windows"][0]["teams"] = teams;
            assert_eq!(from_value(&value), flat);
        }
    }

    #[test]
    fn a_tab_is_saved_with_what_it_was_doing() {
        let mut tab = agent_tab(Some("abc"), "/Users/me/ridge");
        tab.title = Some("Fix the login redirect".into());
        let snapshot = Snapshot { windows: vec![WindowSnap { tabs: vec![tab.clone(), shell("/tmp")], active: 0, ..Default::default() }] };
        assert_eq!(from_json(&to_json(&snapshot)), snapshot, "there and back");
        // Its name in a list: what it was, where, and what it was doing.
        assert_eq!(tab_label(&tab), ("claude — ridge".to_string(), Some("Fix the login redirect".to_string())));
        assert_eq!(tab_label(&shell("/Users/me/notes")), ("shell — notes".to_string(), None));
        assert_eq!(tab_label(&running(&["npm", "run", "dev"])), ("npm run dev — tmp".to_string(), None));
        assert_eq!(tab_label(&TabSnap::default()), ("shell".to_string(), None));
        // The same tabs doing something else are not a new entry in the history.
        let mut renamed = snapshot.clone();
        renamed.windows[0].tabs[0].title = Some("Something else".into());
        let history = push_history(Vec::new(), HistoryEntry { saved_at: 1, snapshot });
        assert_eq!(push_history(history.clone(), HistoryEntry { saved_at: 2, snapshot: renamed }).len(), 1);
    }

    #[test]
    fn a_name_you_gave_a_tab_is_saved_and_shown_over_what_the_program_says() {
        let mut tab = agent_tab(Some("abc"), "/Users/me/ridge");
        tab.title = Some("Fix the login redirect".into());
        tab.name = Some("Checkout lead".into());
        let snapshot = Snapshot { windows: vec![WindowSnap { tabs: vec![tab.clone(), shell("/tmp")], active: 0, ..Default::default() }] };
        let back = from_json(&to_json(&snapshot));
        assert_eq!(back, snapshot, "there and back");
        assert_eq!(back.windows[0].tabs[0].name.as_deref(), Some("Checkout lead"));
        // In the history list the name wins; what it was doing stays beside it.
        assert_eq!(tab_label(&tab), ("Checkout lead".to_string(), Some("Fix the login redirect".to_string())));
        // Cleared (renamed to nothing), the program's own title is back.
        tab.name = None;
        assert_eq!(tab_label(&tab).0, "claude — ridge");
        assert_eq!(tab_label(&TabSnap { name: Some("  ".into()), ..tab.clone() }).0, "claude — ridge");
        // A file from before names existed still loads.
        // Names read from a file get the same cleaning as one typed.
        let dirty = format!(r#"{{"windows":[{{"active":0,"tabs":[{{"cwd":"/tmp","name":"  A\u001b[31mB\n{}"}}]}}]}}"#, "x".repeat(100));
        let dirty = from_json(&dirty).windows[0].tabs[0].name.clone().unwrap();
        assert!(dirty.starts_with("A[31mBxx") && dirty.chars().count() == crate::agent::command::NAME_MAX, "{dirty}");
        let old = r#"{"windows":[{"active":0,"tabs":[{"cwd":"/tmp","title":"old"}]}]}"#;
        let old = from_json(old);
        assert_eq!(old.windows[0].tabs[0].name, None);
        assert_eq!(old.windows[0].tabs[0].title.as_deref(), Some("old"));
        // Two runs that differ only in a tab's name are different entries.
        let mut other = snapshot.clone();
        other.windows[0].tabs[0].name = Some("Another".into());
        let history = push_history(Vec::new(), HistoryEntry { saved_at: 1, snapshot });
        assert_eq!(push_history(history, HistoryEntry { saved_at: 2, snapshot: other }).len(), 2);
    }

    #[test]
    fn a_saved_run_says_when_in_local_time() {
        // 2026-12-10 08:30:00 UTC, read one hour east of it.
        let (now, east) = (1_796_891_400, 3600);
        assert_eq!(when(now - 600, now, east), "Today 09:20");
        assert_eq!(when(now - 10 * 3600, now, east), "Yesterday 23:30");
        assert_eq!(when(now - 9 * 3600 - 31 * 60, now, east), "Yesterday 23:59");
        assert_eq!(when(now - 2 * 86_400, now, east), "8 Dec 09:30");
        assert_eq!(when(now - 40 * 86_400, now, 0), "31 Oct 08:30");
    }

    #[test]
    fn a_run_that_did_not_end_cleanly_is_noticed() {
        let home = std::env::temp_dir().join(format!("ridge-running-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        // A first run ever: nothing crashed.
        assert!(!ended_badly(&home));
        mark_running(&home).unwrap();
        // Still marked at the next launch: it never got to say goodbye.
        assert!(ended_badly(&home));
        mark_clean(&home);
        assert!(!ended_badly(&home));
        mark_clean(&home);
        let _ = std::fs::remove_dir_all(&home);
    }

    fn claude(id: Option<&str>, cwd: &str) -> SavedSession {
        SavedSession::capture("claude", id, cwd.into(), &[])
    }

    fn shell(cwd: &str) -> TabSnap {
        TabSnap { cwd: Some(cwd.into()), ..Default::default() }
    }

    fn agent_tab(id: Option<&str>, cwd: &str) -> TabSnap {
        TabSnap { cwd: Some(cwd.into()), agent: Some(claude(id, cwd)), ..Default::default() }
    }

    fn other(agent: &str) -> TabSnap {
        TabSnap { cwd: Some("/tmp".into()), agent: Some(SavedSession::capture(agent, None, "/tmp".into(), &[])), ..Default::default() }
    }

    fn running(args: &[&str]) -> TabSnap {
        TabSnap { cwd: Some("/tmp".into()), command: Some(args.iter().map(|a| a.to_string()).collect()), id: Some(7), ..Default::default() }
    }

    fn input(text: &str, run: bool) -> Option<RestoreInput> {
        Some(RestoreInput { text: text.into(), run })
    }

    #[test]
    fn scrollback_is_kept_privately_per_tab_and_pruned() {
        let home = std::env::temp_dir().join(format!("ridge-scrollback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(load_scrollback(&home, 1), None);
        save_scrollback(&home, 1, "one\n").unwrap();
        save_scrollback(&home, 2, "two\n").unwrap();
        save_scrollback(&home, 1, "one again\n").unwrap();
        assert_eq!(load_scrollback(&home, 1).as_deref(), Some("one again\n"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(scrollback_dir(&home)), 0o700);
            assert_eq!(mode(scrollback_dir(&home).join("1.txt")), 0o600);
        }
        prune_scrollback(&home, &[2]);
        assert_eq!(load_scrollback(&home, 1), None);
        assert_eq!(load_scrollback(&home, 2).as_deref(), Some("two\n"));
        // Files that aren't Ridge's are left alone.
        std::fs::write(scrollback_dir(&home).join("notes.md"), "mine").unwrap();
        prune_scrollback(&home, &[]);
        assert!(scrollback_dir(&home).join("notes.md").exists());
        assert_eq!(load_scrollback(&home, 2), None);
    }

    #[test]
    fn a_window_is_only_put_back_where_it_can_be_reached() {
        let laptop = (0, 0, 3024, 1964);
        let left_monitor = (-2560, 0, 2560, 1440);
        let frame = |x, y| WindowFrame { x, y, w: 1800, h: 1100 };
        assert!(frame_reachable(frame(100, 80), &[laptop]));
        assert!(frame_reachable(frame(-2400, 40), &[laptop, left_monitor]), "on the second display");
        assert!(!frame_reachable(frame(-2400, 40), &[laptop]), "that display is gone");
        assert!(frame_reachable(frame(-1200, 40), &[laptop]), "straddling: a third of it still shows");
        assert!(!frame_reachable(frame(100, 5000), &[laptop]), "below every screen");
        // Hanging off the right edge with the strip still grabbable is fine;
        // a sliver is not.
        assert!(frame_reachable(frame(2700, 80), &[laptop]));
        assert!(!frame_reachable(frame(3000, 80), &[laptop]));
        assert!(!frame_reachable(frame(100, 80), &[]));
        assert!(!frame_reachable(WindowFrame { x: 0, y: 0, w: 0, h: 0 }, &[laptop]));
    }

    fn entry(saved_at: u64, cwd: &str) -> HistoryEntry {
        HistoryEntry { saved_at, snapshot: Snapshot { windows: vec![WindowSnap { tabs: vec![agent_tab(None, cwd), shell(cwd)], active: 0, ..Default::default() }] } }
    }

    #[test]
    fn history_keeps_the_newest_five_and_no_repeats() {
        let mut history = Vec::new();
        for i in 0..7 {
            history = push_history(history, entry(100 + i, &format!("/p/{i}")));
        }
        assert_eq!(history.len(), HISTORY_KEEP);
        assert_eq!(history[0].saved_at, 106, "newest first");
        assert_eq!(history[4].saved_at, 102);
        // Launching twice without changing anything adds nothing.
        let again = push_history(history.clone(), entry(999, "/p/6"));
        assert_eq!(again, history);
    }

    #[test]
    fn history_round_trips_through_json() {
        let history = vec![entry(200, "/a/ridge"), HistoryEntry { saved_at: 100, snapshot: two_windows() }];
        assert_eq!(history_from_json(&history_to_json(&history)), history);
        assert_eq!(history_from_json("junk"), vec![]);
    }

    #[test]
    fn ages_read_naturally() {
        let (m, h, d) = (60, 3600, 86_400);
        assert_eq!(ago(1000, 990), "just now");
        assert_eq!(ago(10 * m, 0), "10 minutes ago");
        assert_eq!(ago(m, 0), "1 minute ago");
        assert_eq!(ago(h + 5, 0), "1 hour ago");
        assert_eq!(ago(5 * h, 0), "5 hours ago");
        assert_eq!(ago(d + h, 0), "yesterday");
        assert_eq!(ago(3 * d, 0), "3 days ago");
        assert_eq!(ago(0, 50), "just now", "a clock that went backwards");
    }

    #[test]
    fn the_history_offer_says_when_and_what() {
        let (heading, body) = history_offer_text(&entry(0, "/a/ridge"), 3 * 3600, 1, 4);
        assert_eq!(heading, "Reopen from 3 hours ago?");
        assert_eq!(body, "2 tabs, 1 Claude session\n2 of 4");
    }

    #[test]
    fn a_missing_folder_never_continues_the_home_folders_latest_chat() {
        let mut tab = agent_tab(None, "/tmp");
        tab.cwd = None;
        assert_eq!(restore_input(&tab), None);
        tab.cwd = Some("/ridge-missing-test/nowhere".into());
        assert_eq!(restore_input(&tab), None);
    }

    #[test]
    fn a_reported_mode_change_requires_review_even_for_an_exact_session() {
        for mode in ["auto", "acceptEdits", "plan"] {
            let mut tab = agent_tab(Some("abc-123"), "/tmp");
            tab.agent.as_mut().unwrap().claude = ClaudeLaunch::default().with_reported_mode(Some(mode));
            let input = restore_input(&tab).unwrap();
            assert!(!input.run);
            assert!(input.text.ends_with(mode));
            assert!(tab_label(&tab).0.contains("Review settings"));
            assert!(tab_label(&tab).0.contains(mode));
            let snapshot = Snapshot { windows: vec![WindowSnap { tabs: vec![tab], ..Default::default() }] };
            assert!(offer_text(&snapshot).1.contains(mode));
            let entry = HistoryEntry { saved_at: 0, snapshot };
            let (_, body) = history_offer_text(&entry, 60, 0, 3);
            assert!(body.contains(mode) && body.contains("1 of 3"));
            assert_eq!(body.lines().count(), 2);
        }
    }

    #[test]
    fn agents_pick_their_conversations_back_up() {
        assert_eq!(restore_input(&agent_tab(Some("abc-123"), "/tmp")), input("claude --resume abc-123", true));
        assert_eq!(restore_input(&agent_tab(None, "/tmp")), input("claude --continue", true));
        // Without an id, let the user pick. Several tabs can share a folder.
        assert_eq!(restore_input(&other("codex")), input("codex resume", true));
        // Not checked against the real tools: left at the prompt.
        assert_eq!(restore_input(&other("opencode")), input("opencode --continue", false));
        assert_eq!(restore_input(&other("gemini")), input("gemini --resume", false));
        assert_eq!(restore_input(&other("mystery")), None);
        assert_eq!(restore_input(&shell("/tmp")), None);
    }

    #[test]
    fn a_running_program_is_offered_never_run() {
        assert_eq!(restore_input(&running(&["npm", "run", "dev"])), input("npm run dev", false));
        assert_eq!(restore_input(&running(&["ssh", "me@host"])), input("ssh me@host", false));
        // A nested login shell isn't worth typing.
        assert_eq!(restore_input(&running(&["-zsh"])), None);
        assert_eq!(restore_input(&running(&[])), None);
    }

    #[test]
    fn command_lines_are_quoted_and_never_carry_key_presses() {
        let line = |args: &[&str]| shell_line(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        assert_eq!(line(&["vim", "my file.txt"]).as_deref(), Some("vim 'my file.txt'"));
        assert_eq!(line(&["echo", "it's", "$HOME", ""]).as_deref(), Some(r#"echo 'it'\''s' '$HOME' ''"#));
        assert_eq!(line(&["make", "-j8", "a=b", "./x/y.z", "@scope/pkg:1,2+3%"]).as_deref(), Some("make -j8 a=b ./x/y.z @scope/pkg:1,2+3%"));
        for bad in ["a\nrm -rf ~", "a\rb", "\u{1b}[A", "a\tb", "\u{3}"] {
            assert_eq!(line(&["echo", bad]), None, "{bad:?}");
        }
        assert_eq!(line(&[&"x".repeat(5000)]), None, "absurdly long");
    }

    fn two_windows() -> Snapshot {
        Snapshot {
            windows: vec![
                WindowSnap { tabs: vec![agent_tab(Some("abc-123"), "/a/ridge"), shell("/a/my app"), agent_tab(None, "/a/api")], active: 2, frame: Some(WindowFrame { x: -1200, y: 40, w: 1800, h: 1100 }), ..Default::default() },
                WindowSnap { tabs: vec![running(&["npm", "run", "dev"]), other("codex")], active: 0, ..Default::default() },
                WindowSnap { tabs: vec![TabSnap::default()], active: 0, ..Default::default() },
            ],
        }
    }

    #[test]
    fn codex_tabs_restore_distinct_threads_in_the_same_folder() {
        let mut snap = Snapshot::default();
        let mut window = WindowSnap::default();
        for id in ["round1-id-123", "019bbf12-7000-7111-8abc-123456789abc"] {
            let mut tab = other("codex");
            tab.agent.as_mut().unwrap().session = Some(id.into());
            window.tabs.push(tab);
        }
        snap.windows.push(window);
        let restored = from_json(&to_json(&snap));
        let tabs = &restored.windows[0].tabs;
        assert_eq!(restore_input(&tabs[0]), input("codex resume round1-id-123", true));
        assert_eq!(restore_input(&tabs[1]), input("codex resume 019bbf12-7000-7111-8abc-123456789abc", true));
        for bad in ["--last", "-p", "", "x y", "a\nb", "$(echo hi)", &"x".repeat(65)] {
            let mut session = tabs[0].agent.clone().unwrap();
            session.session = Some(bad.into());
            assert_eq!(resume_command(&session), None, "{bad:?}");
        }
    }

    #[test]
    fn claude_launch_options_belong_to_one_tab_through_history() {
        let snapshot = from_json(r#"{"windows":[{"tabs":[
            {"cwd":"/tmp","agent":"claude","session":"one","name":"Build",
             "claude":{"skip_permissions":true,"model":"sonnet","effort":"high"}},
            {"cwd":"/tmp","agent":"claude","session":"two"},
            {"cwd":"/tmp","agent":"codex","session":"three","claude":{"skip_permissions":true}}
        ]}]}"#);
        let entries = history_from_json(&history_to_json(&[HistoryEntry { saved_at: 10, snapshot }]));
        let snap = &entries[0].snapshot;
        let tabs = &snap.windows[0].tabs;
        assert_eq!(restore_input(&tabs[0]), input("claude --resume one --dangerously-skip-permissions --model sonnet --effort high", true));
        assert_eq!(restore_input(&tabs[1]), input("claude --resume two", true));
        assert_eq!(restore_input(&tabs[2]), input("codex resume three", true));
        assert!(tab_label(&tabs[0]).0.contains("Bypass"));
        assert!(offer_text(snap).1.contains("bypass"));
    }

    #[test]
    fn a_private_settings_file_is_not_replayed_and_its_absence_requires_review() {
        let argv = ["claude", "--settings", "private.json", "--dangerously-skip-permissions"].map(String::from);
        let mut tab = agent_tab(Some("one"), "/tmp");
        tab.agent = Some(SavedSession::capture("claude", Some("one"), "/tmp".into(), &argv));
        assert_eq!(restore_input(&tab), input("claude --resume one --dangerously-skip-permissions", false));
    }

    #[test]
    fn bypass_never_auto_runs_in_a_different_conversation_or_directory() {
        let snap = from_json(r#"{"windows":[{"tabs":[
            {"cwd":"/tmp","agent":"claude","claude":{"permission_mode":"bypassPermissions"}},
            {"cwd":"/tmp/ridge-nonexistent-directory-for-tests/gone","session":"abc",
             "agent":"claude","claude":{"skip_permissions":true}}
        ]}]}"#);
        let tabs = &snap.windows[0].tabs;
        assert_eq!(restore_input(&tabs[0]), input("claude --continue --permission-mode bypassPermissions", false));
        assert_eq!(restore_input(&tabs[1]), None);
    }

    #[test]
    fn a_known_session_resumes_by_id() {
        let s = claude(Some("0b5e1c2a-7f3d-4e21-9a10-1234567890ab"), "/tmp");
        assert_eq!(resume_command(&s).as_deref(), Some("claude --resume 0b5e1c2a-7f3d-4e21-9a10-1234567890ab"));
    }

    #[test]
    fn without_an_id_the_folders_last_conversation_continues() {
        assert_eq!(resume_command(&claude(None, "/tmp")).as_deref(), Some("claude --continue"));
    }

    #[test]
    fn nothing_unsafe_is_ever_typed_into_a_shell() {
        for bad in ["x; rm -rf ~", "$(reboot)", "a b", "", "id`ls`", "a\nb", &"a".repeat(200)] {
            assert_eq!(resume_command(&claude(Some(bad), "/tmp")), None, "{bad:?}");
        }
        let other = SavedSession::capture("codex; reboot", None, "/tmp".into(), &[]);
        assert_eq!(resume_command(&other), None);
    }

    #[test]
    fn encrypted_autosave_coalesces_only_cosmetic_changes() {
        let mut snapshot = two_windows();
        let mut keeper = Keeper::new(snapshot.clone());
        keeper.answer();
        for n in 0..1000 {
            snapshot.windows[0].tabs[0].title = Some(format!("step {n}"));
            snapshot.windows[0].frame = Some(WindowFrame { x: n, y: 0, w: 800, h: 600 });
            assert!(keeper.only_presentation_changed(&snapshot));
        }
        assert!(keeper.to_save(snapshot.clone(), true).is_some());
        snapshot.windows[0].tabs[0].name = Some("Review".into());
        assert!(!keeper.only_presentation_changed(&snapshot));
        keeper.require_initial_save();
        assert!(!keeper.only_presentation_changed(&two_windows()));
    }

    #[test]
    fn a_snapshot_round_trips_through_json() {
        assert_eq!(from_json(&to_json(&two_windows())), two_windows());
        assert_eq!(from_json(&to_json(&Snapshot::default())), Snapshot::default());
    }

    #[test]
    fn unreadable_json_gives_an_empty_snapshot() {
        assert_eq!(from_json("nope"), Snapshot::default());
        assert_eq!(from_json("{}"), Snapshot::default());
        // The earlier flat format (a list of sessions) isn't a snapshot.
        assert_eq!(from_json(r#"{"sessions":[{"agent":"claude","cwd":"/tmp"}]}"#), Snapshot::default());
        // A window with no readable tabs is dropped; an active index past the end is pulled in.
        let text = r#"{"windows":[{"tabs":"x"},{"active":9,"tabs":[{"cwd":"/tmp"}]}]}"#;
        assert_eq!(from_json(text), Snapshot { windows: vec![WindowSnap { tabs: vec![shell("/tmp")], active: 0, ..Default::default() }] });
    }

    #[test]
    fn save_and_load_use_the_file() {
        let home = std::env::temp_dir().join(format!("ridge-sessions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let path = sessions_path(&home);
        assert_eq!(load(&path), Snapshot::default());
        save(&path, &two_windows()).unwrap();
        assert_eq!(load(&path), two_windows());
    }

    #[test]
    fn encrypted_restore_preserves_a_single_pane_until_answered_and_always_rebinds_text() {
        let snap = Snapshot { windows: vec![WindowSnap { tabs: vec![shell("/tmp")], ..Default::default() }] };
        let mut keeper=Keeper::new(snap.clone());
        keeper.require_initial_save();
        assert!(keeper.awaiting_answer());
        assert!(keeper.to_save(snap.clone(),true).is_none());
        assert_eq!(keeper.answer(),snap);
        assert!(!keeper.awaiting_answer());
        assert_eq!(keeper.to_save(snap.clone(),true),Some(&snap));
    }

    #[test]
    fn only_more_than_a_fresh_launch_is_worth_offering() {
        assert!(!Snapshot::default().worth_offering());
        let one_shell = Snapshot { windows: vec![WindowSnap { tabs: vec![shell("/tmp")], active: 0, ..Default::default() }] };
        assert!(!one_shell.worth_offering());
        let one_agent = Snapshot { windows: vec![WindowSnap { tabs: vec![agent_tab(None, "/tmp")], active: 0, ..Default::default() }] };
        assert!(one_agent.worth_offering());
        let two_shells = Snapshot { windows: vec![WindowSnap { tabs: vec![shell("/a"), shell("/b")], active: 0, ..Default::default() }] };
        assert!(two_shells.worth_offering());
        // One tab, but something was running in it.
        let busy = Snapshot { windows: vec![WindowSnap { tabs: vec![running(&["npm", "run", "dev"])], active: 0, ..Default::default() }] };
        assert!(busy.worth_offering());
        assert_eq!((two_windows().tab_count(), two_windows().agent_count()), (6, 3));
    }

    #[test]
    fn the_offer_says_what_would_come_back() {
        let (heading, body) = offer_text(&two_windows());
        assert_eq!(heading, "Reopen where you left off?");
        assert_eq!(body, "3 windows, 6 tabs, 3 agent sessions");
        let one = Snapshot { windows: vec![WindowSnap { tabs: vec![agent_tab(None, "/tmp"), shell("/a")], active: 0, ..Default::default() }] };
        assert_eq!(offer_text(&one).1, "2 tabs, 1 Claude session");
        let lone = Snapshot { windows: vec![WindowSnap { tabs: vec![agent_tab(None, "/a/ridge")], active: 0, ..Default::default() }] };
        assert_eq!(offer_text(&lone).1, "1 Claude session, in ridge");
        let busy = Snapshot { windows: vec![WindowSnap { tabs: vec![running(&["npm", "run", "dev"])], active: 0, ..Default::default() }] };
        assert_eq!(offer_text(&busy).1, "1 tab, in tmp");
    }

    #[test]
    fn last_times_snapshot_is_kept_until_the_offer_is_answered() {
        let mut keeper = Keeper::new(two_windows());
        assert_eq!(keeper.pending(), &two_windows());
        let fresh = Snapshot { windows: vec![WindowSnap { tabs: vec![shell("/tmp")], active: 0, ..Default::default() }] };
        // Only the fresh launch tab is open: the file must not be replaced.
        assert_eq!(keeper.to_save(fresh.clone(), true), None);
        assert_eq!(keeper.answer(), two_windows());
        assert!(!keeper.pending().worth_offering());
        assert_eq!(keeper.to_save(fresh.clone(), true), Some(&fresh), "answered: now the file follows the tabs");
    }

    #[test]
    fn a_failed_error_is_reported_once() {
        let mut keeper = Keeper::new(Snapshot::default());
        assert!(keeper.failed("disk full"));
        assert!(!keeper.failed("disk full"));
        assert!(keeper.failed("read-only"));
        keeper.saved();
        assert!(keeper.failed("read-only"), "a success starts the count again");
    }

    #[test]
    fn the_file_follows_the_tabs_and_is_written_only_on_change() {
        let mut keeper = Keeper::new(Snapshot::default());
        let one = Snapshot { windows: vec![WindowSnap { tabs: vec![agent_tab(Some("abc"), "/tmp")], active: 0, ..Default::default() }] };
        assert_eq!(keeper.to_save(one.clone(), true), Some(&one));
        keeper.saved();
        assert_eq!(keeper.to_save(one.clone(), true), None, "nothing changed");
        // Quitting: every window is gone, the snapshot stays on file.
        assert_eq!(keeper.to_save(Snapshot::default(), false), None);
    }
}
