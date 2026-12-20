//! The channel an agent's hooks reach Ridge by: a private Unix socket.
//! Hooks run detached from the terminal, so they can't print a signal;
//! `ridge hook` connects here instead. The message format is in
//! `agent::hooks`.

use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use crate::agent::hooks;
use crate::agent::awareness::{self, Problem, Query, Report};
use crate::agent::memory_peer::Peer;
use crate::events::{EventProxy, PaneEvent};
use crate::pane::PaneId;

/// The most a hook report may be.
pub const MAX_MESSAGE: u64 = 64 * 1024;

/// What `ask` says when the reply was more than `MAX_MESSAGE`.
pub const TOO_LONG: &str = "the answer was too long to deliver";

/// How long either end waits on the other.
const IO_TIMEOUT: Duration = Duration::from_millis(500);
// A sender has to stay alive for the listener's process checks. Give
// queued one-shot calls room behind stalled clients, within Claude's 5s
// hook deadline. Keep each individual socket read bounded at 500ms.
const VERDICT_WAIT: Duration = Duration::from_secs(2);

// A lone NAK cannot be a provider answer or a memory response. Keep EOF
// for accepted one-way reports and dismissed questions, including older
// running Ridge versions that use the same socket protocol.
const REFUSED: u8 = 0x15;

fn refused() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied,
        "report rejected. Run the command in the foreground of its original Ridge tab")
}

// A weak reference cannot keep a terminal alive or turn into an unrelated
// descriptor when a pane closes. Look up the live foreground for each report.
type Terminals = std::collections::HashMap<PaneId, std::sync::Weak<std::fs::File>>;

#[derive(Clone, Default)]
pub(crate) struct PaneSources(std::sync::Arc<std::sync::Mutex<Terminals>>);

impl PaneSources {
    pub(crate) fn register(&self, pane: PaneId, pty: &std::sync::Arc<std::fs::File>) {
        if let Ok(mut panes) = self.0.lock() {
            panes.retain(|_, source| source.strong_count() != 0);
            panes.insert(pane, std::sync::Arc::downgrade(pty));
        }
    }

    fn foreground(&self, pane: PaneId) -> Option<i32> {
        use std::os::fd::AsRawFd;
        let terminal = self.0.lock().ok()?.get(&pane)?.upgrade()?;
        crate::procinfo::foreground_pid(terminal.as_raw_fd())
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionQuery {
    ridge_decisions: Option<String>,
}

/// Listens until dropped, then removes its socket.
pub struct HookServer {
    path: PathBuf,
    _launcher: Option<tempfile::TempDir>,
}

impl HookServer {
    /// The filename tells pane clients which process must answer.
    pub fn path_in(dir: &Path) -> PathBuf {
        dir.join(format!("ridge-{}.sock", std::process::id()))
    }

    pub fn start_default(proxy: EventProxy) -> io::Result<HookServer> {
        let home = std::env::home_dir().ok_or_else(|| io::Error::other("home directory missing"))?;
        let dir = crate::agent::storage::socket_dir(&home)?;
        let path = Self::path_in(&dir);
        // Only reclaim a stale socket for our own PID under verified storage.
        if path.symlink_metadata().is_ok_and(|meta| meta.file_type().is_socket()) {
            std::fs::remove_file(&path)?;
        }
        Self::start(path, proxy)
    }

    /// Listen on an unused path and hand each report to its pane.
    pub fn start(path: PathBuf, proxy: EventProxy) -> io::Result<HookServer> {
        let _ = crate::procinfo::ridge_path();
        let sources = proxy.sources.clone();
        Self::listen(path, proxy, move |pane| sources.foreground(pane), Peer::is_ridge)
    }

    /// Headless integration harnesses have no PTYs. Only their own process
    /// and its children may submit reports to their temporary listener.
    #[doc(hidden)]
    pub fn start_headless(path: PathBuf, proxy: EventProxy) -> io::Result<HookServer> {
        // Integration tests execute the relay as a separate test binary.
        Self::listen(path, proxy, |_| Some(std::process::id() as i32), |_| true)
    }

    fn listen(path: PathBuf, proxy: EventProxy,
        foreground: impl Fn(PaneId) -> Option<i32> + Send + 'static,
        relay: fn(&Peer) -> bool,
    ) -> io::Result<HookServer> {
        let listener = UnixListener::bind(&path)?;
        // Only this user's programs may report.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        std::thread::Builder::new().name("hook server".into()).spawn(move || {
            let mut budget = awareness::ReadBudget::default();
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let peer = Peer::from_stream(&stream);
                let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
                // Binary previews have their own framing and size limits.
                // Authenticate the fixed-size pane header before queuing any
                // payload. Never feed preview bytes to the hooks parser.
                let mut first = [0u8; 1];
                if stream.read_exact(&mut first).is_err() { continue; }
                if first == [0] {
                    let mut id = [0; 8];
                    if stream.read_exact(&mut id).is_err() { continue; }
                    let pane = PaneId(u64::from_be_bytes(id));
                    if peer.is_some_and(|p| relay(&p) && foreground(pane).is_some_and(|leader|
                        p.belongs_to(leader) && foreground(pane) == Some(leader))) {
                        crate::output::receive(stream, proxy.for_pane(pane));
                    } else {
                        let _ = stream.write_all(&[REFUSED]);
                    }
                    continue;
                }
                if !first[0].is_ascii() { continue; }
                let mut message = String::from(first[0] as char);
                if (&stream).take(MAX_MESSAGE + 1).read_to_string(&mut message).is_err()
                    || message.len() as u64 > MAX_MESSAGE {
                    continue;
                }
                let Some((pane, body)) = message.split_once('\n') else { continue };
                let Ok(id) = pane.trim().parse() else { continue };
                let pane = PaneId(id);
                let Some(peer) = peer.filter(|peer| foreground(pane).is_some_and(|leader| {
                    peer.belongs_to(leader) && foreground(pane) == Some(leader)
                })) else {
                    log::debug!("discarded report from outside the foreground pane");
                    let _ = stream.write_all(&[REFUSED]);
                    continue;
                };
                if let Some(key) = body.strip_prefix(awareness::PREFIX) {
                    // Only the Ridge CLI or relay in this pane's foreground tree.
                    // No client can name a different team, project or session.
                    if !relay(&peer) {
                        let _ = stream.write_all(&[REFUSED]);
                    } else if !budget.allow(pane, std::time::Instant::now()) {
                        let _ = stream.write_all(Report::Error { error: Problem::RateLimited }.json().as_bytes());
                    } else if let Some(query) = Query::parse(key) {
                        proxy.send_to(pane, PaneEvent::Awareness(peer, query, crate::events::Reply::new(stream)));
                    } else {
                        let _ = stream.write_all(Report::Error { error: Problem::InvalidRequest }.json().as_bytes());
                    }
                    continue;
                }
                if let Some(body) = body.strip_prefix("memory-v1 ") {
                    if let Ok(query) = serde_json::from_str::<DecisionQuery>(body)
                        && query.ridge_decisions.as_ref().is_none_or(|q| q.len() <= crate::agent::memory::MAX_QUERY)
                    {
                        proxy.send_to(pane, PaneEvent::Decisions(peer, query.ridge_decisions, crate::events::Reply::new(stream)));
                    }
                    continue;
                }
                if let Some((pane, report)) = crate::agent::codex::Report::decode(&message) {
                    if !relay(&peer) {
                        let _ = stream.write_all(&[REFUSED]);
                        continue;
                    }
                    let reply = report.event.expects_reply()
                        .then(|| crate::events::Reply::new(stream));
                    proxy.send_to(pane, PaneEvent::Codex(Box::new(report), reply));
                    continue;
                }
                if let Some((pane, name)) = crate::agent::command::decode_name(&message) {
                    proxy.send_to(pane, PaneEvent::Name(name));
                    continue;
                }
                if let Some((pane, tab)) = crate::agent::command::decode_tab(&message) {
                    proxy.send_to(pane, PaneEvent::OpenTab(tab));
                    continue;
                }
                let context = hooks::context(&message);
                if let Some((pane, usage)) = crate::agent::usage::decode(&message) {
                    proxy.send_to(pane, PaneEvent::HookUsage(Box::new(usage), context));
                    continue;
                }
                if let (Some((pane, always)), Some((_, hooks::HookSignal::Permission(text)))) =
                    (hooks::decode_permission(&message), hooks::decode(&message))
                {
                    // Its hook stays connected, waiting for the answer.
                    let reply = crate::events::Reply::new(stream);
                    let detail = hooks::decode_tool(&message).map(|(_, tool)| tool);
                    proxy.send_to(pane, PaneEvent::HookAsk { message: text, detail, always, choices: Vec::new(), context, keep: false, reply });
                    continue;
                }
                if let Some((pane, tool)) = hooks::decode_tool(&message) {
                    proxy.send_to(pane, PaneEvent::HookTool(tool));
                }
                if let (Some((pane, choices)), Some((_, hooks::HookSignal::Waiting(text)))) =
                    (hooks::decode_question(&message), hooks::decode(&message))
                {
                    // Its hook stays connected, waiting for a choice.
                    let reply = crate::events::Reply::new(stream);
                    let keep = hooks::decode_keep(&message);
                    proxy.send_to(pane, PaneEvent::HookAsk { message: text, detail: None, always: None, choices, context, keep, reply });
                    continue;
                }
                match hooks::decode(&message) {
                    Some((pane, signal)) => proxy.send_to(pane, PaneEvent::Hook(signal, context)),
                    None => log::debug!("unreadable hook report dropped"),
                }
            }
        })?;
        Ok(HookServer { path, _launcher: None })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn enable_codex(&mut self) {
        self._launcher = crate::agent::codex::launcher_dir();
    }
}

impl Drop for HookServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

static ACTIVE: OnceLock<PathBuf> = OnceLock::new();

/// Make `path` the socket new panes are told about.
pub fn announce(path: &Path) {
    let _ = ACTIVE.set(path.to_path_buf());
}

/// The socket new panes are told about, if Ridge is listening.
pub fn active() -> Option<&'static Path> {
    ACTIVE.get().map(PathBuf::as_path)
}

fn socket_pid(path: &Path) -> Option<u32> {
    path.file_name()?.to_str()?.strip_prefix("ridge-")?.strip_suffix(".sock")?.parse().ok()
}

/// The other Ridges running now: those with a socket in `dir` whose
/// process is `alive` (a killed one leaves its socket behind).
pub fn other_ridges(dir: &Path, me: u32, alive: impl Fn(u32) -> bool) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut others: Vec<u32> = entries
        .filter_map(|entry| socket_pid(&entry.ok()?.path()))
        .filter(|&pid| pid != me && alive(pid))
        .collect();
    others.sort_unstable();
    others
}

/// Whether another Ridge is running for this user.
pub fn another_ridge_is_running() -> bool {
    // SAFETY: signal 0 sends nothing; it only asks whether the process exists.
    let alive = |pid: u32| i32::try_from(pid).is_ok_and(|pid| unsafe { libc::kill(pid, 0) } == 0);
    let others = |dir: &Path| !other_ridges(dir, std::process::id(), alive).is_empty();
    // Older releases may still have windows open during an upgrade.
    active().and_then(Path::parent).is_some_and(others) || others(&std::env::temp_dir())
}

/// All production endpoints carry the Ridge PID in the path inherited
/// from the pane. Verify the connected peer before sending any data.
pub(crate) fn connect(socket: &Path) -> io::Result<UnixStream> {
    let expected = socket_pid(socket)
        .ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, "missing Ridge process ID"))?;
    let stream = UnixStream::connect(socket)?;
    if crate::agent::memory_peer::pid(&stream).map(|p| p as u32) != Some(expected) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "could not verify the Ridge process"));
    }
    Ok(stream)
}

/// The pane must have inherited the new server's memory capability. Old
/// servers must never see a query as a hook or status report.
pub(crate) fn memory_request(socket: &Path, pane: &str, term: Option<&str>) -> Option<String> {
    if std::env::var_os("RIDGE_MEMORY_V1").as_deref() != Some(socket.as_os_str()) {
        return None;
    }
    let msg = format!("memory-v1 {}", serde_json::json!({"ridge_decisions": term}));
    retry_memory(|wait| ask_script(socket, pane, &msg, wait).ok().flatten())
}

pub(crate) fn awareness_request(socket: &Path, pane: &str, query: Query) -> Result<Report, Problem> {
    if std::env::var_os("RIDGE_AWARENESS_V1").as_deref() != Some(socket.as_os_str())
        || pane.parse::<u64>().is_err() {
        return Err(Problem::Unavailable);
    }
    let body = format!("{}{}", awareness::PREFIX, query.key());
    let reply = ask_script(socket, pane, &body, VERDICT_WAIT).map_err(|e| {
        if e.kind() == io::ErrorKind::PermissionDenied { Problem::Rejected } else { Problem::Unavailable }
    })?.ok_or(Problem::Unavailable)?;
    Report::decode(&reply, query)
}

// Retry only a read-only lookup and only on explicit contention. Waiting in
// the client keeps the GUI and the shared socket listener responsive. Each
// attempt rechecks the sender, current project and sharing policy.
pub(crate) const MEMORY_BUSY: &str = "memory-v1 busy";

fn retry_memory(mut read: impl FnMut(Duration) -> Option<String>) -> Option<String> {
    let deadline = std::time::Instant::now() + VERDICT_WAIT;
    for delay in [5, 10, 20, 40, 80, 0] {
        let remaining = deadline.checked_duration_since(std::time::Instant::now())?;
        let reply = read(remaining)?;
        if reply != MEMORY_BUSY {
            return Some(reply);
        }
        if delay == 0 || std::time::Instant::now() + Duration::from_millis(delay) >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(delay));
    }
    None
}

#[test]
fn lookup_retries_busy_but_never_retries_a_denial() {
    let mut calls = 0;
    let result = retry_memory(|_| {
        calls += 1;
        Some(if calls == 1 { MEMORY_BUSY } else { "available" }.into())
    });
    assert_eq!(result.as_deref(), Some("available"));
    assert_eq!(calls, 2);
    assert_eq!(retry_memory(|_| { calls += 1; None }), None);
    assert_eq!(calls, 3);
}

/// Set the timeout before signalling end of request. A fast server may
/// reply and close as soon as it sees EOF. On macOS, changing the timeout
/// after that close can fail with EINVAL even with a valid reply queued.
pub(crate) fn finish_request(stream: &UnixStream, wait: Duration) -> io::Result<()> {
    stream.set_read_timeout(Some(wait))?;
    stream.shutdown(std::net::Shutdown::Write)
}

/// Send one hook report (`ridge hook` does this). Quick to fail: a hook
/// must never hold its agent up.
pub fn send(socket: &Path, pane: &str, json: &str) -> io::Result<()> {
    let message = hooks::encode(pane, json);
    if message.len() as u64 > MAX_MESSAGE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the report was too long to deliver"));
    }
    let mut stream = connect(socket)?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    stream.write_all(message.as_bytes())?;
    // A one-shot client must remain alive until the server has verified it.
    finish_request(&stream, VERDICT_WAIT)?;
    let mut reply = [0];
    match stream.read(&mut reply)? {
        0 => Ok(()),
        _ if reply[0] == REFUSED => Err(refused()),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected response to a report")),
    }
}

/// Send a permission request and wait up to `wait` for Ridge's answer
/// (`ridge hook` does this). `None`: no answer, the agent's own prompt
/// stands. An answer over `MAX_MESSAGE` is an error, never an empty reply.
pub fn ask(socket: &Path, pane: &str, json: &str, wait: Duration) -> io::Result<Option<String>> {
    match ask_script(socket, pane, json, wait) {
        Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok(None),
        result => result,
    }
}

/// A script has no fallback picker and needs to know when the wait expired.
pub fn ask_script(socket: &Path, pane: &str, json: &str, wait: Duration) -> io::Result<Option<String>> {
    let message = hooks::encode(pane, json);
    if message.len() as u64 > MAX_MESSAGE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the request was too long to deliver"));
    }
    let mut stream = connect(socket)?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    stream.write_all(message.as_bytes())?;
    // That's the whole request; now only the answer is to come.
    finish_request(&stream, wait)?;
    let mut bytes = Vec::new();
    // Never accept a partial reply when the read fails.
    stream.take(MAX_MESSAGE + 1).read_to_end(&mut bytes).map_err(|e| match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => io::Error::new(io::ErrorKind::TimedOut, "timed out waiting for an answer"),
        _ => e,
    })?;
    if bytes.len() as u64 > MAX_MESSAGE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, TOO_LONG));
    }
    if bytes == [REFUSED] {
        return Err(refused());
    }
    let answer = std::str::from_utf8(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Some(answer.trim().to_string()).filter(|a| !a.is_empty()))
}

/// How long a hook waits for an answer: a little under Claude Code's own
/// limit for a hook (600 s).
pub const ANSWER_WAIT: Duration = Duration::from_secs(570);

/// The environment that lets a pane's programs report: the socket, the
/// pane, and this binary.
pub fn pane_env(socket: &Path, pane: PaneId) -> Vec<(String, String)> {
    let mut env = vec![
        ("RIDGE_SOCKET".to_string(), socket.to_string_lossy().into_owned()),
        ("RIDGE_PANE".to_string(), pane.0.to_string()),
        ("RIDGE_MEMORY_V1".to_string(), socket.to_string_lossy().into_owned()),
        ("RIDGE_AWARENESS_V1".to_string(), socket.to_string_lossy().into_owned()),
    ];
    if let Some(exe) = crate::procinfo::ridge_path() {
        env.push(("RIDGE_BIN".to_string(), exe.to_string_lossy().into_owned()));
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_a_hook_server_never_removes_an_unrelated_file() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let path = home.path().join("occupied.sock");
        std::fs::write(&path, b"keep").unwrap();
        let (proxy, _rx) = EventProxy::channel();
        assert!(HookServer::start(path.clone(), proxy).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"keep");
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_socket_without_an_expected_process_cannot_receive_requests() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let path = home.path().join("unidentified.sock");
        let _listener = UnixListener::bind(&path).unwrap();
        assert_eq!(send(&path, "1", "{}").unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_report_waits_for_verification_behind_two_idle_connections() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let (proxy, rx) = EventProxy::channel();
        let server = HookServer::start_headless(HookServer::path_in(home.path()), proxy).unwrap();
        let _first = UnixStream::connect(server.path()).unwrap();
        let _second = UnixStream::connect(server.path()).unwrap();
        send(server.path(), "1", r#"{"hook_event_name":"Stop"}"#).unwrap();
        assert!(matches!(rx.recv_timeout(Duration::from_secs(2)),
            Ok(crate::events::UserEvent::Pane { id: PaneId(1), event: PaneEvent::Hook(..) })));
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn requests_only_go_to_the_expected_ridge_process() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let path = home.path().join(format!("ridge-{}.sock", std::process::id() + 1));
        let listener = UnixListener::bind(&path).unwrap();
        let err = send(&path, "1", "{}").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        let err = ask_script(&path, "1", "{}", IO_TIMEOUT).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        listener.set_nonblocking(true).unwrap();
        for _ in 0..2 {
            let (mut peer, _) = listener.accept().unwrap();
            assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
        }

        let path = HookServer::path_in(home.path());
        let (proxy, rx) = EventProxy::channel();
        let server = HookServer::start_headless(path, proxy).unwrap();
        send(server.path(), "1", r#"{"hook_event_name":"Stop"}"#).unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(2)).is_ok());
    }

    /// A listener that reads the request, then sends `reply` and closes.
    fn answer_with(reply: Vec<u8>) -> (tempfile::TempDir, PathBuf, std::thread::JoinHandle<()>) {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let path = HookServer::path_in(dir.path());
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            stream.read_to_string(&mut request).unwrap();
            // The reader may stop early once it has seen too much.
            let _ = stream.write_all(&reply);
        });
        (dir, path, server)
    }

    #[test]
    fn an_invalid_utf8_reply_is_not_silently_rewritten() {
        let (_dir, path, server) = answer_with(vec![b'x', 0xff]);
        let got = ask(&path, "1", "{}", Duration::from_secs(2));
        server.join().unwrap();
        assert_eq!(got.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_long_answer_arrives_whole() {
        for answer in ["x".repeat(53), "y".repeat(300), "z".repeat(4000), "é".repeat(300)] {
            let word = hooks::answers_word(std::slice::from_ref(&answer));
            let (_dir, path, server) = answer_with(format!("{word}\n").into_bytes());
            let got = ask(&path, "1", "{}", Duration::from_secs(2)).unwrap().unwrap();
            server.join().unwrap();
            assert_eq!(hooks::answers_from_word(&got), Some(vec![answer]));
        }
    }

    #[test]
    fn an_answer_too_big_to_deliver_is_an_error_not_silence() {
        let (_dir, path, server) = answer_with(vec![b'x'; MAX_MESSAGE as usize + 10]);
        let err = ask(&path, "1", "{}", Duration::from_secs(2)).unwrap_err();
        server.join().unwrap();
        assert_eq!(err.to_string(), TOO_LONG);
    }

    #[test]
    fn a_reply_of_exactly_the_limit_still_arrives() {
        let (_dir, path, server) = answer_with(vec![b'x'; MAX_MESSAGE as usize]);
        let got = ask(&path, "1", "{}", Duration::from_secs(2)).unwrap().unwrap();
        server.join().unwrap();
        assert_eq!(got.len(), MAX_MESSAGE as usize);
    }
}
