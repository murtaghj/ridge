//! Naming a process from its command line. The kernel's process name can't
//! be trusted for this: Claude Code's native binary is named after its
//! version (`2.1.321`), and npm-installed agents run as `node`.

use std::path::Path;

/// Programs that run an agent's script: the agent is the script.
const INTERPRETERS: &[&str] = &["node", "bun", "deno", "python", "python3"];
const SCRIPT_EXTENSIONS: &[&str] = &["js", "mjs", "cjs", "ts", "py"];

/// The file name of `path` without its folder (or a script extension).
fn stem(path: &str) -> &str {
    let name = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path);
    match name.rsplit_once('.') {
        Some((base, ext)) if SCRIPT_EXTENSIONS.contains(&ext) => base,
        _ => name,
    }
}

/// The agent in `agents` that `args` runs, if any.
pub fn agent_name(args: &[String], agents: &[&str]) -> Option<String> {
    let (candidate, _) = invocation(args)?;
    agents.iter().find(|&&a| a == candidate).map(|a| a.to_string())
}

/// Program and arguments after stripping any interpreter and script path.
pub(super) fn invocation(args: &[String]) -> Option<(&str, &[String])> {
    let argv0 = args.first()?;
    let exe = stem(argv0.trim_start_matches('-'));
    // Versioned Pythons too (`python3.12`, as in Homebrew's shebangs).
    let versioned_python =
        exe.strip_prefix("python3.").is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()));
    if exe == "ridge" && args.get(1).is_some_and(|arg| arg == "codex") {
        Some(("codex", &args[2..]))
    } else if INTERPRETERS.contains(&exe) || versioned_python {
        let (i, script) = args.iter().enumerate().skip(1).find(|(_, a)| !a.starts_with('-'))?;
        Some((stem(script), &args[i + 1..]))
    } else {
        Some((exe, &args[1..]))
    }
}

/// The name to show for a process: its argv[0] without the folder, else the
/// kernel's `proc_name`. A login shell's leading `-` is dropped.
pub fn program_name(args: &[String], proc_name: &str) -> String {
    let name = match args.first() {
        Some(argv0) if !argv0.is_empty() => {
            Path::new(argv0).file_name().and_then(|n| n.to_str()).unwrap_or(argv0)
        },
        _ => proc_name,
    };
    name.trim_start_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::DEFAULT_AGENTS;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn version_named_claude_is_detected_from_argv0() {
        assert_eq!(agent_name(&a(&["claude", "--resume", "x"]), DEFAULT_AGENTS).as_deref(), Some("claude"));
        assert_eq!(program_name(&a(&["claude", "--resume"]), "2.1.321"), "claude");
    }

    #[test]
    fn full_path_argv0_is_detected() {
        assert_eq!(agent_name(&a(&["/Users/j/.local/bin/codex"]), DEFAULT_AGENTS).as_deref(), Some("codex"));
    }

    #[test]
    fn node_script_agent_is_detected() {
        assert_eq!(
            agent_name(&a(&["node", "/opt/homebrew/bin/codex", "--full-auto"]), DEFAULT_AGENTS).as_deref(),
            Some("codex")
        );
        assert_eq!(agent_name(&a(&["bun", "--smol", "/x/opencode.mjs"]), DEFAULT_AGENTS).as_deref(), Some("opencode"));
        assert_eq!(agent_name(&a(&["node", "/x/bin/gemini.js"]), DEFAULT_AGENTS).as_deref(), Some("gemini"));
    }

    #[test]
    fn plain_node_and_editors_are_not_agents() {
        assert_eq!(agent_name(&a(&["node", "server.mjs"]), DEFAULT_AGENTS), None);
        assert_eq!(agent_name(&a(&["vim", "claude.md"]), DEFAULT_AGENTS), None);
        assert_eq!(agent_name(&a(&[]), DEFAULT_AGENTS), None);
    }

    #[test]
    fn program_name_drops_login_dash_and_falls_back() {
        assert_eq!(program_name(&a(&["-zsh"]), "zsh"), "zsh");
        assert_eq!(program_name(&a(&[]), "htop"), "htop");
    }

    #[test]
    fn versioned_python_runs_its_script() {
        // Homebrew's shebang: #!/opt/homebrew/Cellar/aider/0.1/libexec/bin/python3.12
        let args: Vec<String> =
            ["/opt/homebrew/Cellar/aider/0.1/libexec/bin/python3.12", "/opt/homebrew/bin/aider"].map(String::from).to_vec();
        assert_eq!(agent_name(&args, &["aider"]), Some("aider".to_string()));
        let args: Vec<String> = ["python3.12", "manage.py"].map(String::from).to_vec();
        assert_eq!(agent_name(&args, &["aider"]), None);
    }
}
