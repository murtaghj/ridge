//! Read access belongs to a live foreground pane. RIDGE_PANE by itself
//! is a routing hint, never authority to query a different pane.
use super::memory::Project;
use std::{os::unix::net::UnixStream, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pid: i32,
    start: (u64, u64),
    cwd: PathBuf,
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
            cwd: crate::procinfo::process_cwd(pid)?,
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
        use std::os::unix::fs::MetadataExt;
        let expected = std::env::current_exe().and_then(std::fs::metadata);
        let actual = executable(self.pid).and_then(|path| path.metadata().ok());
        matches!((expected, actual), (Ok(a), Some(b))
            if (a.dev(), a.ino()) == (b.dev(), b.ino())
                && identity(self.pid).is_some_and(|(_, start)| start == self.start))
    }

    pub(crate) fn project(&self, foreground: i32) -> Option<Project> {
        if !self.belongs_to(foreground) || crate::procinfo::process_cwd(self.pid)? != self.cwd {
            return None;
        }
        let project = Project::at(&self.cwd)?;
        (Project::at(&crate::procinfo::process_cwd(foreground)?)? == project).then_some(project)
    }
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
    if n <= 0 { return None; }
    let path = std::ffi::CStr::from_bytes_until_nul(&buf).ok()?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(path.to_bytes())))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn executable(_: i32) -> Option<PathBuf> { None }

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
        let mut same = Peer { pid, start: identity(pid).unwrap().1, cwd: root.clone() };
        assert!(same.is_ridge());
        same.start.1 += 1;
        assert!(!same.is_ridge());
        let fg = child.id() as i32;
        assert_eq!(peer.project(fg), Some(Project::at(&root).unwrap()));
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
}
