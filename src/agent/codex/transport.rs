//! A private Unix WebSocket for one Codex TUI, backed by that installation's
//! own app-server over stdio. Never bind a TCP port or save RPC traffic.
use super::router::Router;
use serde_json::Value;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

const MAX_FRAME: usize = 64 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

struct Owned(Child);
impl Drop for Owned {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            // SAFETY: this is our own child, not yet reaped. Give its
            // shutdown handler a chance to restore the user's terminal.
            unsafe {
                libc::kill(self.0.id() as libc::pid_t, libc::SIGTERM);
            }
            if let Ok(None) = status(&mut self.0, Duration::from_millis(800)) {
                let _ = self.0.kill();
            }
        }
        let _ = self.0.wait();
    }
}

/// Kept outside both children so that terminal cleanup runs last, even on
/// a failed handshake or when a crashed TUI left its terminal in raw mode.
struct Terminal(libc::termios);

impl Terminal {
    fn capture() -> io::Result<Self> {
        let mut attr = std::mem::MaybeUninit::uninit();
        // SAFETY: tcgetattr initializes attr on success.
        unsafe {
            if libc::tcgetattr(libc::STDIN_FILENO, attr.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(attr.assume_init()))
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // SAFETY: restore the exact attributes captured from the same PTY.
        unsafe {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.0);
        }
        let _ = io::stdout().write_all(b"\x1b[<u\x1b[?2004l\x1b[?1004l\x1b[?1000l\x1b[?1002l\x1b[?1006l\x1b[?1049l\x1b[0m\x1b[?25h");
        let _ = io::stdout().flush();
    }
}

fn status(child: &mut Child, timeout: Duration) -> io::Result<Option<i32>> {
    let until = Instant::now() + timeout;
    loop {
        if let Some(s) = child.try_wait()? {
            return Ok(Some(
                s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
            ));
        }
        if Instant::now() >= until {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

// Probe the selected executable, never a second PATH lookup. Bound the
// wait and the output, and keep stdin and diagnostics off the user's PTY.
fn probe(exe: &Path, arg: &str) -> io::Result<String> {
    let (reader, writer) = UnixStream::pair()?;
    let mut child = Owned(
        Command::new(exe)
            .arg(arg)
            .stdin(Stdio::null())
            .stdout(std::os::fd::OwnedFd::from(writer))
            .stderr(Stdio::null())
            .spawn()?,
    );
    if status(&mut child.0, Duration::from_secs(3))? != Some(0) {
        return Err(io::Error::other(
            "Codex compatibility check failed or timed out",
        ));
    }
    reader.set_nonblocking(true)?;
    let mut text = String::new();
    reader.take(65537).read_to_string(&mut text)?;
    if text.len() > 65536 {
        return Err(io::Error::other("unexpected Codex probe output"));
    }
    Ok(text)
}

pub(super) fn check_compatibility(exe: &Path) -> Result<(), String> {
    // Add releases after running tests/codex.rs with the installed TUI.
    let version = probe(exe, "--version").map_err(|e| e.to_string())?;
    let number = version
        .trim()
        .strip_prefix("codex-cli ")
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 48
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
        })
        .ok_or("unrecognized Codex CLI version")?;
    if !super::VERIFIED_VERSIONS.contains(&number) {
        return Err(format!(
            "Codex CLI {number} has not been verified with this Ridge build"
        ));
    }
    if !probe(exe, "--help")
        .map_err(|e| e.to_string())?
        .contains("unix://PATH")
    {
        return Err("this CLI does not advertise local socket support".into());
    }
    Ok(())
}

pub(super) fn run(
    exe: &Path,
    args: &[String],
    config: &[String],
    socket: &Path,
    pane: &str,
) -> io::Result<i32> {
    let home = std::env::home_dir().ok_or_else(|| io::Error::other("No private Ridge directory"))?;
    let base = crate::agent::storage::socket_dir(&home)?;
    let dir = tempfile::Builder::new()
        .prefix("cx-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(base)?;
    use std::os::unix::fs::PermissionsExt;
    let path = dir.path().join("rpc");
    if path.as_os_str().len() >= 104 || path.to_str().is_none() {
        return Err(io::Error::other("Private socket path unavailable"));
    }
    let listener = UnixListener::bind(&path)?;
    listener.set_nonblocking(true)?;
    let terminal = Terminal::capture()?;
    let mut ui = Owned(
        Command::new(exe)
            .arg("--remote")
            .arg(format!("unix://{}", path.display()))
            .args(args)
            .env("RIDGE_CODEX_ACTIVE", "1")
            .spawn()?,
    );
    let deadline = Instant::now() + TIMEOUT;
    let stream = loop {
        match listener.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if let Some(code) = status(&mut ui.0, Duration::from_millis(25))? {
                    if code == 0 {
                        std::mem::forget(terminal);
                    } else if code < 128 {
                        return Err(io::Error::other("Codex exited before connecting"));
                    }
                    return Ok(code);
                }
                if Instant::now() >= deadline {
                    return Err(io::Error::other(
                        "Codex did not connect to the local socket",
                    ));
                }
            }
            Err(e) => return Err(e),
        }
    };
    drop(listener);
    // Make Ridge commands discoverable to this app server alone. The
    // temporary skill goes away with the session, even on an early exit.
    let skill = install_skill(dir.path());
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let mut ws = tungstenite::accept(stream).map_err(io::Error::other)?;
    let mut server = Owned(
        Command::new(exe)
            .arg("app-server")
            .arg("--stdio")
            .args(config)
            // Only the relay should report to Ridge. An agent's own
            // subprocesses must not inherit the pane's socket credentials.
            .env_remove("RIDGE_SOCKET")
            .env_remove("RIDGE_MEMORY_V1")
            .env_remove("RIDGE_AWARENESS_V1")
            .env_remove("RIDGE_PANE")
            .env_remove("RIDGE_BIN")
            .env("RIDGE_CODEX_ACTIVE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let mut input = server.0.stdin.take().unwrap();
    let mut output = server.0.stdout.take().unwrap();
    let mut router = Router::new(socket, pane);
    let result = relay(
        &mut ws,
        &mut input,
        &mut output,
        &mut router,
        skill.as_deref(),
    );
    let thread = router.thread().to_owned();
    let in_session = router.opening_or_started();
    router.close();
    let _ = ws.close(None);
    drop(ws);
    drop(input);
    drop(output);
    let _ = status(&mut server.0, Duration::from_millis(600));
    let code = status(&mut ui.0, Duration::from_secs(2)).ok().flatten();
    if let Some(code) = code
        && result.is_ok()
    {
        if code == 0 {
            std::mem::forget(terminal);
        } else {
            drop(terminal);
        }
        if !thread.is_empty() {
            eprintln!("Resume in Ridge with: ridge codex resume {thread}");
        }
        return Ok(code);
    }
    let err = result
        .err()
        .unwrap_or_else(|| io::Error::other("lost the Codex connection"));
    if !in_session {
        return Err(err);
    }
    // Once a thread could have started, never re-send the initial prompt.
    drop(ui);
    drop(terminal);
    eprintln!("ridge: Codex disconnected ({err}). No prompt was replayed.");
    if !thread.is_empty() {
        eprintln!("Resume with standalone Codex: RIDGE_CODEX=0 codex resume {thread}");
    }
    Ok(1)
}

fn fd(fd: RawFd) -> libc::pollfd {
    libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }
}
fn send(input: &mut impl Write, line: &str) -> io::Result<()> {
    if line.contains('\n') {
        let value: Value = serde_json::from_str(line)?;
        serde_json::to_writer(&mut *input, &value)?;
    } else {
        input.write_all(line.as_bytes())?;
    }
    input.write_all(b"\n")
}

// The version alone cannot tell us whether the matching local server
// speaks the protocol the relay expects. Check the live handshake before
// letting the TUI open a conversation. Never inject an extra RPC.
#[derive(Default)]
enum Startup {
    #[default]
    New,
    Initializing(Value),
    Ready,
}

impl Startup {
    fn client(&mut self, text: &str) -> io::Result<()> {
        if matches!(self, Self::Ready) {
            return Ok(());
        }
        let message: Value = serde_json::from_str(text)?;
        if !matches!(self, Self::New)
            || message["method"] != "initialize"
            || !(message["id"].is_string() || message["id"].is_number())
        {
            return Err(io::Error::other("incompatible Codex startup request"));
        }
        *self = Self::Initializing(message["id"].clone());
        Ok(())
    }

    fn server(&mut self, text: &str) -> io::Result<()> {
        let message: Value = serde_json::from_str(text)?;
        if !message["method"].is_null() {
            return Ok(()); // A notification may precede the response.
        }
        if !matches!(self, Self::Initializing(id) if *id == message["id"])
            || !message["error"].is_null()
            || message["result"]["userAgent"]
                .as_str()
                .is_none_or(str::is_empty)
            || message["result"]["platformFamily"] != "unix"
        {
            return Err(io::Error::other("incompatible Codex app-server response"));
        }
        *self = Self::Ready;
        Ok(())
    }
}

fn relay(
    ws: &mut WebSocket<UnixStream>,
    input: &mut impl Write,
    output: &mut (impl Read + AsRawFd),
    router: &mut Router<'_>,
    mut skill: Option<&Path>,
) -> io::Result<()> {
    let mut startup = Startup::New;
    let deadline = Instant::now() + TIMEOUT;
    let mut bytes = [0u8; 32768];
    let mut line = Vec::new();
    loop {
        let reply = router.reply_fd();
        let followup = router.followup_fd();
        let mut fds = [
            fd(ws.get_ref().as_raw_fd()),
            fd(output.as_raw_fd()),
            fd(reply.map_or(-1, |(raw, _)| raw)),
            fd(followup.map_or(-1, |(raw, _)| raw)),
        ];
        let timeout = if matches!(startup, Startup::Ready) {
            -1
        } else {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::other("Codex initialization timed out"));
            }
            remaining.as_millis().max(1) as i32
        };
        // SAFETY: fds contains four initialized entries for the duration
        // of poll. Negative descriptors are ignored by poll.
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) } < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        // Service the TUI first when two people answer the same request.
        if fds[0].revents != 0 {
            loop {
                ws.get_ref().set_nonblocking(true)?;
                let message = ws.read();
                ws.get_ref().set_nonblocking(false)?;
                match message {
                    Ok(Message::Text(text)) => {
                        startup.client(&text)?;
                        if router.client(&text) {
                            let registered = router.register_tools(&text);
                            send(input, registered.as_deref().unwrap_or(&text))?;
                            if skill.is_some()
                                && serde_json::from_str::<Value>(&text)
                                    .is_ok_and(|v| v["method"] == "initialized")
                                && let Some(path) = skill.take()
                            {
                                let setup = serde_json::json!({"id":SKILL_ID,"method":"skills/extraRoots/set","params":{"extraRoots":[path]}});
                                send(input, &setup.to_string())?;
                            }
                        }
                    }
                    Ok(Message::Close(_)) | Err(tungstenite::Error::ConnectionClosed) => {
                        return Ok(());
                    }
                    Ok(Message::Ping(_)) => ws.flush().map_err(io::Error::other)?,
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => {
                        break;
                    }
                    Err(e) => return Err(io::Error::other(e)),
                }
            }
        }
        if fds[1].revents != 0 {
            let n = output.read(&mut bytes)?;
            if n == 0 {
                return Err(io::Error::other("Codex app server stopped"));
            }
            for chunk in bytes[..n].split_inclusive(|c| *c == b'\n') {
                if line.len() + chunk.len() > MAX_FRAME {
                    return Err(io::Error::other("Codex frame exceeds 64 MiB"));
                }
                line.extend_from_slice(chunk);
                if line.last() == Some(&b'\n') {
                    line.pop();
                    let text = std::str::from_utf8(&line).map_err(io::Error::other)?;
                    if !text.is_empty()
                        && !router.delivery_response(text)
                        && !(text.contains(SKILL_ID)
                            && serde_json::from_str::<Value>(text)
                                .is_ok_and(|v| v["id"] == SKILL_ID && v["method"].is_null()))
                    {
                        if !matches!(startup, Startup::Ready) {
                            startup.server(text)?;
                            if matches!(startup, Startup::Ready) {
                                router.ready();
                            }
                        }
                        if let Some(response) = router.status_response(text).or_else(|| router.memory_response(text)) {
                            send(input, &response.to_string())?;
                        } else {
                            router.server(text);
                            ws.send(Message::text(text)).map_err(io::Error::other)?;
                        }
                    }
                    line.clear();
                }
            }
        }
        if fds[2].revents != 0
            && router.reply_fd() == reply
            && let Some((response, resolved)) = router.answer()
        {
            send(input, &response.to_string())?;
            ws.send(Message::text(resolved.to_string()))
                .map_err(io::Error::other)?;
        }
        if fds[3].revents != 0
            && router.followup_fd() == followup
            && let Some(request) = router.followup()
        {
            send(input, &request.to_string())?;
        }
    }
}

const SKILL_ID: &str = "ridge.skills.init";
fn install_skill(path: &Path) -> Option<std::path::PathBuf> {
    use std::{env, fs};
    if env::var("RIDGE_CODEX_SKILL").as_deref() == Ok("0") {
        return None;
    }
    let home = env::home_dir()?;
    let config = env::var_os("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    if config.join("skills/ridge/SKILL.md").exists()
        || home.join(".agents/skills/ridge/SKILL.md").exists()
        || env::current_dir()
            .ok()?
            .ancestors()
            .any(|p| p.join(".agents/skills/ridge/SKILL.md").exists())
    {
        return None;
    }
    let root = path.join("skills");
    fs::create_dir_all(root.join("ridge")).ok()?;
    fs::write(
        root.join("ridge/SKILL.md"),
        include_str!("../../../assets/codex-skill/SKILL.md"),
    )
    .ok()?;
    root.canonicalize().ok()
}
