//! Read access belongs to a live foreground pane. RIDGE_PANE by itself
//! is a routing hint, never authority to query a different pane.
use super::memory::Project;
use std::{os::unix::net::UnixStream, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pid: i32,
    start: (u64, u64),
    // Only project lookups require a readable and unchanged directory.
    // Ordinary hooks can outlive a worktree they started in.
    cwd: Option<PathBuf>,
}

#[cfg(target_os = "macos")]
fn identity(pid: i32) -> Option<(i32, (u64, u64))> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let len = size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: only read the BSD process info after a complete write.
    unsafe {
        if libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            len,
        ) != len
        {
            return None;
        }
        let info = info.assume_init();
        Some((
            info.pbi_ppid as i32,
            (info.pbi_start_tvsec, info.pbi_start_tvusec),
        ))
    }
}
#[cfg(target_os = "linux")]
fn identity(pid: i32) -> Option<(i32, (u64, u64))> {
    let raw = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields: Vec<_> = raw.rsplit_once(')')?.1.split_whitespace().collect();
    Some((
        fields.get(1)?.parse().ok()?,
        (fields.get(19)?.parse().ok()?, 0),
    ))
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn identity(_: i32) -> Option<(i32, (u64, u64))> {
    None
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn pid(stream: &UnixStream) -> Option<i32> {
    use std::os::fd::AsRawFd;
    #[cfg(target_os = "macos")]
    let (level, option, mut cred) = (libc::SOL_LOCAL, libc::LOCAL_PEERPID, 0i32);
    #[cfg(target_os = "linux")]
    let (level, option, mut cred) = (
        libc::SOL_SOCKET,
        libc::SO_PEERCRED,
        libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        },
    );
    let expected = std::mem::size_of_val(&cred) as libc::socklen_t;
    let mut len = expected;
    // SAFETY: the credential and size match this platform's socket option.
    if unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            level,
            option,
            (&raw mut cred).cast(),
            &mut len,
        )
    } != 0
        || len != expected
    {
        return None;
    }
    #[cfg(target_os = "linux")]
    let cred = cred.pid;
    (cred > 1).then_some(cred)
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn pid(_: &UnixStream) -> Option<i32> {
    None
}

impl Peer {
    pub(crate) fn process_key(pid: i32) -> Option<(i32, (u64, u64))> {
        Some((pid, identity(pid)?.1))
    }

    pub(crate) fn is_leader(&self, pid: i32) -> bool {
        self.pid == pid && self.is_ridge()
    }

    pub(crate) fn from_stream(stream: &UnixStream) -> Option<Self> {
        let pid = pid(stream)?;
        Some(Self {
            pid,
            start: identity(pid)?.1,
            cwd: crate::procinfo::process_cwd(pid),
        })
    }

    // Agents often launch the command through a shell or worker. Walk up
    // to the PTY's foreground leader, never just to its login shell.
    pub(crate) fn belongs_to(&self, foreground: i32) -> bool {
        if foreground <= 1 || identity(self.pid).map(|i| i.1) != Some(self.start) {
            return false;
        }
        let mut p = self.pid;
        for _ in 0..48 {
            if p == foreground {
                return true;
            }
            let Some((parent, _)) = identity(p) else {
                return false;
            };
            p = parent;
            if p <= 1 {
                break;
            }
        }
        false
    }

    /// Codex relay messages originate in Ridge itself. A foreground
    /// process's name and argv are not proof of its executable.
    pub(crate) fn is_ridge(&self) -> bool {
        let Some(actual) = executable(self.pid).and_then(|path| path.metadata().ok()) else {
            return false;
        };
        crate::procinfo::ridge_path().is_some_and(|path| matches_ridge(path, &actual))
            && identity(self.pid).is_some_and(|(_, start)| start == self.start)
    }

    pub(crate) fn project(&self, foreground: i32) -> Option<Project> {
        let cwd = self.cwd.as_deref()?;
        if !self.belongs_to(foreground) || crate::procinfo::process_cwd(self.pid)? != cwd {
            return None;
        }
        let project = Project::at(cwd)?;
        (Project::at(&crate::procinfo::process_cwd(foreground)?)? == project).then_some(project)
    }
}

fn matches_ridge(path: &std::path::Path, actual: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    let same = |file: &std::fs::Metadata| (file.dev(), file.ino()) == (actual.dev(), actual.ino());
    #[cfg(target_os = "linux")]
    {
        // Existing relays can still be running the old inode. New CLI
        // invocations must match the installed file at the captured path.
        let Ok(running) = std::fs::metadata("/proc/self/exe") else {
            return false;
        };
        if same(&running) {
            return true;
        }
        // A build with umask 002 can be writable by the user's group.
        // Do not accept a new owner, a different writable group or a
        // world-writable replacement.
        // SAFETY: getegid takes no arguments and cannot fail.
        let group = unsafe { libc::getegid() };
        if actual.uid() != running.uid()
            || actual.mode() & 0o002 != 0
            || (actual.mode() & 0o020 != 0 && (actual.gid() != group || running.gid() != group))
            || path.canonicalize().as_deref().ok() != Some(path)
        {
            return false;
        }
    }
    path.symlink_metadata()
        .is_ok_and(|file| file.is_file() && same(&file))
}

#[cfg(target_os = "linux")]
fn executable(pid: i32) -> Option<PathBuf> {
    Some(PathBuf::from(format!("/proc/{pid}/exe")))
}

#[cfg(target_os = "macos")]
fn executable(pid: i32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buf = [0u8; 4096];
    // SAFETY: proc_pidpath writes at most the supplied buffer length.
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if n <= 0 {
        return None;
    }
    let path = std::ffi::CStr::from_bytes_until_nul(&buf).ok()?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(path.to_bytes())))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn executable(_: i32) -> Option<PathBuf> {
    None
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::{
        fs,
        io::{Read, Write},
        os::unix::net::UnixListener,
        process::Command,
    };
    #[test]
    #[cfg(target_os = "linux")]
    fn an_upgrade_keeps_the_running_relay_and_accepts_only_the_installed_replacement() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("ridge");
        let next = tmp.path().join("next");
        fs::write(&path, "old build").unwrap();
        fs::write(&next, "new build").unwrap();
        fs::set_permissions(&next, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(tmp.path().join("another"), "unrelated").unwrap();
        let running = fs::metadata("/proc/self/exe").unwrap();
        let new = fs::metadata(&next).unwrap();
        assert!(!matches_ridge(&path, &new));
        fs::rename(&next, &path).unwrap();
        assert!(matches_ridge(&path, &running));
        assert!(matches_ridge(&path, &new));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o775)).unwrap();
        assert!(matches_ridge(&path, &fs::metadata(&path).unwrap()));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(!matches_ridge(&path, &fs::metadata(&path).unwrap()));
        let other = fs::metadata(tmp.path().join("another")).unwrap();
        assert!(!matches_ridge(&path, &other));
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("another"), &path).unwrap();
        assert!(!matches_ridge(&path, &other));
    }

    #[test]
    fn the_connecting_process_must_stay_in_the_foreground_project() {
        let tmp = tempfile::tempdir_in("/tmp").unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::create_dir_all(root.join(".git/refs")).unwrap();
        fs::create_dir(root.join(".git/objects")).unwrap();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/main").unwrap();
        let listener = UnixListener::bind(root.join("test.sock")).unwrap();
        let mut child = Command::new("python3")
            .arg("-I")
            .arg("-c")
            .arg(
                r#"
import socket,os
s=socket.socket(socket.AF_UNIX)
s.connect("test.sock")
s.settimeout(4)
s.recv(1)
os.chdir("..")
s.send(b"x")
s.recv(1)
"#,
            )
            .current_dir(&root)
            .spawn()
            .unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        let peer = Peer::from_stream(&stream).unwrap();
        assert!(!peer.is_ridge());
        let pid = std::process::id() as i32;
        let mut same = Peer {
            pid,
            start: identity(pid).unwrap().1,
            cwd: Some(root.clone()),
        };
        assert!(same.is_ridge());
        same.start.1 += 1;
        assert!(!same.is_ridge());
        let fg = child.id() as i32;
        assert_eq!(peer.project(fg), Some(Project::at(&root).unwrap()));
        let no_cwd = Peer {
            cwd: None,
            ..peer.clone()
        };
        assert!(no_cwd.belongs_to(fg));
        assert_eq!(no_cwd.project(fg), None);
        assert_eq!(peer.project(fg + 100000), None);
        let mut stale = peer.clone();
        stale.start.1 += 1;
        assert_eq!(stale.project(fg), None);
        stream.write_all(b"x").unwrap();
        stream.read_exact(&mut [0]).unwrap();
        assert_eq!(peer.project(fg), None);
        drop(stream);
        assert!(child.wait().unwrap().success());
        assert_eq!(peer.project(fg), None);
    }

    #[test]
    fn removing_the_hook_directory_only_disables_project_lookup() {
        let tmp = tempfile::tempdir_in("/tmp").unwrap();
        let cwd = tmp.path().join("removed");
        fs::create_dir(&cwd).unwrap();
        let socket = tmp.path().join("test.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let mut child = Command::new("python3")
            .args(["-I", "-c", "import os,socket,sys; s=socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect(sys.argv[1]); s.recv(1)"])
            .arg(&socket)
            .current_dir(&cwd)
            .spawn().unwrap();
        let (stream, _) = listener.accept().unwrap();
        fs::remove_dir(&cwd).unwrap();
        let peer = Peer::from_stream(&stream).unwrap();
        let foreground = child.id() as i32;
        assert!(peer.belongs_to(foreground));
        assert_eq!(peer.project(foreground), None);
        drop(stream);
        assert!(child.wait().unwrap().success());
    }
}
