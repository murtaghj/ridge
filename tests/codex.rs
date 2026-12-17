//! The Codex session belongs to the pane which started its local app server.
#![cfg(unix)]
use ridge::agent::DEFAULT_AGENTS;
use ridge::agent::detect::agent_name;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[cfg(target_os = "macos")]
#[test]
fn codex_startup_failures_restore_the_terminal_and_explain_the_fallback() {
    assert!(Command::new("python3")
        .args(["tests/codex_recovery.py", env!("CARGO_BIN_EXE_ridge")])
        .status().unwrap().success());
}

#[test]
fn the_ridge_codex_launcher_counts_as_codex_in_the_foreground() {
    let detect = |words: &[&str]| {
        agent_name(
            &words.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            DEFAULT_AGENTS,
        )
    };
    assert_eq!(
        detect(&[
            "/Applications/Ridge.app/Contents/MacOS/ridge",
            "codex",
            "resume",
            "abc"
        ])
        .as_deref(),
        Some("codex")
    );
    assert_eq!(detect(&["ridge", "status", "working"]), None);
}

#[test]
fn outside_ridge_and_for_cli_subcommands_run_the_real_program_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = tmp.path().join("codex");
    fs::write(&exe, "#!/bin/sh\nprintf '%s\\n' \"$@\"\nexit 17\n").unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
    for args in [
        vec!["exec", "two words"],
        vec!["--help"],
        vec!["login", "status"],
        vec!["app-server", "--help"],
        vec!["resume", "example"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_ridge"))
            .env_clear()
            .env("PATH", tmp.path())
            .arg("codex")
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(17),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            format!("{}\n", args.join("\n"))
        );
    }
}

#[test]
fn reports_bind_the_exact_thread_to_its_pane_and_clear_the_finished_turn() {
    use ridge::{
        events::{EventProxy, UserEvent},
        hook_server::{HookServer, send},
    };
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (proxy, rx) = EventProxy::channel();
    let server = HookServer::start_headless(HookServer::path_in(dir.path()), proxy).unwrap();
    send(
        server.path(),
        "7",
        r#"codex-v1 {"thread":"first","event":{"Started":{"cwd":"/tmp"}}}"#,
    )
    .unwrap();
    let UserEvent::Pane { id, .. } = rx
        .recv_timeout(std::time::Duration::from_millis(750))
        .expect("Codex event reached the app")
    else {
        panic!()
    };
    assert_eq!(id.0, 7);
}

#[test]
fn a_text_only_question_can_be_answered_through_the_needs_you_list() {
    use ridge::agent::{board::AgentRow, hooks::Question, status::PaneStatus};
    use ridge::chrome::needs_you::{dropdown_layout, list_items};
    use ridge::pane::PaneId;
    use std::time::Instant;
    let mut s = PaneStatus::default();
    let now = Instant::now();
    s.set_agent(Some("codex".into()));
    s.on_question(
        now,
        vec![Question {
            text: "Which branch?".into(),
            options: vec![],
            choices_only: false, multi: false,
        }],
    );
    let row = AgentRow::from_status(
        PaneId(2),
        winit::window::WindowId::dummy(),
        "codex".into(),
        &s,
        now,
    );
    let items = list_items(&[row]);
    let layout = dropdown_layout(winit::dpi::LogicalSize::new(1200.0, 800.0), 1000.0, &items);
    assert_eq!(
        layout.choices[1].len(),
        1,
        "a text field without preset choices"
    );
    assert_eq!(s.pick_text("試験").unwrap(), ["試験"]);
}

#[test]
#[ignore = "requires Python 3 and Codex with Unix socket support"]
fn actual_codex_terminal_and_needs_you_menu() {
    use ridge::agent::{
        answers::Response,
        board::AgentRow,
        codex::Event,
        grants::Grants,
        status::{PaneStatus, Status},
    };
    use ridge::chrome::needs_you::{ListHit, NeedsYouMenu, list_items};
    use ridge::{
        events::{EventProxy, PaneEvent, UserEvent},
        hook_server::HookServer,
        pane::PaneId,
    };
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (proxy, rx) = EventProxy::channel();
    let server = HookServer::start_headless(HookServer::path_in(&root), proxy).unwrap();
    let mut grants = Grants::default();
    let mut status = PaneStatus::default();
    let mut seen = Vec::new();
    for mode in ["question", "command", "file", "native", "resume", "reply", "status", "status_resume", "memory", "memory_resume", "memory_off"] {
        let mut cmd = Command::new("python3");
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", &root)
            .arg("-I")
            .arg("tests/codex_tui.py")
            .arg(&root)
            .arg(env!("CARGO_BIN_EXE_ridge"))
            .arg(server.path())
            .arg(mode);
        if mode == "resume" {
            cmd.arg(&seen[0]);
        } else if matches!(mode, "memory_resume" | "memory_off" | "status_resume") {
            cmd.arg(seen.last().unwrap());
        }
        let mut python = cmd.spawn().unwrap();
        let mut answered = false;
        let mut used = false;
        let mut stopped = false;
        let mut accepted = false;
        status.set_agent(Some("codex".into()));
        let mut ready = false;
        let mut opened = false;
        let deadline = Instant::now() + Duration::from_secs(25);
        while Instant::now() < deadline {
            let Ok(event) = rx.recv_timeout(Duration::from_millis(200)) else {
                if python.try_wait().unwrap().is_some() {
                    break;
                }
                continue;
            };
            if let UserEvent::Pane { id, event: PaneEvent::Awareness(_, query, reply) } = event {
                use ridge::agent::awareness::{Query, Report, Problem};
                assert_eq!(id, PaneId(9));
                assert!(opened && !answered);
                let report = match (mode, query) {
                    ("status", Query::CheckoutStatus) => Report::CheckoutStatus { in_checkout: true, other_agents: 1 },
                    ("status_resume", Query::TeamStatus) => Report::Error { error: Problem::TeamPrivate },
                    _ => panic!("unexpected API request"),
                };
                assert!(reply.send(&report.json()));
                answered = true;
                continue;
            }
            if let UserEvent::Pane { id, event: PaneEvent::Decisions(_, term, reply) } = event {
                assert_eq!(id, PaneId(9));
                assert!(matches!(mode, "memory" | "memory_resume" | "memory_off"));
                if term.is_none() {
                    assert!(reply.send("true"));
                    continue;
                }
                assert_eq!(term.as_deref(), Some("migrations"));
                assert!(!answered);
                let result = if mode == "memory_off" { "[]" } else { r#"[{"decision":"Use sqlx for migrations"}]"# };
                assert!(reply.send(result));
                answered = true;
                continue;
            }
            let UserEvent::Pane {
                id,
                event: PaneEvent::Codex(report, reply),
            } = event
            else {
                continue;
            };
            assert_eq!(id, PaneId(9));
            let now = Instant::now();
            let event = &report.event;
            let connected = matches!(event, Event::Ready);
            let start = matches!(event, Event::Started { .. });
            let end = matches!(event, Event::Ended);
            let stop = match mode {
                "command" => answered && matches!(event, Event::Idle),
                "resume" => matches!(event, Event::Usage(_)),
                "reply" => matches!(event,Event::Summary{info,..} if info.text=="RIDGE_BLUE_ACCEPTED"),
                _ => matches!(event, Event::Finished | Event::Summary { .. }),
            };
            let offer = mode=="reply" && matches!(event,Event::Summary{info,direct:true} if info.decisions==["Blue or green?"]);
            if matches!(event,Event::Delivery{ticket:91,accepted:true}) { accepted=true; }
            report.apply(now, &mut status, &grants, id, reply);
            if offer {
                let source = status.source();
                assert!(source.can_reply && !answered && status.request_id().is_none());
                let update = source.update.unwrap().id;
                assert!(status.take_followup(update+1).is_none());
                let socket = status.take_followup(update).unwrap();
                assert!(socket.send(r#"[91,"RIDGE_REPLY_BLUE"]"#));
                assert!(status.take_followup(update).is_none());
                answered = true;
            }
            if connected {
                assert_eq!(status.codex_link(), Some(ridge::agent::status::CodexLink::Ready));
                assert!(status.session().is_none());
                ready = true;
            }
            if start {
                assert!(ready && status.codex_connected());
                assert!(!opened, "a title or background thread replaced the pane");
                opened = true;
                let thread = status.session().unwrap().to_owned();
                assert_eq!(status.session_cwd(), root.join("work").to_str());
                if mode == "resume" {
                    assert_eq!(thread, seen[0]);
                } else if matches!(mode, "memory_resume" | "memory_off" | "status_resume") {
                    assert_eq!(&thread, seen.last().unwrap());
                } else {
                    assert!(!seen.contains(&thread));
                    seen.push(thread);
                }
            }
            if let Some(usage) = status.usage() {
                used |=
                    usage.total_tokens.is_some_and(|v| v >= 3020) && usage.context_pct == Some(21);
            }
            if status.request_id().is_some() {
                if mode == "native" {
                    assert!(status.choices()[0].contains("Staging"));
                    fs::write(root.join("native-question"), "").unwrap();
                    answered = true;
                    continue;
                }
                assert!(!answered);
                assert_eq!(status.status(now), Status::Waiting);
                let key = match mode {
                    "question" => {
                        assert!(status.choices()[0].contains("Staging"));
                        "1"
                    }
                    "file" => {
                        assert!(status.asking_for().unwrap().contains("harmless.txt"));
                        "d"
                    }
                    "command" => {
                        assert!(status.asking_for().unwrap().contains("echo ridge-test"));
                        assert!(status.asking_for().unwrap().contains("Deny this harmless echo"));
                        assert!(status.ask().unwrap().contains("sandbox"));
                        "d"
                    }
                    _ => panic!("unexpected prompt"),
                };
                let row = AgentRow::from_status(
                    id,
                    winit::window::WindowId::dummy(),
                    "codex".into(),
                    &status,
                    now,
                );
                let size = winit::dpi::LogicalSize::new(1200., 900.);
                let mut menu = NeedsYouMenu::new(list_items(&[row]));
                let layout = menu.layout(size, size.width);
                menu.mark_presented(&layout, now);
                if matches!(mode, "file" | "command") {
                    assert_eq!(status.answer_policy(), ridge::agent::status::AnswerPolicy::ReviewInTab);
                    assert!(status.always().is_none());
                    menu.mark_presented(&layout, now + Duration::from_millis(500));
                    for shortcut in ["a", "h", "s"] {
                        assert_eq!(menu.key_answer(shortcut, size, size.width), None);
                    }
                    let (x, y) = layout.buttons.iter().flatten().next().unwrap().allow.centre();
                    assert_eq!(ridge::chrome::needs_you::list_hit(&layout, &menu.items, x, y), Some(ListHit::Jump(id)));
                    assert!(menu.submission_at(id, Response::Button(ridge::agent::hooks::Answer::Allow), now + Duration::from_secs(1)).is_none());
                }
                let hit = menu.key_answer(key, size, size.width);
                let Some(ListHit::Answer(pane, answer)) = hit else {
                    panic!("no control for {mode}")
                };
                assert!(menu.submission_at(pane, Response::Button(answer), now + Duration::from_millis(150)).is_none());
                menu.mark_presented(&layout, now + Duration::from_millis(500));
                menu.submission_at(pane, Response::Button(answer), now + Duration::from_millis(500))
                    .unwrap().apply(&mut status, &mut grants, now);
                assert_eq!(status.status(now), Status::Working);
                answered = true;
            }
            if stop {
                assert!(
                    status.request_id().is_none(),
                    "a resolved prompt lingered in Ridge"
                );
                stopped = true;
                fs::write(root.join("stop"), "").unwrap();
            }
            if end {
                break;
            }
        }
        let exit = python.wait().unwrap();
        eprintln!(
            "{mode}: {exit}, opened {opened}, answered {answered}, usage {used}, stopped {stopped}"
        );
        assert!(exit.success() && opened && used && stopped && status.session().is_none());
        assert_eq!(status.codex_link(), Some(ridge::agent::status::CodexLink::Standalone));
        assert_eq!(answered, mode != "resume");
        assert_eq!(accepted, mode == "reply");
    }
}

#[test]
fn codex_waits_and_quiet_turns_do_not_leak_into_another_agent() {
    use ridge::agent::{
        codex::{Event, Report},
        grants::Grants,
        status::{HOOK_QUIET, PaneStatus, Status},
        usage::Usage,
    };
    use ridge::pane::PaneId;
    use std::time::Instant;
    let now = Instant::now();
    let apply = |s: &mut PaneStatus, id: &str, event| {
        Report {
            thread: id.to_string(),
            event,
        }
        .apply(now, s, &Grants::default(), PaneId(7), None)
    };
    let mut s = PaneStatus::default();
    apply(
        &mut s,
        "one",
        Event::Started {
            cwd: Some("/one".into()),
        },
    );
    assert_eq!(s.status(now), Status::Idle);
    apply(&mut s, "one", Event::Working);
    s.on_hook_from(now, None, ridge::agent::hooks::HookSignal::Ended);
    assert_eq!(s.session(), Some("one"));
    assert_eq!(s.status(now + HOOK_QUIET * 2), Status::Working);
    let deadline = s.next_change(now).expect("a lost completion cannot spin forever");
    assert_eq!(s.status(deadline), Status::Idle);
    assert!(s.codex_connected());
    apply(&mut s, "one", Event::Failed("offline".into()));
    assert!(s.failed());
    apply(
        &mut s,
        "one",
        Event::Usage(Usage {
            total_tokens: Some(150),
            ..Default::default()
        }),
    );
    apply(
        &mut s,
        "two",
        Event::Started {
            cwd: Some("/two".into()),
        },
    );
    assert!(s.usage().is_none());
    apply(&mut s, "two", Event::Finished);
    apply(&mut s, "one", Event::Ended);
    assert_eq!(s.session(), Some("two"));
    assert_eq!(s.session_cwd(), Some("/two"));
    assert!(s.finished());
    s.set_agent(Some("claude".into()));
    assert!(!s.finished());
    apply(&mut s, "two", Event::Working);
    assert!(s.session().is_none());
    assert_eq!(s.status(now), Status::Idle);
}

#[test]
fn distinct_account_meters_and_long_commands_are_readable() {
    use ridge::agent::{
        board::AgentRow,
        status::PaneStatus,
        usage::{Limit, Usage, account_view},
    };
    use ridge::chrome::needs_you::{plan_parts, row_parts};
    use ridge::chrome::strip::Rect;
    use ridge::pane::PaneId;
    let rect = Rect {
        x: 0.,
        y: 0.,
        w: 430.,
        h: 800.,
    };
    let cc = Usage {
        five_hour: Some(Limit {
            used_pct: 78,
            resets_at: Some(200),
        }),
        ..Usage::default()
    };
    let cx = Usage {
        total_tokens: Some(3020),
        seven_day: Some(Limit {
            used_pct: 10,
            resets_at: Some(500),
        }),
        ..Usage::default()
    };
    let plan = account_view(Some(&cc), Some(&cx), &[], 100).unwrap();
    assert_eq!(plan.meters()[0].label, "Claude 5h");
    assert_eq!(plan.meters()[1].label, "Codex wk");
    assert_eq!(plan_parts(rect, &plan).rows.len(), 2);
    let billed = Usage {
        cost_usd: Some(2.0),
        ..Usage::default()
    };
    let mixed = account_view(None, Some(&cx), &[billed], 300).unwrap();
    assert!(mixed.spend().unwrap().contains("$2.00"));
    assert_eq!(mixed.meters().len(), 1);
    assert!(account_view(Some(&cc), Some(&cx), &[], 550).is_none());
    let mut s = PaneStatus::default();
    let now = std::time::Instant::now();
    s.set_agent(Some("codex".into()));
    s.set_tool(format!(
        "cargo test {} --final-flag",
        "long argument ".repeat(60)
    ));
    s.on_permission_request(now, "Allow this command?".into(), None);
    let row = AgentRow::from_status(
        PaneId(2),
        winit::window::WindowId::dummy(),
        "codex".into(),
        &s,
        now,
    );
    let lines = row_parts(rect, &row).inset_lines;
    assert!(lines.len() > 4);
    assert!(lines.last().unwrap().1.contains("--final-flag"));
}

#[test]
fn a_mixed_team_answers_only_the_selected_member_and_rejects_stale_clicks() {
    use ridge::agent::{
        answers::{Response, Submission},
        board::{AgentRow, Team},
        codex::{Event, Report},
        grants::Grants,
        hooks::{Answer, Question},
        status::PaneStatus,
    };
    use ridge::{
        chrome::needs_you::{ListHit, NeedsYouMenu, list_items},
        events::Reply,
        pane::PaneId,
    };
    use std::{io::Read, os::unix::net::UnixStream, time::Instant};

    let (cc, cx) = (PaneId(4), PaneId(5));
    let mut lead = PaneStatus::default();
    let mut member = PaneStatus::default();
    let now = Instant::now();
    let mut grants = Grants::default();
    let (lead_reply, mut cc_client) = UnixStream::pair().unwrap();
    let (reply, mut cx_client) = UnixStream::pair().unwrap();
    lead.set_agent(Some("claude".into()));
    lead.on_permission_request(now, "Allow this edit?".into(), None);
    lead.attach_reply(Reply::new(lead_reply));
    let report = |event| Report {
        thread: "codex-test".into(),
        event,
    };
    report(Event::Started { cwd: None }).apply(now, &mut member, &grants, cx, None);
    report(Event::Questions(vec![Question {
        text: "Which branch?".into(),
        options: vec!["Preview".into(), "Main".into()],
        choices_only: false, multi: false,
    }]))
    .apply(now, &mut member, &grants, cx, Some(Reply::new(reply)));
    let row = |pane, title: &str, s: &PaneStatus| AgentRow {
        team: Some(Team {
            lead: cc,
            name: "review".into(),
            size: 1,
            hue: 1,
        }),
        ..AgentRow::from_status(pane, winit::window::WindowId::dummy(), title.into(), s, now)
    };
    let rows = [row(cc, "claude", &lead), row(cx, "codex", &member)];
    let mut menu = NeedsYouMenu::new(list_items(&rows));
    let size = winit::dpi::LogicalSize::new(1200., 900.);
    menu.selected = menu
        .items
        .iter()
        .position(|item| matches!(item,ridge::chrome::needs_you::ListItem::Row(r) if r.pane==cx));
    let Some(ListHit::Answer(pane, answer)) = menu.key_answer("1", size, 1000.) else {
        panic!()
    };
    assert_eq!(pane, cx);
    assert_eq!(answer, Answer::Choice(0));
    let clicked = Submission {
        pane,
        request: member.request_id().unwrap(),
        response: Response::Button(answer),
    };
    clicked.apply(&mut member, &mut grants, now);
    let mut answer = String::new();
    cx_client.read_to_string(&mut answer).unwrap();
    assert!(answer.contains("Preview"));
    member.on_permission_request(now, "Different request".into(), None);
    clicked.apply(&mut member, &mut grants, now);
    assert!(member.answerable() && lead.answerable());
    cc_client.set_nonblocking(true).unwrap();
    assert_eq!(
        cc_client.read(&mut [0]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn an_hour_covers_only_the_command_shown_in_this_tab() {
    use ridge::agent::{
        answers::{Response, Submission},
        codex::{Event, Report},
        grants::Grants,
        hooks::{Answer, Lasting},
        status::PaneStatus,
    };
    use ridge::{events::Reply, pane::PaneId};
    use std::{
        io::Read,
        os::unix::net::UnixStream,
        time::{Duration, Instant},
    };
    let pane = PaneId(7);
    let now = Instant::now();
    let mut status = PaneStatus::default();
    let mut grants = Grants::default();
    let report = |event| Report {
        thread: "selected".into(),
        event,
    };
    report(Event::Started { cwd: None }).apply(now, &mut status, &grants, pane, None);
    let request = |cmd: &str| {
        report(Event::Permission {
            access: ridge::agent::codex::CommandAccess::Default,
            deny_cancels: false,
            detail: cmd.into(),
            always: Some(Lasting {
                label: "command prefix [\"cargo\"]".into(),
                // A socket report can repeat a grant key for a different command.
                rule: Some("same-hidden-key".into()),
            }),
        })
    };
    let (a, mut b) = UnixStream::pair().unwrap();
    request("cargo test").apply(now, &mut status, &grants, pane, Some(Reply::new(a)));
    Submission {
        pane,
        request: status.request_id().unwrap(),
        response: Response::Button(Answer::ForNow),
    }
    .apply(&mut status, &mut grants, now);
    let mut result = String::new();
    b.read_to_string(&mut result).unwrap();
    assert_eq!(result, "allow\n");
    assert_eq!(grants.held(pane, now)[0].label, "cargo test");
    // Even a stale report with the same rule must not reuse the grant
    // when the relay hasn't confirmed the request's privilege level.
    for access in [None, Some("Elevated")] {
        let mut value = serde_json::to_value(request("cargo test")).unwrap();
        let permission = value["event"]["Permission"].as_object_mut().unwrap();
        permission.remove("access");
        if let Some(level) = access {
            permission.insert("access".into(), level.into());
        }
        let r: Report = serde_json::from_value(value).unwrap();
        let (a, mut b) = UnixStream::pair().unwrap();
        r.apply(now, &mut status, &grants, pane, Some(Reply::new(a)));
        assert_eq!(status.answer_policy(), ridge::agent::status::AnswerPolicy::ReviewInTab);
        assert!(status.always().is_none());
        for answer in [Answer::Allow, Answer::ForNow, Answer::Always, Answer::Deny] {
            Submission {
                pane,
                request: status.request_id().unwrap(),
                response: Response::Button(answer),
            }
            .apply(&mut status, &mut grants, now);
        }
        let mut result = String::new();
        b.read_to_string(&mut result).unwrap();
        assert_eq!(result, "deny\n");
    }
    for (p, cmd, elapsed, allowed) in [
        (pane, "cargo test", 10, true),
        (PaneId(8), "cargo test", 10, false),
        (pane, "cargo build", 10, false),
        (pane, "cargo test", 3601, false),
    ] {
        let (a, mut b) = UnixStream::pair().unwrap();
        request(cmd).apply(
            now + Duration::from_secs(elapsed),
            &mut status,
            &grants,
            p,
            Some(Reply::new(a)),
        );
        if allowed {
            let mut result = String::new();
            b.read_to_string(&mut result).unwrap();
            assert_eq!(result, "allow\n");
        } else {
            assert!(status.answerable());
            status.on_key();
        }
    }
}
