//! Which shell a new pane runs, and the environment it gets.

use std::collections::HashMap;

/// Extra environment for every child process. Ridge identifies itself
/// honestly rather than pretending to be another terminal.
pub fn child_env(version: &str) -> HashMap<String, String> {
    HashMap::from([
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".to_string(), "truecolor".to_string()),
        ("TERM_PROGRAM".to_string(), "Ridge".to_string()),
        ("TERM_PROGRAM_VERSION".to_string(), version.to_string()),
    ])
}

#[cfg(target_os = "macos")]
const FALLBACK_SHELL: &str = "/bin/zsh";
#[cfg(not(target_os = "macos"))]
const FALLBACK_SHELL: &str = "/bin/bash";

/// The shell program and its arguments. `env_shell` is the user's `$SHELL`.
/// On macOS the shell starts as a login shell, as Terminal.app does, so
/// `~/.zprofile` (where Homebrew and friends set PATH) is read.
pub fn default_shell(env_shell: Option<&str>) -> (String, Vec<String>) {
    let program = match env_shell {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => FALLBACK_SHELL.to_string(),
    };
    let args = if cfg!(target_os = "macos") { vec!["-l".to_string()] } else { Vec::new() };
    (program, args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_env_identifies_as_ridge() {
        let env = child_env("0.1.0");
        assert_eq!(env["TERM"], "xterm-256color");
        assert_eq!(env["TERM_PROGRAM"], "Ridge");
        assert_eq!(env["TERM_PROGRAM_VERSION"], "0.1.0");
        assert_eq!(env["COLORTERM"], "truecolor");
    }

    #[test]
    fn uses_shell_env_var() {
        assert_eq!(default_shell(Some("/bin/fish")).0, "/bin/fish");
    }

    #[test]
    fn falls_back_when_shell_unset() {
        let (p, _) = default_shell(None);
        #[cfg(target_os = "macos")]
        assert_eq!(p, "/bin/zsh");
        #[cfg(target_os = "linux")]
        assert_eq!(p, "/bin/bash");
    }

    #[test]
    fn empty_shell_var_falls_back() {
        assert_eq!(default_shell(Some("")).0, default_shell(None).0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_shell_is_login_shell() {
        assert_eq!(default_shell(Some("/bin/zsh")).1, vec!["-l".to_string()]);
    }
}
