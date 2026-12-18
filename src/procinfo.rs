//! Which program is in the foreground of a terminal, and in which folder:
//! used for tab titles and for opening new tabs in the current folder.

use std::fmt;
use std::path::{Path, PathBuf};

/// Capture this before listening for clients. Linux can append " (deleted)"
/// to current_exe() after a rebuild. New panes must still be given the
/// original installation path, not the kernel's diagnostic name.
#[cfg(unix)]
pub(crate) fn ridge_path() -> Option<&'static Path> {
    static PATH: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| std::env::current_exe().and_then(|p| p.canonicalize()).ok())
        .as_deref()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForegroundInfo {
    pub pid: i32,
    pub name: String,
    /// The command line (empty when it can't be read).
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
}

/// The foreground process of the terminal whose PTY master is `pty_fd`.
#[cfg(unix)]
pub fn foreground(pty_fd: std::os::fd::RawFd) -> Option<ForegroundInfo> {
    let pid = foreground_pid(pty_fd)?;
    Some(ForegroundInfo { pid, name: process_name(pid)?, args: process_args(pid).unwrap_or_default(), cwd: process_cwd(pid) })
}

#[cfg(unix)]
pub(crate) fn foreground_pid(pty_fd: std::os::fd::RawFd) -> Option<i32> {
    // SAFETY: tcgetpgrp only reads the terminal's foreground group.
    let pid = unsafe { libc::tcgetpgrp(pty_fd) };
    (pid > 1).then_some(pid)
}

#[cfg(target_os = "macos")]
fn process_name(pid: i32) -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: proc_name writes at most `buf.len()` bytes and returns the length.
    let len = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (len > 0).then(|| String::from_utf8_lossy(&buf[..len as usize]).into_owned())
}

#[cfg(target_os = "macos")]
pub(crate) fn process_cwd(pid: i32) -> Option<PathBuf> {
    use std::ffi::CStr;
    use std::mem::{MaybeUninit, size_of};
    // Adapted from Alacritty's daemon.rs (Apache-2.0), see NOTICE.
    let mut info = MaybeUninit::<libc::proc_vnodepathinfo>::uninit();
    let size = size_of::<libc::proc_vnodepathinfo>() as i32;
    // SAFETY: proc_pidinfo fills at most `size` bytes of `info` and returns
    // how many it wrote; only a full write is read.
    let got = unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDVNODEPATHINFO, 0, info.as_mut_ptr().cast(), size)
    };
    if got != size {
        return None;
    }
    // SAFETY: fully written, checked above.
    let info = unsafe { info.assume_init() };
    // SAFETY: the kernel NUL-terminates vip_path.
    let path = unsafe { CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast()) };
    let path = path.to_str().ok()?;
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// The command line of `pid` (KERN_PROCARGS2: argc, the exec path, NUL
/// padding, then argc NUL-terminated arguments).
#[cfg(target_os = "macos")]
fn process_args(pid: i32) -> Option<Vec<String>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size: libc::size_t = 0;
    // SAFETY: a size query (null buffer) on a valid mib.
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    let mut buf = vec![0u8; size];
    // SAFETY: `buf` holds `size` bytes; the kernel writes at most that and
    // updates `size`.
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    buf.truncate(size);
    parse_procargs2(&buf)
}

#[cfg(any(target_os = "macos", test))]
fn parse_procargs2(buf: &[u8]) -> Option<Vec<String>> {
    let argc = i32::from_ne_bytes(buf.get(..4)?.try_into().ok()?) as usize;
    let rest = &buf[4..];
    // Skip the exec path and the NUL padding after it.
    let path_end = rest.iter().position(|&b| b == 0)?;
    let start = path_end + rest[path_end..].iter().position(|&b| b != 0)?;
    let args = rest[start..]
        .split(|&b| b == 0)
        .take(argc)
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    Some(args)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn process_args(pid: i32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    Some(proc_cmdline(&raw))
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn proc_cmdline(raw: &[u8]) -> Vec<String> {
    // Only the final NUL terminates the list. Empty arguments are significant.
    if raw.is_empty() { return Vec::new(); }
    raw.strip_suffix(&[0]).unwrap_or(raw).split(|&b| b == 0)
        .map(|a| String::from_utf8_lossy(a).into_owned()).collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn process_name(pid: i32) -> Option<String> {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(comm.trim_end().to_owned())
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn process_cwd(pid: i32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabTitle {
    pub program: String,
    pub folder: String,
}

impl fmt::Display for TabTitle {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.folder.is_empty() {
            write!(f, "{}", self.program)
        } else {
            write!(f, "{} — {}", self.program, self.folder)
        }
    }
}

/// The title of a tab that was given `name`: that, and nothing after it
/// (the name says what the tab is; its folder would only crowd it).
pub fn named(name: &str) -> TabTitle {
    TabTitle { program: name.to_string(), folder: String::new() }
}

/// The longest task shown as a tab's name.
pub const TASK_MAX: usize = 48;

/// What an agent says it is doing, from the title it set: `None` when
/// that is only its own name, or looks like a shell's title.
pub fn agent_task(agent: &str, osc: &str) -> Option<String> {
    let task = task_text(agent, osc)?;
    Some(if task.chars().count() > TASK_MAX { task.chars().take(TASK_MAX - 1).chain(['…']).collect::<String>() } else { task })
}

/// The same, whole: what the agent says it is doing, without the mark
/// it spins in front.
pub fn task_text(agent: &str, osc: &str) -> Option<String> {
    let title = osc.trim();
    // A shell's title: a path, or user@host:path.
    if title.starts_with(['~', '/']) || (title.contains('@') && title.contains(':')) {
        return None;
    }
    // Past the mark it spins in front (✳, ⠐, *).
    let task = title.trim_start_matches(|c: char| !(c.is_alphanumeric() || "[(\"'`".contains(c))).trim();
    let plain = task.to_lowercase();
    if task.is_empty() || plain == agent || plain == format!("{agent} code") || crate::agent::DEFAULT_AGENTS.contains(&plain.as_str()) {
        return None;
    }
    Some(task.to_string())
}

/// The title a tab shows. Shells: `program — folder`, whatever title they
/// set. Agents: `task — folder` once they say what they are doing. Other programs that
/// set a title (vim, htop, ssh) show it, as `program` with no folder.
pub fn display_title(title: &TabTitle, agent: Option<&str>, only_shell: bool, osc: Option<&str>) -> TabTitle {
    if let Some(agent) = agent {
        // By what it is doing, if it says; else by the agent's name,
        // whatever runs it (`node`, `python3.12`). The icon says which agent.
        let name = osc.and_then(|osc| agent_task(agent, osc)).unwrap_or_else(|| agent.to_string());
        return TabTitle { program: name, folder: title.folder.clone() };
    }
    match osc.map(str::trim).filter(|t| !t.is_empty()) {
        Some(osc) if !only_shell => TabTitle { program: osc.to_string(), folder: String::new() },
        _ => title.clone(),
    }
}

/// `program — folder`, or `program — folder · branch` in a git repository:
/// the folder is `~` for home, `/` for root, `?` when
/// unknown, and otherwise its last component. Login shells report their name
/// as `-zsh`; the dash is dropped.
pub fn tab_title(info: &ForegroundInfo, home: &Path) -> TabTitle {
    title_with_branch(info, home, info.cwd.as_deref().and_then(crate::git::branch))
}

pub(crate) fn title_with_branch(info: &ForegroundInfo, home: &Path, branch: Option<String>) -> TabTitle {
    let program = crate::agent::detect::program_name(&info.args, &info.name);
    let folder = match &info.cwd {
        None => "?".to_owned(),
        Some(cwd) if cwd == home => "~".to_owned(),
        Some(cwd) => match cwd.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => "/".to_owned(),
        },
    };
    // In a git repository: the branch too.
    let folder = match branch {
        Some(branch) => format!("{folder} · {branch}"),
        None => folder,
    };
    TabTitle { program, folder }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, cwd: Option<&str>) -> ForegroundInfo {
        ForegroundInfo { pid: 1, name: name.into(), args: Vec::new(), cwd: cwd.map(PathBuf::from) }
    }

    #[test]
    fn the_title_names_the_git_branch() {
        let repo = std::env::temp_dir().join(format!("ridge-title-{}", std::process::id())).join("api");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/login-fix\n").unwrap();
        let title = tab_title(&info("zsh", repo.to_str()), Path::new("/Users/me"));
        assert_eq!(title.to_string(), "zsh — api · login-fix");
        // An agent's title keeps it.
        assert_eq!(display_title(&title, Some("claude"), false, None).to_string(), "claude — api · login-fix");
    }

    #[test]
    fn proc_cmdline_preserves_an_explicit_empty_tool_list() {
        assert_eq!(proc_cmdline(b"claude\0--tools\0\0"), ["claude", "--tools", ""]);
        assert!(proc_cmdline(b"").is_empty());
    }

    #[test]
    fn procargs2_skips_exec_path_and_padding() {
        let mut buf = 2i32.to_ne_bytes().to_vec();
        buf.extend_from_slice(b"/x/versions/2.1.321\0\0\0claude\0--resume\0HOME=/Users/j\0");
        assert_eq!(parse_procargs2(&buf), Some(vec!["claude".to_string(), "--resume".to_string()]));
    }

    fn t(program: &str, folder: &str) -> TabTitle {
        TabTitle { program: program.into(), folder: folder.into() }
    }

    #[test]
    fn a_named_tab_shows_its_name_alone() {
        assert_eq!(named("Checkout lead").to_string(), "Checkout lead");
    }

    #[test]
    fn a_task_is_the_agents_title_without_its_mark_and_whole() {
        // The mark Claude spins in front of its title is not part of it.
        assert_eq!(task_text("claude", "✳ README from PLAN.md").as_deref(), Some("README from PLAN.md"));
        assert_eq!(task_text("claude", "◐ LEAD.md instructions").as_deref(), Some("LEAD.md instructions"));
        assert_eq!(task_text("claude", "⠐ Fix the login redirect").as_deref(), Some("Fix the login redirect"));
        // Whole, where a tab's name is cut short.
        let long = "x".repeat(TASK_MAX + 20);
        assert_eq!(task_text("claude", &long).as_deref(), Some(long.as_str()));
        assert_eq!(agent_task("claude", &long).unwrap().chars().count(), TASK_MAX);
        assert_eq!((task_text("claude", "✳ Claude Code"), task_text("claude", "~/ridge")), (None, None));
    }

    #[test]
    fn an_agent_tab_is_named_for_what_the_agent_is_doing() {
        let named = |osc: Option<&str>| display_title(&t("claude", "api"), Some("claude"), false, osc).to_string();
        // Its own title is its task; the marks it spins in front are not.
        assert_eq!(named(Some("✳ Fix login redirect")), "Fix login redirect — api");
        assert_eq!(named(Some("⠐ Fix login redirect ")), "Fix login redirect — api");
        assert_eq!(named(Some("* [2] Fix login")), "[2] Fix login — api");
        // No task yet (nothing set, or only its own name): the agent's name.
        for none in [None, Some(""), Some("✳ "), Some("claude"), Some("✳ Claude Code"), Some("Claude")] {
            assert_eq!(named(none), "claude — api", "{none:?}");
        }
        // A title that is a path or a command line is the shell's, not a task.
        assert_eq!(named(Some("~/api")), "claude — api");
        assert_eq!(named(Some("me@mac:~/api")), "claude — api");
        // Never a wall of text in a tab.
        let long = named(Some(&"word ".repeat(40)));
        assert!(long.chars().count() <= TASK_MAX + " — api".len() && long.contains('…'), "{long}");
    }

    #[test]
    fn agent_run_by_an_interpreter_is_titled_by_agent() {
        assert_eq!(display_title(&t("node", "web"), Some("codex"), false, Some("codex")).to_string(), "codex — web");
        assert_eq!(display_title(&t("python3.12", "docs"), Some("aider"), false, None).to_string(), "aider — docs");
    }

    #[test]
    fn other_programs_show_their_title() {
        assert_eq!(
            display_title(&t("vim", "api"), None, false, Some("main.rs (~/api) - VIM")).to_string(),
            "main.rs (~/api) - VIM"
        );
        assert_eq!(display_title(&t("vim", "api"), None, false, None).to_string(), "vim — api");
    }

    #[test]
    fn shells_ignore_stale_titles() {
        assert_eq!(display_title(&t("zsh", "~"), None, true, Some("old")).to_string(), "zsh — ~");
    }

    #[test]
    fn title_uses_argv_name() {
        let fg = ForegroundInfo {
            pid: 1,
            name: "2.1.321".into(),
            args: vec!["claude".into()],
            cwd: Some(PathBuf::from("/Users/j/code/api")),
        };
        assert_eq!(tab_title(&fg, Path::new("/Users/j")).to_string(), "claude — api");
    }

    #[test]
    fn title_uses_last_folder_component() {
        let t = tab_title(&info("claude", Some("/Users/j/code/api")), Path::new("/Users/j"));
        assert_eq!(t.to_string(), "claude — api");
    }

    #[test]
    fn home_is_tilde() {
        assert_eq!(tab_title(&info("zsh", Some("/Users/j")), Path::new("/Users/j")).folder, "~");
    }

    #[test]
    fn root_is_slash() {
        assert_eq!(tab_title(&info("zsh", Some("/")), Path::new("/Users/j")).folder, "/");
    }

    #[test]
    fn login_shell_dash_is_dropped() {
        assert_eq!(tab_title(&info("-zsh", Some("/tmp")), Path::new("/Users/j")).program, "zsh");
    }

    #[test]
    fn unknown_cwd_is_question_mark() {
        assert_eq!(tab_title(&info("vim", None), Path::new("/Users/j")).folder, "?");
    }
}
