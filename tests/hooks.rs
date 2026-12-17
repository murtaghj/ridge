//! The hook channel end to end: socket, `ridge hook`, pane environment.
#![cfg(unix)]

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use ridge::agent::hooks::HookSignal;
use ridge::events::{EventProxy, PaneEvent, UserEvent};
use ridge::hook_server::{HookServer, pane_env, send};
use ridge::pane::PaneId;

fn listen(proxy: EventProxy) -> (tempfile::TempDir, HookServer) {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let server = HookServer::start_headless(HookServer::path_in(dir.path()), proxy).unwrap();
    (dir, server)
}

fn next_hook(rx: &Receiver<UserEvent>) -> Option<(PaneId, HookSignal)> {
    loop {
        match rx.recv_timeout(Duration::from_secs(3)).ok()? {
            UserEvent::Pane { id, event: PaneEvent::Hook(signal, _) } => return Some((id, signal)),
            _ => continue,
        }
    }
}

const ASK: &str = r#"{"session_id":"s1","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"npm test"},"permission_suggestions":[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"npm test *"}],"behavior":"allow","destination":"localSettings"}]}"#;

type Ask = (PaneId, String, Option<ridge::agent::hooks::Lasting>, Option<String>, ridge::events::Reply);

fn next_ask(rx: &Receiver<UserEvent>) -> Option<Ask> {
    loop {
        match rx.recv_timeout(Duration::from_secs(3)).ok()? {
            UserEvent::Pane { id, event: PaneEvent::HookAsk { message, always, context, reply, .. } } => {
                return Some((id, message, always, context.id, reply));
            },
            _ => continue,
        }
    }
}

#[test]
fn a_question_waits_for_a_choice() {
    use ridge::hook_server::ask;
    let question = r#"{"session_id":"s1","hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Which one?","options":[{"label":"Red"},{"label":"Blue"}]}]}}"#;
    let small = ridge::agent::hooks::compact(question).unwrap();
    let (proxy, rx) = EventProxy::channel();
    let (_dir, server) = listen(proxy);
    let path = server.path().to_path_buf();
    let asking = std::thread::spawn(move || ask(&path, "5", &small, Duration::from_secs(5)).unwrap());
    let (pane, message, choices, reply) = loop {
        match rx.recv_timeout(Duration::from_secs(3)).expect("the question arrives") {
            UserEvent::Pane { id, event: PaneEvent::HookAsk { message, choices, reply, .. } } => break (id, message, choices, reply),
            _ => continue,
        }
    };
    assert_eq!((pane, message.as_str(), choices.len(), choices[0].options.as_slice()), (PaneId(5), "Which one?", 1, &["Red".to_string(), "Blue".to_string()][..]));
    let word = ridge::agent::hooks::answers_word(&["Blue".to_string()]);
    assert!(reply.send(&word));
    assert_eq!(asking.join().unwrap(), Some(word));
}

#[test]
fn a_permission_request_waits_for_its_answer() {
    use ridge::hook_server::ask;
    let (proxy, rx) = EventProxy::channel();
    let (_dir, server) = listen(proxy);
    let path = server.path().to_path_buf();
    let asking = std::thread::spawn(move || ask(&path, "5", ASK, Duration::from_secs(5)).unwrap());
    let (pane, message, always, session, reply) = next_ask(&rx).expect("the request arrives");
    assert_eq!((pane, message.as_str()), (PaneId(5), "Needs your permission to use Bash"));
    let always = always.expect("something lasting to grant");
    assert_eq!((always.label.as_str(), session.as_deref()), ("Bash(npm test *) · local project settings", Some("s1")));
    // The whole rule rides along, for a grant to match on.
    assert_eq!(always.rule.as_deref().unwrap(), r#"{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"npm test *"}],"behavior":"allow","destination":"localSettings"}"#);
    // However long the user takes (well past the channel's own timeouts).
    std::thread::sleep(Duration::from_millis(1200));
    assert!(!asking.is_finished(), "still waiting");
    assert!(reply.send("always"));
    assert_eq!(asking.join().unwrap().as_deref(), Some("always"));

    // No answer from Ridge: the hook stops waiting and says nothing.
    let path = server.path().to_path_buf();
    let asking = std::thread::spawn(move || ask(&path, "5", ASK, Duration::from_secs(5)).unwrap());
    drop(next_ask(&rx).expect("arrives"));
    assert_eq!(asking.join().unwrap(), None);
    // Nor does it wait for ever.
    let path = server.path().to_path_buf();
    let began = std::time::Instant::now();
    let asking = std::thread::spawn(move || ask(&path, "5", ASK, Duration::from_millis(200)).unwrap());
    let held = next_ask(&rx).expect("arrives");
    assert_eq!(asking.join().unwrap(), None);
    assert!(began.elapsed() < Duration::from_secs(2));
    drop(held);
    // An agent can fall back to its own prompt. A script needs the error.
    let path = server.path().to_path_buf();
    let asking = std::thread::spawn(move || ridge::hook_server::ask_script(&path, "5", ASK, Duration::from_millis(150)));
    let held = next_ask(&rx).expect("arrives");
    assert_eq!(asking.join().unwrap().unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    drop(held);
    // And the server still serves plain reports.
    send(server.path(), "42", STOP).unwrap();
    assert_eq!(next_hook(&rx), Some((PaneId(42), HookSignal::Summary(ridge::agent::inbox::Summary::capture("done")))));
}

#[test]
fn ridge_hook_prints_the_answer_for_claude() {
    let (proxy, rx) = EventProxy::channel();
    let (_dir, server) = listen(proxy);
    let run = || {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ridge"))
            .arg("hook")
            .envs(pane_env(server.path(), PaneId(3)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(ASK.as_bytes()).unwrap();
        child
    };
    let child = run();
    next_ask(&rx).expect("arrives").4.send("deny");
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let said: serde_json::Value = serde_json::from_slice(&out.stdout).expect("a decision");
    assert_eq!(said["hookSpecificOutput"]["decision"]["behavior"], "deny");
    // Unanswered: nothing printed, so Claude's own prompt decides.
    let child = run();
    drop(next_ask(&rx).expect("arrives"));
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success() && out.stdout.is_empty());
}

#[test]
fn a_hidden_command_never_uses_the_previous_preview_or_prints_an_allow() {
    use ridge::agent::status::{AnswerPolicy, PaneStatus};
    let (proxy, rx) = EventProxy::channel();
    let (_dir, server) = listen(proxy);
    for request in [
        ASK.replace("npm test\"", r#"echo first\necho second""#),
        ASK.replace("npm test\"", r#"npm test","dangerouslyDisableSandbox":true"#),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ridge"))
            .arg("hook")
            .envs(pane_env(server.path(), PaneId(3)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(request.as_bytes()).unwrap();
        let UserEvent::Pane { event: PaneEvent::HookAsk { message, detail, always, reply, .. }, .. } =
            rx.recv_timeout(Duration::from_secs(3)).unwrap() else { panic!("missing request") };
        assert!(detail.is_none() && always.is_none());
        let mut status = PaneStatus::default();
        status.set_tool("Bash: echo old".into());
        status.on_claude_permission(std::time::Instant::now(), message, detail, always);
        assert_eq!(status.answer_policy(), AnswerPolicy::ReviewInTab);
        assert!(!status.asking_for().unwrap().contains("old"));
        assert!(reply.send("allow"));
        assert!(child.wait_with_output().unwrap().stdout.is_empty());
    }
}

const STOP: &str = r#"{"hook_event_name":"Stop","last_assistant_message":"done"}"#;

#[test]
fn a_report_reaches_its_pane() {
    let (proxy, rx) = EventProxy::channel();
    let (_dir, server) = listen(proxy);
    send(server.path(), "42", STOP).unwrap();
    assert_eq!(next_hook(&rx), Some((PaneId(42), HookSignal::Summary(ridge::agent::inbox::Summary::capture("done")))));
    // Junk is dropped and the server keeps going.
    send(server.path(), "x", "junk").unwrap();
    send(server.path(), "7", r#"{"hook_event_name":"Notification","message":"Allow?"}"#).unwrap();
    assert_eq!(next_hook(&rx), Some((PaneId(7), HookSignal::Notice("Allow?".into()))));
}

#[test]
fn the_socket_is_private_and_removed_on_drop() {
    use std::os::unix::fs::PermissionsExt;
    let (proxy, _rx) = EventProxy::channel();
    let (_dir, server) = listen(proxy);
    let path = server.path().to_owned();
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    drop(server);
    assert!(!path.exists());
    assert!(send(&path, "1", STOP).is_err(), "nothing listening: an error, not a hang");
}

#[test]
fn ridge_hook_reports_from_stdin_and_env() {
    let (proxy, rx) = EventProxy::channel();
    let (_dir, server) = listen(proxy);
    let mut child = Command::new(env!("CARGO_BIN_EXE_ridge"))
        .arg("hook")
        .envs(pane_env(server.path(), PaneId(9)))
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(STOP.as_bytes()).unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(next_hook(&rx), Some((PaneId(9), HookSignal::Summary(ridge::agent::inbox::Summary::capture("done")))));
}

#[test]
fn ridge_hook_outside_ridge_does_nothing_and_succeeds() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ridge"))
        .arg("hook")
        .env_remove("RIDGE_SOCKET")
        .env_remove("RIDGE_PANE")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(STOP.as_bytes()).unwrap();
    assert!(child.wait().unwrap().success());
    // A dead socket doesn't fail the hook either.
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_ridge"))
        .arg("hook")
        .env("RIDGE_SOCKET", HookServer::path_in(dir.path()))
        .env("RIDGE_PANE", "1")
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn pane_env_names_socket_pane_and_binary() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let path = HookServer::path_in(dir.path());
    let env = pane_env(&path, PaneId(5));
    let get = |k: &str| env.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
    assert_eq!(get("RIDGE_PANE").as_deref(), Some("5"));
    assert_eq!(get("RIDGE_SOCKET"), Some(path.to_string_lossy().into_owned()));
    assert!(get("RIDGE_BIN").is_some_and(|b| std::path::Path::new(&b).is_absolute()));
}

fn ridge_claude(home: &std::path::Path, action: &str) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ridge")).args(["claude", action]).env("HOME", home).env_remove("CLAUDE_CONFIG_DIR").output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
}

#[test]
fn ridge_claude_installs_reports_and_uninstalls() {
    use ridge::agent::claude_addon::{installed_in_file, settings_path};
    let home = std::env::temp_dir().join(format!("ridge-cli-home-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = settings_path(&home);

    let (ok, text) = ridge_claude(&home, "status");
    assert!(ok && text.contains("not installed"), "{text}");
    let (ok, text) = ridge_claude(&home, "install");
    assert!(ok && text.contains("Installed"), "{text}");
    assert!(installed_in_file(&path));
    let (ok, text) = ridge_claude(&home, "status");
    assert!(ok && text.contains("installed") && !text.contains("not installed"), "{text}");
    let (ok, _) = ridge_claude(&home, "uninstall");
    assert!(ok && !installed_in_file(&path));

    // A broken file: refused, said so, exit code says failure.
    std::fs::write(&path, "{ nope").unwrap();
    let (ok, text) = ridge_claude(&home, "install");
    assert!(!ok && text.contains("valid JSON"), "{text}");
    // An unknown action explains itself.
    let (ok, text) = ridge_claude(&home, "frobnicate");
    assert!(!ok && text.contains("install"), "{text}");
}

#[test]
fn monthly_budget_is_personal_and_resumed_sessions_only_contribute_new_costs() {
    let (proxy, rx) = EventProxy::channel();
    let (_dir, server) = listen(proxy);
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ridge")).env_clear().env("HOME", home.path())
            .args(["claude", "budget"]).args(args).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
    };
    assert!(!run(&["-100"]).0);
    let (ok, summary) = run(&["10000", "--spent", "6200"]);
    assert!(ok && summary.contains("$6,200") && summary.contains("$10,000"), "{summary}");
    let report = |id: &str, cost: f64, profile: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ridge")).arg("statusline")
            .env_clear().env("HOME", home.path()).env("CLAUDE_CONFIG_DIR", profile)
            .envs(pane_env(server.path(), PaneId(4)))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let data = serde_json::json!({"session_id":id,"cost":{"total_cost_usd":cost}});
        cmd.stdin.take().unwrap().write_all(data.to_string().as_bytes()).unwrap();
        let out = cmd.wait_with_output().unwrap();
        assert!(out.status.success() && out.stdout.is_empty());
        let Ok(UserEvent::Pane { event: PaneEvent::HookUsage(usage, context), .. }) = rx.recv_timeout(Duration::from_secs(3)) else {
            panic!("missing status line report");
        };
        assert_eq!(context.id.as_deref(), Some(id));
        *usage
    };
    let first = report("first", 30.0, "");
    report("first", 40.0, "");
    report("second", 0.0, "");
    report("second", 5.5, "");
    report("first", 32.0, ""); // stale
    report("first", 40.0, ""); // duplicate
    let work = home.path().join("work");
    let setup = Command::new(env!("CARGO_BIN_EXE_ridge")).env_clear().env("HOME", home.path())
        .env("CLAUDE_CONFIG_DIR", &work).args(["claude", "budget", "500", "--spent", "100"]).output().unwrap();
    assert!(setup.status.success());
    let second = report("first", 40.0, work.to_str().unwrap());
    report("first", 53.0, work.to_str().unwrap());
    let mut snapshot = ridge::agent::budget::Snapshot::default();
    let current = |s: &mut ridge::agent::budget::Snapshot, tabs: &[ridge::agent::usage::Usage]| {
        s.get(home.path(), tabs).and_then(|b| b.used_usd)
    };
    assert_eq!(current(&mut snapshot, std::slice::from_ref(&first)), Some(6215.5));
    assert_eq!(current(&mut snapshot, std::slice::from_ref(&second)), Some(113.0));
    assert_eq!(current(&mut snapshot, &[first, second]), None);
    let text = run(&[]).1;
    assert!(text.contains("$6,215.50") && text.contains("$3,784.50 left"), "{text}");
    assert!(run(&["8000"]).1.contains("$1,784.50 left"));
    assert!(run(&["8000", "--spent", "7000"]).1.contains("$1,000 left"));
    assert!(run(&["off"]).0);
    assert!(!run(&[]).1.contains("$7,000"));
}

fn ridge(server: &HookServer, pane: u64, args: &[&str]) -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_ridge"))
        .args(args)
        .envs(pane_env(server.path(), PaneId(pane)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn ridge_notify_and_status_reach_the_tab_they_ran_in() {
    let (proxy, rx) = EventProxy::channel();
    let (_dir, server) = listen(proxy);
    assert!(ridge(&server, 4, &["notify", "Deploy finished"]).wait().unwrap().success());
    assert_eq!(next_hook(&rx), Some((PaneId(4), HookSignal::Notice("Deploy finished".into()))));
    assert!(ridge(&server, 4, &["status", "failed", "tests broke"]).wait().unwrap().success());
    assert_eq!(next_hook(&rx), Some((PaneId(4), HookSignal::Failed("tests broke".into()))));
    // A mistake says how, and fails.
    let out = ridge(&server, 4, &["status", "busy"]).wait_with_output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("ridge status working"));
    // Outside Ridge there is nobody to tell: it says so, and fails.
    let out = Command::new(env!("CARGO_BIN_EXE_ridge")).args(["notify", "hi"]).env_remove("RIDGE_SOCKET").env_remove("RIDGE_PANE").output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("inside a Ridge tab"));
}

#[test]
fn ridge_ask_prints_the_answer_picked_in_the_list() {
    let (proxy, rx) = EventProxy::channel();
    let (_dir, server) = listen(proxy);
    let asked = |rx: &Receiver<UserEvent>| loop {
        match rx.recv_timeout(Duration::from_secs(3)).expect("the question arrives") {
            UserEvent::Pane { id, event: PaneEvent::HookAsk { message, choices, keep, reply, .. } } => break (id, message, choices, keep, reply),
            _ => continue,
        }
    };
    let child = ridge(&server, 6, &["ask", "Ship it?", "Yes", "Not yet"]);
    let (pane, message, choices, keep, reply) = asked(&rx);
    assert_eq!((pane, message.as_str(), choices[0].options.len(), keep), (PaneId(6), "Ship it?", 2, true));
    assert!(reply.send(&ridge::agent::hooks::answers_word(&["Not yet".to_string()])));
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "Not yet\n");
    // No answer (the list never gave one): nothing printed, and it fails.
    let child = ridge(&server, 6, &["ask", "Ship it?", "Yes", "Not yet"]);
    drop(asked(&rx));
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
}

#[test]
fn ridge_ask_returns_the_full_selected_value_even_when_labels_share_a_long_prefix() {
    use ridge::agent::hooks::{Answer, answers_word};
    use ridge::agent::status::PaneStatus;
    let prefix = "é日本語😀 ".repeat(35);
    let first = format!("{prefix}staging");
    let second = format!("{prefix}production");
    let (proxy, rx) = EventProxy::channel();
    let (_dir, server) = listen(proxy);
    let child = ridge(&server, 6, &["ask", "Where?", &first, &second]);
    let mut status = PaneStatus::default();
    loop {
        if let UserEvent::Pane { event: PaneEvent::HookAsk { choices, reply, .. }, .. } =
            rx.recv_timeout(Duration::from_secs(3)).expect("the question arrives")
        {
            status.on_question(std::time::Instant::now(), choices);
            let picked = status.pick(Answer::Choice(1)).unwrap();
            assert!(reply.send(&answers_word(&picked)));
            break;
        }
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), format!("{second}\n"));
}

#[test]
fn an_oversized_question_is_refused_before_connecting() {
    use ridge::hook_server::{MAX_MESSAGE, ask};
    let json = "x".repeat(MAX_MESSAGE as usize - 1);
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let err = ask(&HookServer::path_in(dir.path()), "6", &json, Duration::from_secs(1)).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("request"));
}

#[test]
fn ridge_tab_new_asks_for_a_tab_beside_the_one_it_ran_in() {
    let (proxy, rx) = EventProxy::channel();
    let (_dir, server) = listen(proxy);
    assert!(ridge(&server, 9, &["tab", "new", "--dir", "/tmp", "--", "echo", "a b"]).wait().unwrap().success());
    let tab = loop {
        match rx.recv_timeout(Duration::from_secs(3)).expect("the request arrives") {
            UserEvent::Pane { id, event: PaneEvent::OpenTab(tab) } => break (id, tab),
            _ => continue,
        }
    };
    assert_eq!(tab.0, PaneId(9));
    assert_eq!((tab.1.cwd.to_str(), tab.1.command.as_deref()), (Some("/tmp"), Some("echo 'a b'")));
}

#[test]
fn ridge_tab_name_names_the_tab_it_ran_in() {
    let (proxy, rx) = EventProxy::channel();
    let (_dir, server) = listen(proxy);
    assert!(ridge(&server, 6, &["tab", "name", "API", "agent"]).wait().unwrap().success());
    assert!(ridge(&server, 6, &["tab", "name"]).wait().unwrap().success());
    let mut names = Vec::new();
    while names.len() < 2 {
        if let UserEvent::Pane { id, event: PaneEvent::Name(name) } = rx.recv_timeout(Duration::from_secs(3)).expect("the name arrives") {
            names.push((id, name));
        }
    }
    assert_eq!(names, [(PaneId(6), Some("API agent".to_string())), (PaneId(6), None)]);
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn rejected_scripts_report_failure_instead_of_claiming_delivery() {
    let (proxy, rx) = EventProxy::channel();
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    // Model an inherited socket pointing at a closed tab.
    let server = HookServer::start(HookServer::path_in(dir.path()), proxy).unwrap();
    for args in [
        &["notify", "finished"][..],
        &["status", "failed", "build failed"],
        &["tab", "name", "build"],
        &["tab", "new"],
        &["ask", "Continue?", "Yes", "No"],
    ] {
        let out = ridge(&server, 42, args).wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(out.stdout.is_empty());
        let why = String::from_utf8(out.stderr).unwrap();
        assert!(why.contains("foreground"), "{args:?} {why}");
    }
    assert!(rx.try_recv().is_err());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn the_live_server_authenticates_the_requested_pty_before_dispatch() {
    use ridge::pane::{GridSize, Pane};
    let (proxy, rx) = EventProxy::channel();
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let server = HookServer::start(HookServer::path_in(dir.path()), proxy.clone()).unwrap();
    let make = || {
        let grid = GridSize {
            cols: 80,
            rows: 24,
            cell_w: 8,
            cell_h: 16,
        };
        Pane::spawn(grid, proxy.clone(), Some(("/bin/sh".into(),vec!["-c".into(),
            r#"read target; RIDGE_SOCKET="$1" RIDGE_PANE="$target" "$2" status failed "from other pane"; read target; RIDGE_SOCKET="$1" RIDGE_PANE="$target" "$2" status failed "from this pane"; read finished"#.into(),
            "qa".into(),server.path().to_string_lossy().into_owned(),env!("CARGO_BIN_EXE_ridge").into()
        ])),Some(dir.path())).unwrap()
    };
    let a = make();
    let b = make();
    // Even the parent process, which knows the socket path, cannot report.
    let err = send(server.path(), &a.id().0.to_string(), STOP).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    a.write(format!("{}\n{}\n", b.id().0, a.id().0).into_bytes());
    let (pane, signal) = next_hook(&rx).expect("foreground report");
    assert_eq!(pane, a.id());
    assert!(
        matches!(signal,HookSignal::Failed(ref text) if text.contains("from this pane")),
        "{signal:?}"
    );
}
