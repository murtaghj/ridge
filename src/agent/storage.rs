//! Storage shared by the launcher, shell startup script and hook socket.
//! All three must stay outside the temporary roots used by agent tools.
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

pub(super) fn check_directory(path: &Path, forbidden: u32) -> io::Result<()> {
    let meta = path.symlink_metadata()?;
    // SAFETY: geteuid has no arguments or preconditions.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & forbidden != 0 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "unsafe Ridge directory"));
    }
    Ok(())
}

pub(super) fn create_directory(path: &Path, forbidden: u32) -> io::Result<()> {
    if let Err(err) = fs::DirBuilder::new().mode(0o700).create(path)
        && err.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(err);
    }
    check_directory(path, forbidden)
}

pub fn support_dir(home: &Path) -> io::Result<PathBuf> {
    let mut base = home.canonicalize()?;
    check_directory(&base, 0o022)?;
    #[cfg(target_os = "macos")]
    let components = ["Library", "Application Support", "Ridge"];
    #[cfg(not(target_os = "macos"))]
    let components = [".local", "share", "ridge"];
    for component in components {
        base.push(component);
        create_directory(&base, 0o022)?;
    }
    Ok(base)
}

pub fn socket_dir(home: &Path) -> io::Result<PathBuf> {
    let mut dir = support_dir(home)?.join("run");
    // Leave room for the longest PID and terminating NUL in macOS sun_path.
    // Use the same directory for every instance, regardless of its PID.
    if dir.join("ridge-2147483647.sock").as_os_str().len() >= 104 {
        dir = home.canonicalize()?.join(".ridge-run");
    }
    create_directory(&dir, 0o077)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn socket_directory_is_private_and_rejects_redirects_and_shared_storage() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let dir = socket_dir(home.path()).unwrap();
        assert_eq!(dir, support_dir(home.path()).unwrap().join("run"));
        assert_eq!(dir.metadata().unwrap().mode() & 0o777, 0o700);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(socket_dir(home.path()).is_err());
        fs::remove_dir(&dir).unwrap();
        symlink(home.path(), &dir).unwrap();
        assert!(socket_dir(home.path()).is_err());
    }

    #[test]
    fn longer_home_paths_still_have_a_private_socket() {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let home = root.path().join("long-user-name-with-several-components");
        fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dir = socket_dir(&home).unwrap();
        assert!(dir.starts_with(home.canonicalize().unwrap()));
        let path = dir.join("ridge-2147483647.sock");
        std::os::unix::net::UnixListener::bind(path).unwrap();
    }
}
