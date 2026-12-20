//! Run the unmodified Codex TUI against its own local app server.
//! A private relay copies selected events to the tab and routes answers
//! to pending requests. The user can still answer in Codex itself.

mod protocol;
mod requests;
mod router;
mod transport;
pub use protocol::{CommandAccess, Event, Report};
use std::env;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::{
    fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    process::CommandExt,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

static BIN: OnceLock<PathBuf> = OnceLock::new();

pub(crate) const VERIFIED_VERSIONS: &[&str] = &["0.176.0", "0.177.3", "0.178.0", "0.179.0"];

/// Only prepend a launcher to shells started by this running Ridge.
pub fn launcher_dir() -> Option<tempfile::TempDir> {
    if disabled() {
        return None;
    }
    let found = program().is_some()
        || env::home_dir().is_some_and(|h| h.join(".local/bin/codex").is_file())
        || Path::new("/opt/homebrew/bin/codex").is_file()
        || Path::new("/usr/local/bin/codex").is_file();
    if !found {
        return None;
    }
    let Some(dir) = env::home_dir().and_then(|home| launcher_files(&home)) else {
        log::warn!("Codex launcher unavailable. Use ridge codex in the tab.");
        return None;
    };
    BIN.set(dir.path().to_owned()).ok()?;
    Some(dir)
}

// Both the PATH entry and the zsh startup file are executable material.
// A private mode in a shared temporary location does not isolate them
// from a sandboxed process running under the same user.
fn launcher_files(home: &Path) -> Option<tempfile::TempDir> {
    let base = super::storage::support_dir(home).ok()?;
    if base.to_str()?.contains(':') {
        return None;
    }
    let dir = tempfile::Builder::new()
        .prefix("ridge-tools-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(base)
        .ok()?;
    symlink(crate::procinfo::ridge_path()?, dir.path().join("codex")).ok()?;
    fs::File::create_new(dir.path().join(".zshenv"))
        .ok()?
        .write_all(ZSH_START.as_bytes())
        .ok()?;
    Some(dir)
}

/// Check the same directory for both PATH and ZDOTDIR before each spawn.
/// Reject extra PATH entries and compiled zsh files as well as replaced files.
fn launcher_path(dir: &Path) -> Option<&str> {
    let meta = dir.symlink_metadata().ok()?;
    if !meta.is_dir()
        || meta.mode() & 0o777 != 0o700
        || dir.canonicalize().ok()? != dir
        || fs::read_link(dir.join("codex")).ok()? != crate::procinfo::ridge_path()?
        || fs::read_dir(dir).ok()?.take(3).count() != 2
    {
        return None;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(".zshenv"))
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(ZSH_START.len() as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes == ZSH_START.as_bytes()).then_some(dir.to_str()?)
}

// Only the first interactive zsh started by Ridge reads this temporary
// file. Restore the user's startup directory before reading any of their
// files. At the first prompt, path_helper and .zshrc have both run.
const ZSH_START: &str = r#"
typeset -g _ridge_tools_dir="$ZDOTDIR"
if (( ${+RIDGE_USER_ZDOTDIR} )); then
    export ZDOTDIR="$RIDGE_USER_ZDOTDIR"
    unset RIDGE_USER_ZDOTDIR
else
    unset ZDOTDIR
fi
function _ridge_restore_launcher() {
    emulate -L zsh
    precmd_functions=(${precmd_functions:#_ridge_restore_launcher})
    if [[ -x "$_ridge_tools_dir/codex" && "$_ridge_tools_dir/codex" -ef "$RIDGE_BIN" && ${RIDGE_CODEX-} != 0 ]]; then
        path=("$_ridge_tools_dir" "${(@)path:#$_ridge_tools_dir}")
    else
        path=("${(@)path:#$_ridge_tools_dir}")
        if [[ ${RIDGE_CODEX-} != 0 ]]; then
            print -u2 'Ridge skipped a changed Codex launcher. Use ridge codex.'
        fi
    fi
    unset _ridge_tools_dir
    unfunction _ridge_restore_launcher
}
precmd_functions+=(_ridge_restore_launcher)
if [[ -r "${ZDOTDIR-$HOME}/.zshenv" ]]; then
    source "${ZDOTDIR-$HOME}/.zshenv"
fi
"#;

// Bash runs this hook only if the user has no existing prompt command.
// A hook installed by their startup files takes precedence. No user path
// is interpolated into shell source.
const BASH_PROMPT: &str = r#"if [[ -n ${RIDGE_LAUNCH_DIR-} ]]; then
    if [[ ${RIDGE_CODEX-} != 0 && -x "$RIDGE_LAUNCH_DIR/codex" && "$RIDGE_LAUNCH_DIR/codex" -ef "$RIDGE_BIN" ]]; then
        case "$PATH" in
            "$RIDGE_LAUNCH_DIR":*) ;;
            *) export PATH="$RIDGE_LAUNCH_DIR:$PATH" ;;
        esac
    else
        # A startup file may have moved the inherited entry into the middle.
        while [[ ":$PATH:" == *":$RIDGE_LAUNCH_DIR:"* ]]; do
            PATH=":$PATH:"
            PATH=${PATH/":$RIDGE_LAUNCH_DIR:"/:}
            PATH=${PATH#:}
            PATH=${PATH%:}
        done
        if [[ ${RIDGE_CODEX-} != 0 ]]; then
            printf '%s\n' 'Ridge skipped a changed Codex launcher. Use ridge codex.' >&2
        fi
    fi
    unset RIDGE_LAUNCH_DIR
fi"#;

pub fn configure_shell(
    program: Option<&str>,
    vars: &mut std::collections::HashMap<String, String>,
) {
    let Some(dir) = BIN.get() else { return };
    let Some(bin) = launcher_path(dir) else {
        log::warn!("Codex launcher changed. Use ridge codex in the tab.");
        return;
    };
    if let Some(path) = vars.get_mut("PATH") {
        let shell = program.and_then(|p| Path::new(p).file_name()?.to_str());
        *path = format!("{bin}:{path}");
        if shell == Some("bash") && env::var_os("PROMPT_COMMAND").is_none() {
            vars.insert("RIDGE_LAUNCH_DIR".into(), bin.into());
            vars.insert("PROMPT_COMMAND".into(), BASH_PROMPT.into());
        } else if shell == Some("zsh") {
            zsh_startup(vars, bin, env::var("ZDOTDIR").ok());
        }
    }
}

fn zsh_startup(
    vars: &mut std::collections::HashMap<String, String>,
    bin: &str,
    original: Option<String>,
) {
    if let Some(dir) = original {
        vars.insert("RIDGE_USER_ZDOTDIR".into(), dir);
    }
    vars.insert("ZDOTDIR".into(), bin.into());
}

fn program() -> Option<PathBuf> {
    let this = env::current_exe().ok()?.canonicalize().ok()?;
    let cwd = env::current_dir().ok()?;
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| cwd.join(dir).join("codex"))
        .find(|exe| {
            !exe.parent()
                .and_then(Path::file_name)
                .is_some_and(|name| name.to_string_lossy().starts_with("ridge-tools-"))
                && exe
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                && exe.canonicalize().is_ok_and(|p| p != this)
        })
}

fn disabled() -> bool {
    env::var_os("RIDGE_CODEX_ACTIVE").is_some() || env::var("RIDGE_CODEX").as_deref() == Ok("0")
}

/// Leave the user's own remote, noninteractive and administrative commands alone.
fn server_args(args: &[String]) -> Option<Vec<String>> {
    let mut positional = false;
    let mut server = Vec::new();
    let mut resuming = false;
    let mut permissions = false;
    let mut args = args.iter();
    while let Some(word) = args.next() {
        let flag = word.split('=').next()?;
        match flag {
            "--" => break,
            "--strict-config" => server.push(word.clone()),
            "-c" | "--config" | "--enable" | "--disable" => {
                server.push(word.clone());
                if !word.contains('=') {
                    let value = args.next().filter(|s| !s.starts_with('-'))?;
                    server.push(value.clone());
                }
            }
            "-m" | "--model" | "-C" | "--cd" | "-a" | "--ask-for-approval" | "-s" | "--sandbox"
            | "-i" | "--image" => {
                permissions |= matches!(flag, "-a" | "--ask-for-approval" | "-s" | "--sandbox");
                if !word.contains('=') {
                    args.next().filter(|s| !s.starts_with('-'))?;
                }
            }
            "--no-alt-screen" | "--no-daemon" | "--last" | "--all" => {}
            // Profiles, custom remotes, and options the remote TUI may
            // silently ignore belong to the original local CLI.
            _ if word.starts_with('-') => return None,
            _ if !positional
                && matches!(
                    flag,
                    "agents"
                        | "exec"
                        | "e"
                        | "review"
                        | "login"
                        | "logout"
                        | "mcp"
                        | "mcp-server"
                        | "plugin"
                        | "app-server"
                        | "remote-control"
                        | "app"
                        | "completion"
                        | "update"
                        | "doctor"
                        | "sandbox"
                        | "debug"
                        | "queue"
                        | "archive"
                        | "delete"
                        | "migrate-rollouts"
                        | "migrate-nfs-db"
                        | "unarchive"
                        | "exec-server"
                        | "features"
                        | "help"
                ) =>
            {
                return None;
            }
            _ => {
                resuming |= !positional && matches!(word.as_str(), "resume" | "fork");
                positional = true;
            }
        }
    }
    // The remote TUI refuses a permission override on resume. Keep
    // the caller's explicit policy by using the standalone CLI.
    (!(resuming && permissions)).then_some(server)
}

pub fn launch(args: &[String]) -> i32 {
    let Some(exe) = program() else {
        eprintln!("ridge: codex is not installed on PATH");
        return 127;
    };
    let socket = env::var_os("RIDGE_SOCKET").map(PathBuf::from);
    let pane = env::var("RIDGE_PANE")
        .ok()
        .filter(|s| s.parse::<u64>().is_ok());
    if !disabled()
        && io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && (socket.is_some() || pane.is_some())
    {
        let reason = match (socket, pane, server_args(args)) {
            (_, _, None) => {
                let err = Command::new(exe).args(args).exec();
                eprintln!("ridge: couldn't start codex: {err}");
                return 126;
            }
            (Some(path), Some(pane), Some(config)) => {
                if crate::hook_server::connect(&path).is_err() {
                    "Ridge socket unavailable".to_string()
                } else if let Err(reason) = transport::check_compatibility(&exe) {
                    reason
                } else {
                    match transport::run(&exe, args, &config, &path, &pane) {
                        Ok(status) => return status,
                        Err(err) => err.to_string(),
                    }
                }
            }
            _ => "missing Ridge pane or socket".to_string(),
        };
        eprintln!("ridge: starting standalone Codex ({reason}). Needs You integration is off.");
    }
    let err = Command::new(exe).args(args).exec();
    eprintln!("ridge: couldn't start codex: {err}");
    126
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_lives_in_private_home_storage_and_is_removed_on_drop() {
        let home = tempfile::tempdir().unwrap();
        let dir = launcher_files(home.path()).unwrap();
        let path = dir.path().to_owned();
        assert!(path.starts_with(home.path().canonicalize().unwrap()));
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(launcher_path(&path), path.to_str());
        drop(dir);
        assert!(!path.exists());
    }

    #[test]
    fn launcher_rejects_changes_before_a_new_pane_uses_it() {
        let home = tempfile::tempdir().unwrap();
        for name in [".zshenv", "codex", ".zshenv.zwc", "extra"] {
            let dir = launcher_files(home.path()).unwrap();
            let path = dir.path().join(name);
            if name == "codex" {
                std::fs::remove_file(&path).unwrap();
                symlink(home.path(), &path).unwrap();
            } else {
                std::fs::write(path, "changed").unwrap();
            }
            assert_eq!(launcher_path(dir.path()), None, "{name}");
        }
    }

    #[test]
    fn launcher_does_not_follow_redirected_storage() {
        let home = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        symlink(other.path(), home.path().join("Library")).unwrap();
        symlink(other.path(), home.path().join(".local")).unwrap();
        assert!(launcher_files(home.path()).is_none());
        assert_eq!(other.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn bash_drops_a_replaced_launcher_from_the_inherited_path() {
        if !Path::new("/bin/bash").exists() { return; }
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let dir = launcher_files(temp.path()).unwrap();
        let link = dir.path().join("codex");
        fs::remove_file(&link).unwrap();
        symlink("/bin/bash", link).unwrap();
        let path = dir.path().to_str().unwrap();
        let result = Command::new("/bin/bash")
            .env_clear().env("RIDGE_LAUNCH_DIR", path)
            .env("RIDGE_BIN", env::current_exe().unwrap())
            .env("PATH", format!("{path}:/usr/bin:{path}:/bin:{path}"))
            .args(["--noprofile", "--norc", "-c", &format!("{BASH_PROMPT}\nprintf '%s' \"$PATH\"")])
            .output().unwrap();
        assert!(result.status.success());
        assert_eq!(result.stdout, b"/usr/bin:/bin");
        assert!(String::from_utf8_lossy(&result.stderr).contains("skipped"));
    }

    #[test]
    fn interactive_bash_restores_the_launcher_after_a_path_edit() {
        use std::process::Stdio;
        if !Path::new("/bin/bash").exists() { return; }
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let dir = launcher_files(temp.path()).unwrap();
        fs::write(temp.path().join(".bashrc"), "export PATH=/usr/bin:/bin\n").unwrap();
        let mut shell = Command::new("/bin/bash")
            .env_clear().env("HOME", temp.path())
            .env("RIDGE_LAUNCH_DIR", dir.path()).env("RIDGE_BIN", env::current_exe().unwrap())
            .env("PROMPT_COMMAND", BASH_PROMPT).env("PATH", "/bin:/usr/bin")
            .args(["--noprofile","-i"]).stdin(Stdio::piped())
            .stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        shell.stdin.take().unwrap().write_all(b"type -P codex; exit\n").unwrap();
        let result = shell.wait_with_output().unwrap();
        assert_eq!(String::from_utf8(result.stdout).unwrap().trim(), dir.path().join("codex").to_str().unwrap());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn login_zsh_keeps_the_launcher_after_user_path_edits() {
        use std::io::Write;
        use std::process::Stdio;
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let home = temp.path();
        let local = home.join(".local/bin");
        std::fs::create_dir_all(&local).unwrap();
        let dir = launcher_files(home).unwrap();
        let launcher = dir.path();
        {
            let exe = local.join("codex");
            std::fs::write(&exe, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::fs::write(home.join(".zshenv"), "export FROM_ENV=read\n").unwrap();
        std::fs::write(
            home.join(".zshrc"),
            "export PATH=\"$HOME/.local/bin:$PATH\"\n",
        )
        .unwrap();
        let mut env = std::collections::HashMap::new();
        zsh_startup(&mut env, launcher_path(launcher).unwrap(), None);
        let mut shell = Command::new("/bin/zsh")
            .env_clear()
            .env("RIDGE_BIN", env::current_exe().unwrap())
            .env("HOME", home)
            .env("PATH", format!("{}:/bin:/usr/bin", launcher.display()))
            .envs(env)
            .args(["-il"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .current_dir(home)
            .spawn()
            .unwrap();
        shell
            .stdin
            .take()
            .unwrap()
            .write_all(
                b"print -r -- $FROM_ENV; print -r -- ${ZDOTDIR-unset}; whence -pa codex; exit\n",
            )
            .unwrap();
        let out = shell.wait_with_output().unwrap();
        let output = String::from_utf8(out.stdout).unwrap();
        assert!(
            output.starts_with(&format!(
                "read\nunset\n{}/codex\n{}/codex\n",
                launcher.display(),
                local.display()
            )),
            "{output:?}"
        );
    }
    #[test]
    fn only_supply_server_config_to_the_server_and_preserve_the_cli() {
        let opts =
            |args: &[&str]| server_args(&args.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        assert_eq!(
            opts(&[
                "-c",
                "model_context_window=12345",
                "--strict-config",
                "resume",
                "id",
                "--",
                "--disable"
            ]),
            Some(vec![
                "-c".into(),
                "model_context_window=12345".into(),
                "--strict-config".into()
            ])
        );
        assert_eq!(
            opts(&[
                "--enable=feature",
                "-C",
                "work",
                "-s",
                "read-only",
                "-m",
                "m",
                "prompt"
            ]),
            Some(vec!["--enable=feature".into()])
        );
        assert!(opts(&["resume", "abc", "--sandbox=read-only"]).is_none());
        assert!(opts(&["-a", "on-request", "resume", "abc"]).is_none());
        assert!(opts(&["-s", "read-only", "-a", "on-request", "local-test"]).is_some());
        for args in [
            &["-p", "custom"],
            &["--remote", "unix:///other"],
            &["exec", "test"],
            &["-h", "help"],
            &["--unknown", "thing"],
            &["--config", "--help"],
        ] {
            assert!(opts(args).is_none(), "{args:?}");
        }
    }
}
