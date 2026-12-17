//! Human output and the versioned JSON form share one read-only request.
use crate::agent::{
    awareness::{Link, Problem, Query, Report, Role, State, VERSION},
    claude_addon, codex,
};
use std::{env, os::unix::fs::PermissionsExt, path::Path};

fn parse(args: &[&str]) -> Option<Query> {
    match args {
        ["whoami"] => Some(Query::Whoami),
        ["team", "status"] => Some(Query::TeamStatus),
        ["checkout", "status"] => Some(Query::CheckoutStatus),
        ["capabilities"] => Some(Query::Capabilities),
        ["doctor"] => Some(Query::Doctor),
        _ => None,
    }
}

pub(super) fn run(args: &[String]) -> i32 {
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    let json = words.contains(&"--json");
    let Some(query) = parse(words.strip_suffix(&["--json"]).unwrap_or(&words)) else {
        if json {
            println!(
                "{}",
                Report::Error {
                    error: Problem::InvalidRequest
                }
                .json()
            );
        } else {
            eprintln!("{}", crate::agent::command::USAGE);
        }
        return 2;
    };
    let response = match (env::var_os("RIDGE_SOCKET"), env::var("RIDGE_PANE")) {
        (Some(socket), Ok(pane)) => {
            crate::hook_server::awareness_request(Path::new(&socket), &pane, query)
        }
        _ => Err(Problem::OutsideRidge),
    };
    if query == Query::Doctor {
        return doctor(response, json);
    }
    let code = i32::from(response.is_err());
    let report = response.unwrap_or_else(|error| Report::Error { error });
    if json {
        println!("{}", report.json());
    } else {
        print_report(report);
    }
    code
}

fn description(role: Role, agent: Option<&str>, state: State) -> String {
    let role = match role {
        Role::Lead => "Lead",
        Role::Member => "Member",
        Role::Solo => "Solo",
    };
    let state = match state {
        State::Shell => "Shell",
        State::Working => "Working",
        State::NeedsInput => "Needs input",
        State::Idle => "Idle",
        State::Failed => "Failed",
    };
    let agent = agent
        .filter(|s| crate::agent::DEFAULT_AGENTS.contains(s))
        .unwrap_or("—");
    format!("{role:<6}  {agent:<12}  {state}")
}

fn print_report(report: Report) {
    match report {
        Report::Whoami {
            pane,
            role,
            agent,
            state,
        } => println!("Tab {pane}  {}", description(role, agent.as_deref(), state)),
        Report::TeamStatus { members } => {
            for m in members {
                println!(
                    "{:>2}  {}{}",
                    m.number,
                    description(m.role, m.agent.as_deref(), m.state),
                    if m.you { "  (you)" } else { "" }
                );
            }
        }
        Report::CheckoutStatus {
            in_checkout,
            other_agents,
        } => match (in_checkout, other_agents) {
            (false, _) => println!("No Git checkout detected."),
            (_, 0) => println!("No other Ridge agents in this checkout."),
            (_, 1) => println!("1 other Ridge agent in this checkout."),
            (_, n) => println!("{n} other Ridge agents in this checkout."),
        },
        Report::Capabilities { team_status } => {
            println!("Read-only API v{VERSION}  ·  whoami, checkout status, capabilities, doctor");
            if team_status {
                println!("Team status shared");
            } else {
                println!("Team status unavailable");
            }
        }
        Report::Error { error } => eprintln!("ridge: {}", error.message()),
        Report::Doctor { .. } => unreachable!(),
    }
}

// Inspect PATH without running, sourcing or printing anything from it.
fn codex_path() -> &'static str {
    if env::var("RIDGE_CODEX").as_deref() == Ok("0") {
        return "disabled";
    }
    let Some(path) = env::var_os("PATH") else {
        return "missing";
    };
    let this = env::current_exe().and_then(|path| path.canonicalize()).ok();
    let mut launcher = false;
    for dir in env::split_paths(&path) {
        let exe = dir.join("codex");
        if !exe
            .metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        {
            continue;
        }
        if this
            .as_ref()
            .is_some_and(|p| exe.canonicalize().as_ref().ok() == Some(p))
        {
            launcher = true;
        } else {
            return if launcher {
                "ridge_first"
            } else {
                "standalone_first"
            };
        }
    }
    "missing"
}

fn claude_setup() -> &'static str {
    let Some(home) = env::home_dir() else {
        return "unknown";
    };
    let settings = claude_addon::user_settings_path(&home);
    if claude_addon::installed_in_file(&settings) {
        "installed"
    } else if claude_addon::outdated_in_file(&settings) {
        "outdated"
    } else {
        "missing_or_unreadable"
    }
}

fn doctor(live: Result<Report, Problem>, json: bool) -> i32 {
    let (link, error) = match live {
        Ok(Report::Doctor { codex_session }) => (Some(codex_session), None),
        Err(error) => (None, Some(error)),
        _ => (None, Some(Problem::Unavailable)),
    };
    let path = codex_path();
    let addon = claude_setup();
    let version = env!("CARGO_PKG_VERSION");
    if json {
        println!(
            "{}",
            serde_json::json!({
                "version":VERSION, "operation":"doctor", "ridge_version":version,
                "connected":error.is_none(), "error":error, "claude_addon":addon,
                "codex_path":path, "codex_session":link, "verified_codex_versions":codex::VERIFIED_VERSIONS,
            })
        );
    } else {
        println!("Ridge {version}  ·  API v{VERSION}");
        println!(
            "Connection    {}",
            error.map_or("Connected", Problem::message)
        );
        println!(
            "Claude Code   {}",
            match addon {
                "installed" => "Add-on installed",
                "outdated" => "Update the add-on with ridge claude install",
                _ => "Check the add-on with ridge claude status",
            }
        );
        println!(
            "Codex PATH    {}",
            match path {
                "ridge_first" => "Ridge launcher first",
                "standalone_first" => "Standalone first. Use ridge codex to connect.",
                "disabled" => "Integration disabled by RIDGE_CODEX",
                _ => "Codex executable missing",
            }
        );
        println!(
            "Codex builds  Verified with {}",
            codex::VERIFIED_VERSIONS.join(", ")
        );
        if let Some(session) = link.filter(|s| *s != Link::Inactive) {
            println!("Codex tab     {session:?}");
        }
    }
    i32::from(error.is_some())
}
