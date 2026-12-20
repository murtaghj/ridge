//! Ridge's command-line side: the commands that do one thing and exit,
//! without opening a window.

use std::io::Read;

#[cfg(unix)]
mod awareness;

// Only exact GUI launch arguments can grant this. Never take it from
// a pane's environment, a tab request or a platform launch flag's value.
pub fn allow_shell_tabs_here(args: &[String]) -> bool {
    match args {
        [flag] => flag == "--allow-shell-tabs-here",
        [mode, flag] if matches!(mode.as_str(), "--private" | "--unlock") =>
            flag == "--allow-shell-tabs-here",
        _ => false,
    }
}

#[test]
fn a_shell_tab_grant_must_be_an_explicit_launch_option() {
    let flag = "--allow-shell-tabs-here".to_owned();
    assert!(allow_shell_tabs_here(std::slice::from_ref(&flag)));
    assert!(allow_shell_tabs_here(&["--private".into(), flag.clone()]));
    assert!(!allow_shell_tabs_here(&["-NSExample".into(), flag.clone()]));
    assert!(!allow_shell_tabs_here(&["tab".into(), "new".into(), flag]));
    assert!(!allow_shell_tabs_here(&[]));
}

/// Run `args` if they name a command: its exit code. `None` means start
/// the terminal as usual.
pub fn run(args: &[String]) -> Option<i32> {
    if allow_shell_tabs_here(args) { return None; }
    match args.first().map(String::as_str) {
        Some("show" | "progress" | "shell-integration" | "commands") => Some(crate::output::command(args)),
        Some("imgcat" | "image") => Some(crate::images::command(&args[1..])),
        Some("update") if args.len() == 2 && args[1] == "check" => Some(crate::updates::check_cli()),
        Some("update") => {
            eprintln!("usage: ridge update check");
            Some(2)
        },
        #[cfg(unix)]
        Some("codex") => Some(crate::agent::codex::launch(&args[1..])),
        #[cfg(unix)]
        Some("whoami" | "team" | "checkout" | "capabilities" | "doctor") => Some(awareness::run(args)),
        #[cfg(unix)]
        Some("decisions") => Some(decisions(&args[1..])),
        #[cfg(unix)]
        Some("storage") => Some(crate::agent::profile::configure(&args[1..])),
        Some("--private" | "--unlock") if args.len() == 1 => None,
        Some("hook") => {
            hook();
            // Whatever happened, the agent's hook succeeded.
            Some(0)
        },
        Some("statusline") => {
            statusline();
            Some(0)
        },
        Some("claude") => Some(claude(&args[1..])),
        Some("notify" | "status" | "ask" | "tab") => Some(tell(args)),
        Some("help" | "--help" | "-h") => {
            println!("{}", crate::agent::command::USAGE);
            Some(0)
        },
        Some("--version" | "-V") => {
            println!("ridge {}", env!("CARGO_PKG_VERSION"));
            Some(0)
        },
        // The system's own launch flags still start the terminal.
        Some(_) if only_system_flags(args) => None,
        // Anything else is a typo, and a typo shouldn't open a window.
        Some(other) => {
            eprintln!("ridge: unknown command '{other}'\n{}", crate::agent::command::USAGE);
            Some(2)
        },
        None => None,
    }
}

#[cfg(unix)]
fn decisions(args: &[String]) -> i32 {
    let term = match args {
        [] => "",
        [opt, text] if opt == "--query" && text.len() <= crate::agent::memory::MAX_QUERY => text.as_str(),
        _ => {
            eprintln!("usage: ridge decisions [--query <text>] (maximum 256 bytes)");
            return 2;
        }
    };
    let rows = std::env::var_os("RIDGE_SOCKET").and_then(|socket| {
        let pane = std::env::var("RIDGE_PANE").ok()?.parse::<u64>().ok()?;
        crate::hook_server::memory_request(std::path::Path::new(&socket), &pane.to_string(), Some(term))
    });
    println!("{}", rows.as_deref().unwrap_or("[]"));
    0
}

/// Whether `args` are only what macOS or a debugger adds when launching an
/// app: `-psn_…`, and `-NS…`/`-Apple…` flags with their values.
fn only_system_flags(args: &[String]) -> bool {
    let mut value_next = false;
    args.iter().all(|a| {
        if std::mem::take(&mut value_next) {
            return true;
        }
        if a.starts_with("-psn_") {
            return true;
        }
        let flag = a.starts_with("-NS") || a.starts_with("-Apple");
        value_next = flag;
        flag
    })
}

/// `ridge notify | status | ask`: tell the Ridge this tab belongs to. The
/// exit code says whether it was told (and, for `ask`, answered).
fn tell(args: &[String]) -> i32 {
    use crate::agent::command::{Message, folder_problem, message};
    let cwd = std::env::current_dir().unwrap_or_default();
    let sent = match message(args, &cwd) {
        Ok(sent) => sent,
        Err(usage) => {
            eprintln!("{usage}");
            return 2;
        },
    };
    if let Some(why) = folder_problem(&sent) {
        eprintln!("{why}");
        return 2;
    }
    #[cfg(unix)]
    {
        use crate::hook_server::{ANSWER_WAIT, ask_script, send};
        let (Some(socket), Some(pane)) = (std::env::var_os("RIDGE_SOCKET"), std::env::var("RIDGE_PANE").ok()) else {
            eprintln!("ridge: this only works inside a Ridge tab");
            return 1;
        };
        let socket = std::path::Path::new(&socket);
        match sent {
            Message::Tell(report) => match send(socket, &pane, &report) {
                Ok(()) => 0,
                Err(why) => {
                    eprintln!("{}", report_failure(&why));
                    1
                },
            },
            Message::Ask(report) => {
                let (code, out) = ask_outcome(ask_script(socket, &pane, &report, ANSWER_WAIT));
                if let Some(answer) = out {
                    println!("{answer}");
                }
                code
            },
        }
    }
    #[cfg(not(unix))]
    {
        let _ = sent;
        eprintln!("ridge: not on this system yet");
        1
    }
}

/// What `ridge ask` prints and exits with for what came back. Silence is
/// only for no answer; an answer that couldn't be delivered says so.
#[cfg(unix)]
fn ask_outcome(reply: std::io::Result<Option<String>>) -> (i32, Option<String>) {
    match reply {
        Ok(word) => match crate::agent::hooks::answers_from_word(&word.unwrap_or_default()).and_then(|answers| answers.into_iter().next()) {
            Some(answer) => (0, Some(answer)),
            None => (1, None),
        },
        Err(why) => {
            eprintln!("{}", report_failure(&why));
            (1, None)
        },
    }
}

/// Only script commands surface a rejection. Hooks defer to the provider.
#[cfg(unix)]
fn report_failure(why: &std::io::Error) -> String {
    use std::io::ErrorKind;
    if matches!(why.kind(), ErrorKind::InvalidData | ErrorKind::TimedOut | ErrorKind::PermissionDenied) {
        format!("ridge: {why}")
    } else {
        format!("ridge: couldn't reach Ridge: {why}")
    }
}

/// `ridge claude install | uninstall | status`: the Claude Code add-on.
fn claude(args: &[String]) -> i32 {
    use crate::agent::claude_addon::{backup_path, install_file, installed_in_file, uninstall_file};
    let Some(home) = std::env::home_dir() else {
        eprintln!("ridge: can't find your home folder");
        return 1;
    };
    let path = crate::agent::claude_addon::user_settings_path(&home);
    let result = match args.first().map(String::as_str) {
        #[cfg(unix)]
        Some("budget") => crate::agent::budget::command(&home, &args[1..]).map(|text| println!("{text}")),
        Some("install") => install_file(&path).and_then(|()| crate::agent::claude_addon::record_version(&home)).map(|()| {
            println!("Installed version {} of the Ridge add-on in {}.", crate::agent::claude_addon::VERSION, path.display());
            if backup_path(&path).exists() {
                println!("Your settings as they were: {}", backup_path(&path).display());
            }
            println!("It takes effect the next time you start Claude Code.");
        }),
        Some("uninstall") => uninstall_file(&path).map(|()| println!("Removed the Ridge add-on from {}.", path.display())),
        Some("status") => {
            let version = crate::agent::claude_addon::VERSION;
            let state = if installed_in_file(&path) {
                println!("The Ridge add-on is installed, version {version} ({}).", path.display());
                return 0;
            } else if crate::agent::claude_addon::outdated_in_file(&path) {
                "from an older Ridge (run `ridge claude install` to update it)"
            } else {
                "not installed"
            };
            println!("The Ridge add-on is {state} ({}).", path.display());
            Ok(())
        },
        _ => Err("usage: ridge claude install | uninstall | status | budget".to_string()),
    };
    match result {
        Ok(()) => 0,
        Err(why) => {
            eprintln!("ridge: {why}");
            1
        },
    }
}

/// `ridge statusline`: pass on what Claude Code tells its status line
/// (context, cost, plan limits). Prints nothing: the status line itself
/// is whatever the user already had.
fn statusline() {
    #[cfg(unix)]
    {
        let (Some(socket), Some(pane)) = (std::env::var_os("RIDGE_SOCKET"), std::env::var("RIDGE_PANE").ok()) else {
            return;
        };
        let mut json = String::new();
        if std::io::stdin().take(crate::hook_server::MAX_MESSAGE * 4).read_to_string(&mut json).is_err() {
            return;
        }
        let home = std::env::home_dir();
        let profile = home.as_deref().map(crate::agent::budget::profile);
        if let Some(small) = crate::agent::usage::compact_statusline_for(&json, profile) {
            // This short-lived helper owns the file lock, never the UI thread.
            if let Some(home) = home
                && let Err(err) = crate::agent::budget::record(&home, &small) {
                    log::warn!("could not update Claude budget: {err}");
                }
            let _ = crate::hook_server::send(std::path::Path::new(&socket), &pane, &small);
        }
    }
}

/// `ridge hook`: pass the hook report on stdin to the Ridge this pane
/// belongs to. Outside Ridge, or with Ridge gone, it does nothing.
fn hook() {
    #[cfg(unix)]
    {
        use crate::agent::hooks::compact;
        use crate::hook_server::{MAX_MESSAGE, send};
        let (Some(socket), Some(pane)) = (std::env::var_os("RIDGE_SOCKET"), std::env::var("RIDGE_PANE").ok()) else {
            return;
        };
        let mut json = String::new();
        // A report is small, but Claude's last message rides along: read
        // generously, send only what matters.
        if std::io::stdin().take(MAX_MESSAGE * 64).read_to_string(&mut json).is_err() {
            return;
        }
        let Some(small) = compact(&json) else { return };
        let socket = std::path::Path::new(&socket);
        if !crate::agent::hooks::waits_for_answer(&json) {
            let _ = send(socket, &pane, &small);
            return;
        }
        // A permission request or a question waits: the answer may come
        // from Ridge's list. Printing nothing leaves it to Claude's own prompt.
        use crate::agent::hooks::{Answer, answers_from_word, answers_json, decision_json};
        let answer = match crate::hook_server::ask(socket, &pane, &small, crate::hook_server::ANSWER_WAIT) {
            Ok(answer) => answer,
            Err(why) if why.kind() == std::io::ErrorKind::InvalidData => {
                eprintln!("ridge: {why}");
                None
            },
            Err(_) => None,
        };
        let word = answer.as_deref().unwrap_or_default();
        let decision = match answers_from_word(word) {
            Some(answers) => answers_json(&json, &answers),
            None => Answer::from_word(word).and_then(|a| decision_json(&json, a)),
        };
        if let Some(decision) = decision {
            print!("{decision}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn ask_exits_1_and_says_why_when_the_answer_could_not_be_delivered() {
        let long = "q".repeat(300);
        let word = crate::agent::hooks::answers_word(std::slice::from_ref(&long));
        assert_eq!(ask_outcome(Ok(Some(word))), (0, Some(long)));
        assert_eq!(ask_outcome(Ok(None)), (1, None));
        let too_long = std::io::Error::new(std::io::ErrorKind::InvalidData, crate::hook_server::TOO_LONG);
        assert_eq!(ask_outcome(Err(too_long)), (1, None));
        // A refused or missing socket exits 1 too (and says so on stderr).
        let refused = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        assert_eq!(ask_outcome(Err(refused)), (1, None));
        let too_long = std::io::Error::new(std::io::ErrorKind::InvalidData, crate::hook_server::TOO_LONG);
        assert_eq!(report_failure(&too_long), "ridge: the answer was too long to deliver");
        let refused = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        assert!(report_failure(&refused).starts_with("ridge: couldn't reach Ridge: "));
    }

    #[test]
    fn an_unknown_command_is_refused_and_no_arguments_start_the_terminal() {
        assert_eq!(run(&[]), None);
        assert_eq!(run(&["stauts".to_string()]), Some(2));
        assert_eq!(run(&["update".to_string()]), Some(2));
        assert_eq!(run(&["update".to_string(), "install".to_string()]), Some(2));
        assert_eq!(run(&["--bogus".to_string()]), Some(2));
        assert_eq!(run(&["help".to_string()]), Some(0));
    }

    #[test]
    fn the_systems_launch_flags_still_start_the_terminal() {
        let go = |args: &[&str]| run(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        assert_eq!(go(&["-psn_0_1234"]), None);
        assert_eq!(go(&["-NSDocumentRevisionsDebugMode", "YES"]), None);
        assert_eq!(go(&["-ApplePersistenceIgnoreState", "YES", "-psn_0_1"]), None);
        assert_eq!(go(&["-NSDocumentRevisionsDebugMode", "YES", "stauts"]), Some(2));
        assert_eq!(go(&["-bogus"]), Some(2));
        assert_eq!(go(&["--version"]), Some(0));
        assert_eq!(go(&["-V"]), Some(0));
        assert_eq!(go(&["--help"]), Some(0));
        assert_eq!(go(&["-h"]), Some(0));
    }

    #[test]
    fn a_missing_folder_exits_2_before_anything_is_sent() {
        // Not in a Ridge tab, so a send would end in exit 1; a refusal is 2.
        let args: Vec<String> = ["tab", "new", "--dir", "/definitely/not/here", "--", "pwd"].map(String::from).into();
        assert_eq!(tell(&args), 2);
    }
}
