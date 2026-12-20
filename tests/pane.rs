use std::path::Path;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use ridge::events::{EventProxy, PaneEvent, UserEvent};
use ridge::pane::{GridSize, Pane};

fn size(cols: u16, rows: u16) -> GridSize {
    GridSize { cols, rows, cell_w: 8, cell_h: 16 }
}

fn sh(script: &str) -> Option<(String, Vec<String>)> {
    Some(("/bin/sh".into(), vec!["-c".into(), script.into()]))
}

fn screen_text(pane: &Pane) -> String {
    let term = pane.term().lock();
    term.renderable_content().display_iter.map(|c| c.c).collect()
}

fn wait_for_text(pane: &Pane, needle: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if screen_text(pane).contains(needle) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

fn recv_until(rx: &Receiver<UserEvent>, timeout: Duration, pred: impl Fn(&UserEvent) -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(e) if pred(&e) => return true,
            Ok(_) => continue,
            Err(_) => return false,
        }
    }
}

#[test]
fn shell_output_reaches_grid() {
    let (proxy, _rx) = EventProxy::channel();
    let pane = Pane::spawn(size(80, 24), proxy, sh("printf hello; sleep 1"), None).unwrap();
    assert!(wait_for_text(&pane, "hello"), "screen was: {:?}", screen_text(&pane));
}

#[test]
fn interactive_shell_hooks_record_a_complete_command() {
    for shell in ["bash", "zsh"] {
        let path = format!("/bin/{shell}");
        if !Path::new(&path).is_file() { continue; }
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let hooks = std::process::Command::new(env!("CARGO_BIN_EXE_ridge"))
            .args(["shell-integration", shell]).output().unwrap();
        assert!(hooks.status.success());
        std::fs::write(home.path().join("hooks"), hooks.stdout).unwrap();
        let (proxy, rx) = EventProxy::channel();
        let mut args = vec![format!("HOME={}", home.path().display()), "RIDGE_PANE=1".into(), path];
        args.extend(if shell=="bash" { vec!["--noprofile", "--norc", "-i"] } else { vec!["-f", "-i"] }.into_iter().map(String::from));
        let pane = Pane::spawn(size(100, 32), proxy, Some(("/usr/bin/env".into(), args)), Some(home.path())).unwrap();
        pane.write(&b"source ./hooks\r"[..]);
        assert!(recv_until(&rx, Duration::from_secs(5), |e| matches!(e, UserEvent::Pane { event: PaneEvent::Progress(None), .. })), "{shell} prompt");
        pane.write(&b"printf 'test-output\\n'\r"[..]);
        assert!(recv_until(&rx, Duration::from_secs(5), |e| matches!(e, UserEvent::Pane { event: PaneEvent::CommandBlock(_), .. })), "{shell} command");
    }
}

#[test]
fn imgcat_file_and_stdin_leave_only_text_in_history() {
    let (proxy, _rx) = EventProxy::channel();
    let args = vec![
        "-c".into(),
        r#"echo before && "$1" imgcat --width 20 "$2" && echo middle &&
           "$1" image --width 20 - < "$2" && echo after; sleep 4"#.into(),
        "sh".into(), env!("CARGO_BIN_EXE_ridge").into(),
        concat!(env!("CARGO_MANIFEST_DIR"), "/docs/screenshots/needs-you.png").into(),
    ];
    let pane = Pane::spawn(size(80, 30), proxy, Some(("/bin/sh".into(), args)), None).unwrap();
    assert!(wait_for_text(&pane, "after"), "screen was: {:?}", screen_text(&pane));
    let dump = pane.text_dump(30).unwrap();
    assert_eq!(dump.split_whitespace().collect::<Vec<_>>(), ["before", "middle", "after"]);
    let term = pane.term().lock();
    let anchors = term.renderable_content().display_iter
        .filter_map(|c| c.cell.hyperlink())
        .filter(|link| link.uri().starts_with("ridge-preview:") && link.uri().ends_with("/0"))
        .count();
    assert_eq!(anchors, 2);
}

#[test]
fn child_sees_ridge_env() {
    let (proxy, _rx) = EventProxy::channel();
    let pane = Pane::spawn(size(80, 24), proxy, sh("printf \"<$TERM_PROGRAM>\"; sleep 1"), None).unwrap();
    assert!(wait_for_text(&pane, "<Ridge>"), "screen was: {:?}", screen_text(&pane));
}

#[test]
fn child_exit_is_reported() {
    let (proxy, rx) = EventProxy::channel();
    let _pane = Pane::spawn(size(80, 24), proxy, sh("exit 0"), None).unwrap();
    assert!(recv_until(&rx, Duration::from_secs(2), |e| matches!(e, UserEvent::Pane { event: PaneEvent::ChildExit, .. })));
}

#[test]
fn pane_resize_updates_term_and_pty() {
    let (proxy, _rx) = EventProxy::channel();
    let mut pane = Pane::spawn(size(80, 24), proxy, sh("sleep 0.3; stty size; sleep 1"), None).unwrap();
    pane.resize(size(100, 30));
    assert_eq!(pane.term().lock().columns(), 100);
    assert_eq!(pane.term().lock().screen_lines(), 30);
    assert!(wait_for_text(&pane, "30 100"), "screen was: {:?}", screen_text(&pane));
}

#[test]
fn input_reaches_child() {
    let (proxy, _rx) = EventProxy::channel();
    let pane = Pane::spawn(size(80, 24), proxy, sh("read x; printf \"got:$x\"; sleep 1"), None).unwrap();
    pane.write(&b"abc\r"[..]);
    assert!(wait_for_text(&pane, "got:abc"), "screen was: {:?}", screen_text(&pane));
}

#[test]
fn wakeup_is_sent_when_output_arrives() {
    let (proxy, rx) = EventProxy::channel();
    let _pane = Pane::spawn(size(80, 24), proxy, sh("printf x; sleep 1"), None).unwrap();
    assert!(recv_until(&rx, Duration::from_secs(2), |e| matches!(e, UserEvent::Pane { event: PaneEvent::Wakeup, .. })));
}

mod selection {
    use super::*;
    use alacritty_terminal::index::{Column, Line, Point, Side};
    use alacritty_terminal::selection::SelectionType;

    #[test]
    fn drag_selection_copies_text() {
        let (proxy, _rx) = EventProxy::channel();
        let pane = Pane::spawn(size(80, 24), proxy, sh("printf 'hello world'; sleep 1"), None).unwrap();
        assert!(wait_for_text(&pane, "hello world"));
        pane.start_selection(SelectionType::Simple, Point::new(Line(0), Column(0)), Side::Left);
        pane.update_selection(Point::new(Line(0), Column(4)), Side::Right);
        assert_eq!(pane.selection_text().as_deref(), Some("hello"));
    }

    #[test]
    fn double_click_selects_a_word() {
        let (proxy, _rx) = EventProxy::channel();
        let pane = Pane::spawn(size(80, 24), proxy, sh("printf 'hello world'; sleep 1"), None).unwrap();
        assert!(wait_for_text(&pane, "hello world"));
        pane.start_selection(SelectionType::Semantic, Point::new(Line(0), Column(8)), Side::Left);
        assert_eq!(pane.selection_text().as_deref(), Some("world"));
    }

    #[test]
    fn clear_selection_removes_it() {
        let (proxy, _rx) = EventProxy::channel();
        let pane = Pane::spawn(size(80, 24), proxy, sh("printf 'hello'; sleep 1"), None).unwrap();
        assert!(wait_for_text(&pane, "hello"));
        pane.start_selection(SelectionType::Lines, Point::new(Line(0), Column(0)), Side::Left);
        assert!(pane.selection_text().is_some());
        pane.clear_selection();
        assert_eq!(pane.selection_text(), None);
    }
}

#[test]
fn colour_query_reaches_the_app() {
    let (proxy, rx) = EventProxy::channel();
    let _pane = Pane::spawn(size(80, 24), proxy, sh("printf '\\033]11;?\\007'; sleep 1"), None).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(UserEvent::Pane { event: PaneEvent::ColorRequest(index, format), .. }) = rx.recv_timeout(Duration::from_millis(100)) {
            assert_eq!(index, 257);
            let reply = format(alacritty_terminal::vte::ansi::Rgb { r: 0x1a, g: 0x1b, b: 0x1f });
            assert!(reply.starts_with("\x1b]11;rgb:1a1a/1b1b/1f1f"), "{reply:?}");
            return;
        }
    }
    panic!("no colour request arrived");
}

#[test]
fn events_carry_the_pane_id() {
    let (proxy, rx) = EventProxy::channel();
    let pane = Pane::spawn(size(80, 24), proxy, sh("printf hi; sleep 1"), None).unwrap();
    let id = pane.id();
    let ev = rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(matches!(ev, UserEvent::Pane { id: got, .. } if got == id));
}

#[test]
fn pane_ids_are_unique() {
    let (proxy, _rx) = EventProxy::channel();
    let a = Pane::spawn(size(80, 24), proxy.clone(), sh("sleep 1"), None).unwrap();
    let b = Pane::spawn(size(80, 24), proxy, sh("sleep 1"), None).unwrap();
    assert_ne!(a.id(), b.id());
}

#[test]
fn spawn_runs_in_the_given_folder() {
    let dir = std::env::temp_dir().canonicalize().unwrap();
    let (proxy, _rx) = EventProxy::channel();
    let pane = Pane::spawn(size(200, 24), proxy, sh("pwd -P; sleep 1"), Some(&dir)).unwrap();
    assert!(wait_for_text(&pane, dir.to_str().unwrap()));
}

#[test]
fn missing_folder_falls_back_to_home() {
    let home = std::env::home_dir().unwrap().canonicalize().unwrap();
    let (proxy, _rx) = EventProxy::channel();
    let pane = Pane::spawn(size(200, 24), proxy, sh("pwd -P; sleep 1"), Some(Path::new("/no/such/folder"))).unwrap();
    assert!(wait_for_text(&pane, home.to_str().unwrap()));
}

#[test]
fn foreground_is_the_shell_when_idle() {
    let (proxy, _rx) = EventProxy::channel();
    let pane = Pane::spawn(size(80, 24), proxy, sh("sleep 3"), None).unwrap();
    // sh -c "sleep 3" may exec sleep directly; either is right.
    std::thread::sleep(Duration::from_millis(300));
    let fg = pane.foreground().expect("foreground");
    assert!(fg.name == "sleep" || fg.name == "sh", "{}", fg.name);
}

fn interactive_sh() -> Option<(String, Vec<String>)> {
    Some(("/bin/sh".into(), vec!["-i".into()]))
}

#[test]
fn foreground_follows_a_child_program() {
    let (proxy, _rx) = EventProxy::channel();
    let shell = Pane::spawn(size(80, 24), proxy, interactive_sh(), None).unwrap();
    shell.write(b"sleep 5\n".as_slice());
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && shell.foreground().map(|f| f.name) != Some("sleep".into()) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(shell.foreground().unwrap().name, "sleep");
    assert!(!shell.runs_only_shell());
}

#[test]
fn foreground_cwd_follows_cd() {
    let dir = std::env::temp_dir().canonicalize().unwrap();
    let (proxy, _rx) = EventProxy::channel();
    let shell = Pane::spawn(size(80, 24), proxy, interactive_sh(), None).unwrap();
    shell.write(format!("cd {}\n", dir.display()).into_bytes());
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && shell.foreground().and_then(|f| f.cwd) != Some(dir.clone()) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(shell.foreground().unwrap().cwd, Some(dir));
    assert!(shell.runs_only_shell());
}

#[test]
fn foreground_args_name_a_renamed_agent() {
    // `exec -a claude` sets argv[0] the way Claude Code's version-named
    // binary looks: the kernel name says `sleep`, the command line `claude`.
    let (proxy, _rx) = EventProxy::channel();
    let shell = Pane::spawn(size(80, 24), proxy, Some(("/bin/bash".into(), vec!["-i".into()])), None).unwrap();
    shell.write(b"exec -a claude sleep 5\n".as_slice());
    let deadline = Instant::now() + Duration::from_secs(3);
    let claude = || shell.foreground().and_then(|f| f.args.first().cloned()) == Some("claude".into());
    while Instant::now() < deadline && !claude() {
        std::thread::sleep(Duration::from_millis(50));
    }
    let fg = shell.foreground().unwrap();
    assert_eq!(fg.args, vec!["claude", "5"]);
    assert_eq!(ridge::agent::detect::agent_name(&fg.args, ridge::agent::DEFAULT_AGENTS).as_deref(), Some("claude"));
}

#[test]
fn osc9_from_child_arrives_as_notify() {
    let (proxy, rx) = EventProxy::channel();
    let _pane = Pane::spawn(size(80, 24), proxy, sh(r"printf '\033]9;Needs approval\007'; sleep 1"), None).unwrap();
    let got = recv_until(&rx, Duration::from_secs(5), |e| {
        matches!(e, UserEvent::Pane { event: PaneEvent::Notify(t), .. } if t == "Needs approval")
    });
    assert!(got, "no Notify event");
}

#[test]
fn output_bytes_counts_what_was_read() {
    let (proxy, rx) = EventProxy::channel();
    let pane = Pane::spawn(size(80, 24), proxy, sh("printf hello; sleep 1"), None).unwrap();
    assert!(recv_until(&rx, Duration::from_secs(5), |e| matches!(e, UserEvent::Pane { event: PaneEvent::Wakeup, .. })));
    assert!(wait_for_text(&pane, "hello"));
    assert!(pane.output_bytes() >= 5, "counted {}", pane.output_bytes());
}

#[test]
fn moving_to_a_differently_sized_window_counts_as_a_resize() {
    use ridge::agent::status::{SUBSTANTIAL_OUTPUT, Status};
    let (proxy, _rx) = EventProxy::channel();
    let mut pane = Pane::spawn(size(80, 24), proxy, sh("sleep 2"), None).unwrap();
    let now = Instant::now();
    // It has waited a while; then its tab lands in a bigger window.
    pane.status_mut().on_notify(now - Duration::from_secs(30), "Allow?".into());
    pane.resize(size(120, 40));
    // The program repaints everything for the new size.
    pane.status_mut().on_output(Instant::now() + Duration::from_millis(100), SUBSTANTIAL_OUTPUT * 8);
    assert_eq!(pane.status().status(Instant::now()), Status::Waiting);
}

#[test]
fn a_panes_text_can_be_dumped_and_shown_in_another() {
    let (proxy, _rx) = EventProxy::channel();
    let old = Pane::spawn(size(80, 24), proxy.clone(), sh("printf 'one\\ntwo words\\n'; sleep 2"), None).unwrap();
    assert!(wait_for_text(&old, "two words"));
    let text = old.text_dump(100).expect("not in a full-screen program");
    assert_eq!(text.trim_end(), "one\ntwo words");

    // The new pane shows it before anything its own shell prints.
    let new = Pane::spawn(size(80, 24), proxy, sh("sleep 0.3; printf 'fresh\\n'; sleep 2"), None).unwrap();
    new.show_restored(&text);
    assert!(wait_for_text(&new, "fresh"));
    let screen = new.text_dump(100).unwrap();
    let (one, fresh) = (screen.find("one").unwrap(), screen.find("fresh").unwrap());
    assert!(one < screen.find("two words").unwrap() && screen.find("two words").unwrap() < fresh, "{screen:?}");
}

#[test]
fn only_the_last_lines_are_dumped() {
    let (proxy, _rx) = EventProxy::channel();
    let pane = Pane::spawn(size(80, 24), proxy, sh("for i in $(seq 1 200); do echo line$i; done; sleep 2"), None).unwrap();
    assert!(wait_for_text(&pane, "line200"));
    let text = pane.text_dump(50).unwrap();
    assert!(text.contains("line200") && text.contains("line160") && !text.contains("line100\n"), "{}", text.len());
}

#[test]
fn a_full_screen_program_is_not_dumped() {
    let (proxy, _rx) = EventProxy::channel();
    // Enter the alternate screen, as vim and less do.
    let pane = Pane::spawn(size(80, 24), proxy, sh("printf '\\033[?1049hEDITOR'; sleep 2"), None).unwrap();
    assert!(wait_for_text(&pane, "EDITOR"));
    assert_eq!(pane.text_dump(100), None);
}

#[cfg(unix)]
#[test]
fn program_status_probe_gets_a_fixed_reply_before_device_attributes() {
    let (proxy, rx) = EventProxy::channel();
    let _pane = Pane::spawn(size(80, 24), proxy, sh(r"printf '\033]7501;?\007\033[c'; sleep 1"), None).unwrap();
    let next = || loop {
        if let UserEvent::Pane { event: PaneEvent::PtyWrite(s), .. } = rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            break s;
        }
    };
    assert_eq!(next(), "\x1b]7501;?\x1b\\");
    assert!(next().starts_with("\x1b[?"));
}
