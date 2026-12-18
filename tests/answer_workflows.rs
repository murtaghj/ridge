//! Use the CLI, socket, live question state and list as a single user flow.
#![cfg(unix)]

use std::io::Read;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ridge::agent::answers::Response;
use ridge::agent::board::AgentRow;
use ridge::agent::grants::Grants;
use ridge::agent::hooks::{Answer, Lasting, Question};
use ridge::agent::status::{Mark, PaneStatus, Status};
use ridge::chrome::needs_you::{ListHit, ListItem, NeedsYouMenu, list_hit, list_items};
use ridge::events::{EventProxy, PaneEvent, Reply, UserEvent};
use ridge::hook_server::{HookServer, pane_env};
use ridge::pane::PaneId;
use winit::dpi::LogicalSize;
use winit::window::WindowId;

const PANE: PaneId = PaneId(2);

// Simulate a fully displayed, stationary frame without wall-clock sleeps.
fn present(menu: &mut NeedsYouMenu) {
    let layout = menu.layout(LogicalSize::new(1200.0, 900.0), 1200.0);
    menu.mark_presented(&layout, Instant::now() - Duration::from_secs(1));
    menu.mark_presented(&layout, Instant::now());
}

fn rows(status: &PaneStatus) -> Vec<ListItem> {
    list_items(&[AgentRow::from_status(
        PANE,
        WindowId::from(1),
        "Build".into(),
        status,
        Instant::now(),
    )])
}

fn question() -> Question {
    Question {
        text: "Where?".into(),
        options: vec!["Local".into(), "Staging".into()],
        choices_only: false, multi: false,
    }
}

fn attach(status: &mut PaneStatus) -> UnixStream {
    let (sender, peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    status.attach_reply(Reply::new(sender));
    peer
}

fn attach_disconnected(status: &mut PaneStatus) {
    let (mut sender, peer) = UnixStream::pair().unwrap();
    // A concurrent process launch can temporarily hold the other end open.
    // Observe EOF before testing a disconnected caller, as the real server
    // does when it finishes reading a request.
    sender
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    drop(peer);
    assert_eq!(sender.read(&mut [0; 1]).unwrap(), 0);
    status.attach_reply(Reply::new(sender));
}

#[test]
fn a_second_click_or_key_cannot_approve_a_fresh_request_in_the_same_slot() {
    let mut status = PaneStatus::default();
    let mut menu = NeedsYouMenu::new(vec![]);
    let size = LogicalSize::new(1280.0, 810.0);
    let mut now = Instant::now();
    for _ in 0..2 {
        status.set_tool("cargo test".into());
        status.on_permission_request(Instant::now(), "Run?".into(), None);
        let mut peer = attach(&mut status);
        menu.set_items(rows(&status));
        let layout = menu.layout(size, size.width);
        menu.mark_presented(&layout, now);
        assert_eq!(menu.settle_deadline(), Some(now + Duration::from_millis(500)));
        let (x, y) = layout.buttons[1].unwrap().allow.centre();
        let click = list_hit(&layout, &menu.items, x, y).unwrap();
        let key = menu.key_answer("a", size, size.width).unwrap();
        for hit in [click, key] {
            let ListHit::Answer(pane, answer) = hit else { panic!() };
            assert!(menu.submission_at(pane, Response::Button(answer), now + Duration::from_millis(150)).is_none());
        }
        menu.set_items(rows(&status));
        menu.mark_presented(&layout, now + Duration::from_millis(300));
        assert!(menu.submission_at(PANE, Response::Button(Answer::Allow), now + Duration::from_millis(499)).is_none());
        now += Duration::from_millis(500);
        assert!(menu.take_settle_wake(now));
        assert!(!menu.take_settle_wake(now));
        assert!(menu.submission_at(PANE, Response::Button(Answer::Allow), now).is_none(), "the last frame still showed disabled buttons");
        menu.mark_presented(&layout, now);
        menu.submission_at(PANE, Response::Button(Answer::Allow), now).unwrap()
            .apply(&mut status, &mut Grants::default(), Instant::now());
        let mut reply = String::new();
        peer.read_to_string(&mut reply).unwrap();
        assert_eq!(reply, "allow\n");
    }
}

#[test]
fn a_selection_jump_restarts_the_pause_even_if_the_second_card_did_not_move() {
    let size = LogicalSize::new(1280.0, 800.0);
    let mut status = PaneStatus::default();
    status.on_permission_request(Instant::now(), "Run?".into(), None);
    let ListItem::Row(mut other) = rows(&status).remove(1) else { panic!() };
    other.pane = PaneId(5);
    let mut items = rows(&status);
    items.push(ListItem::Row(other));
    let mut menu = NeedsYouMenu::new(items);
    let now = Instant::now();
    let layout = menu.layout(size, size.width);
    menu.mark_presented(&layout, now - Duration::from_secs(2));
    menu.horizontal(1, size, size.width);
    assert_eq!(menu.selected_pane(), Some(PaneId(5)));
    menu.horizontal(-1, size, size.width);
    assert_eq!(menu.selected_pane(), Some(PANE));
    menu.step(1, size, size.width);
    menu.mark_presented(&layout, now);
    assert!(menu.submission_at(PaneId(5), Response::Button(Answer::Allow), now + Duration::from_millis(150)).is_none());
    menu.mark_presented(&layout, now + Duration::from_millis(500));
    assert!(menu.submission_at(PaneId(5), Response::Button(Answer::Allow), now + Duration::from_millis(500)).is_some());
}

#[test]
fn a_permission_never_ellipsizes_the_question_above_the_command() {
    let mut status = PaneStatus::default();
    status.set_tool("cargo test".into());
    let question = format!("{}Deny cancels the turn.", "Important context. ".repeat(7));
    status.on_permission_request(Instant::now(), question.clone(), None);
    let mut items = rows(&status);
    let cache = ridge::render::glyphs::GlyphCache::new(13.0, 2.0);
    ridge::chrome::card_text::prepare(&mut items, &[], 350.0, 2.0, &cache);
    let ListItem::Row(row) = &items[1] else { panic!() };
    assert_eq!(row.lines.as_ref().unwrap().ask.join(" "), question);
}

#[test]
fn no_approval_with_the_start_of_a_command_scrolled_out_of_view() {
    let mut status = PaneStatus::default();
    status.set_tool("cargo test ".repeat(85));
    status.on_permission_request(Instant::now(), "Run?".into(), None);
    let _peer = attach(&mut status);
    let size = LogicalSize::new(410.0, 350.0);
    let mut menu = NeedsYouMenu::new(rows(&status));
    menu.scroll(10000.0, size, size.width);
    let layout = menu.layout(size, size.width);
    let buttons = layout.buttons.iter().flatten().next().unwrap();
    let (x, y) = buttons.allow.centre();
    assert!(!matches!(list_hit(&layout, &menu.items, x, y), Some(ListHit::Answer(_, Answer::Allow))));
    assert_eq!(menu.key_answer("a", size, size.width), None);
    assert_eq!(menu.key_answer("d", size, size.width), Some(ListHit::Answer(PANE, Answer::Deny)));
}

#[test]
fn a_replacement_cannot_inherit_a_draft_or_an_old_click() {
    let now = Instant::now();
    let mut status = PaneStatus::default();
    status.on_question(now, vec![question()]);
    status.keep_question();
    let _old = attach(&mut status);
    let size = LogicalSize::new(600.0, 550.0);
    let mut menu = NeedsYouMenu::opened(rows(&status), size, size.width);
    present(&mut menu);
    menu.start_typing(PANE);
    menu.type_text("local only");
    menu.set_items(rows(&status));
    assert!(
        menu.typed().is_some(),
        "a refresh preserves the current draft"
    );
    present(&mut menu);
    let layout = menu.layout(size, size.width);
    let (x, y) = layout.choices[1][0].centre();
    let Some(ListHit::Answer(pane, choice)) = list_hit(&layout, &menu.items, x, y) else {
        panic!()
    };
    let click = menu.submission(pane, Response::Button(choice)).unwrap();
    let text = menu
        .submission(pane, Response::Text(menu.typed().unwrap().1))
        .unwrap();

    // Even the same pane, wording, options and clock time are insufficient.
    status.on_question(now, vec![question()]);
    status.keep_question();
    let mut peer = attach(&mut status);
    let mut grants = Grants::default();
    click.apply(&mut status, &mut grants, now);
    text.apply(&mut status, &mut grants, now);
    assert_eq!(status.choices(), question().options);
    menu.set_items(rows(&status));
    assert_eq!(menu.typed(), None);
    assert!(menu.submission(pane, Response::Button(choice)).is_none());
    present(&mut menu);
    menu.submission(pane, Response::Button(Answer::Choice(1)))
        .unwrap()
        .apply(&mut status, &mut grants, now);
    let mut reply = String::new();
    peer.read_to_string(&mut reply).unwrap();
    assert_eq!(reply, "answers [\"Staging\"]\n");
}

#[test]
fn repeated_clicks_cannot_answer_the_next_identical_question() {
    let now = Instant::now();
    let mut status = PaneStatus::default();
    status.on_question(now, vec![question(), question()]);
    let _peer = attach(&mut status);
    let mut menu = NeedsYouMenu::new(rows(&status));
    present(&mut menu);
    let click = menu
        .submission(PANE, Response::Button(Answer::Choice(1)))
        .unwrap();
    for _ in 0..2 {
        click.apply(&mut status, &mut Grants::default(), now);
    }
    assert_eq!(status.ask(), Some("2 of 2: Where?"));
    assert_ne!(Some(click.request), status.request_id());
}

#[test]
fn a_stale_or_undeliverable_permission_cannot_grant_an_hour() {
    let now = Instant::now();
    let mut status = PaneStatus::default();
    let mut grants = Grants::default();
    let rule = Lasting {
        label: "Run tests".into(),
        rule: Some("Bash(cargo test)".into()),
    };
    let mut menu = NeedsYouMenu::new(vec![]);
    let mut old = None;
    for live in [false, true] {
        status.on_permission_request(now, "Run tests?".into(), Some(rule.clone()));
        let mut peer = if live {
            Some(attach(&mut status))
        } else {
            attach_disconnected(&mut status);
            None
        };
        menu.set_items(rows(&status));
        present(&mut menu);
        let click = menu
            .submission(PANE, Response::Button(Answer::ForNow))
            .unwrap();
        if let Some(stale) = old.take() {
            let stale: ridge::agent::answers::Submission = stale;
            stale.apply(&mut status, &mut grants, now);
            assert!(status.answerable());
            assert!(!grants.allows(PANE, &rule, now));
        }
        click.apply(&mut status, &mut grants, now);
        assert_eq!(grants.allows(PANE, &rule, now), live);
        if let Some(peer) = peer.as_mut() {
            let mut reply = String::new();
            peer.read_to_string(&mut reply).unwrap();
            assert_eq!(reply, "allow\n");
        }
        old = Some(click);
    }
}

#[test]
fn a_disconnected_script_shows_the_undelivered_choice_or_text() {
    for (response, expected) in [
        (Response::Text("local only".into()), "local only"),
        (Response::Button(Answer::Choice(1)), "Staging"),
    ] {
        let mut status = PaneStatus::default();
        status.on_question(Instant::now(), vec![question()]);
        status.keep_question();
        attach_disconnected(&mut status);
        let mut menu = NeedsYouMenu::new(rows(&status));
        present(&mut menu);
        menu.submission(PANE, response).unwrap().apply(
            &mut status,
            &mut Grants::default(),
            Instant::now(),
        );
        let items = rows(&status);
        let ListItem::Row(row) = &items[1] else {
            panic!()
        };
        assert_eq!(
            (row.mark, row.answerable, row.request),
            (Mark::Failed, false, None)
        );
        let message = row.ask.as_deref().unwrap();
        assert!(message.contains("not delivered") && message.contains(expected));
        assert!(row.choices.is_empty());
    }
}

#[test]
fn answering_other_returns_only_the_typed_text_to_the_waiting_script() {
    let (proxy, rx) = EventProxy::channel();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let server = HookServer::start_headless(HookServer::path_in(home.path()), proxy).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ridge"))
        .args(["ask", "Where?", "Local", "Staging"])
        .envs(pane_env(server.path(), PANE))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut status = PaneStatus::default();
    loop {
        // Allow a cold debug executable to start on a busy runner. This
        // wait covers process launch only, before the question is shown.
        let event = rx.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|err| {
            let _ = child.kill();
            panic!("ridge ask did not reach the listener ({err}), child exit {:?}", child.wait());
        });
        if let UserEvent::Pane {
            id,
            event:
                PaneEvent::HookAsk {
                    choices,
                    keep,
                    reply,
                    ..
                },
        } = event
        {
            assert!(keep && id == PANE);
            status.on_question(Instant::now(), choices);
            status.keep_question();
            status.attach_reply(reply);
            break;
        }
    }
    let size = LogicalSize::new(360.0, 450.0);
    let mut menu = NeedsYouMenu::opened(rows(&status), size, size.width);
    present(&mut menu);
    let Some(ListHit::Type(id)) = menu.key_answer("3", size, size.width) else {
        panic!()
    };
    menu.start_typing(id);
    menu.type_text("Préview 日本語");
    let (pane, text) = menu.typed().unwrap();
    menu.submission(pane, Response::Text(text)).unwrap().apply(
        &mut status,
        &mut Grants::default(),
        Instant::now(),
    );
    assert_eq!(status.status(Instant::now()), Status::Shell);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "Préview 日本語\n");
}

#[test]
fn long_choices_differing_only_at_the_end_keep_their_distinguishing_suffix() {
    let prefix = "🔧 Build and deploy ".repeat(40);
    let options = vec![format!("{prefix}STAGING"), format!("{prefix}LOCAL")];
    let mut status = PaneStatus::default();
    status.on_question(
        Instant::now(),
        vec![Question {
            options,
            ..question()
        }],
    );
    let mut items = rows(&status);
    let cache = ridge::render::glyphs::GlyphCache::new(13.0, 2.0);
    ridge::chrome::card_text::prepare(&mut items, &[], 320.0, 2.0, &cache);
    let ListItem::Row(row) = &items[1] else {
        panic!()
    };
    let lines = &row.lines.as_ref().unwrap().choices;
    assert!(lines[0].concat().ends_with("STAGING"));
    assert!(lines[1].concat().ends_with("LOCAL"));
    assert!(status.choices()[0].starts_with(&prefix));
}

#[test]
fn a_shortened_option_opens_for_review_instead_of_sending_an_ambiguous_answer() {
    let repeated = "a".repeat(300);
    let q = Question {
        options: ["STAGING", "LIVE"]
            .map(|name| format!("{repeated}{name}{repeated}"))
            .to_vec(),
        ..question()
    };
    let mut status = PaneStatus::default();
    status.on_question(Instant::now(), vec![q.clone()]);
    let mut peer = attach(&mut status);
    let size = LogicalSize::new(320.0, 450.0);
    let mut items = rows(&status);
    let cache = ridge::render::glyphs::GlyphCache::new(13.0, 2.0);
    ridge::chrome::card_text::prepare(&mut items, &[], size.width, 2.0, &cache);
    let mut menu = NeedsYouMenu::opened(items, size, size.width);
    present(&mut menu);
    let layout = menu.layout(size, size.width);
    let (x, y) = layout.choices[1][0].centre();
    let hit = list_hit(&layout, &menu.items, x, y).unwrap();
    assert!(
        !matches!(hit, ListHit::Answer(..)),
        "A click must allow inspecting the hidden middle"
    );
    use ridge::chrome::choice_review::Action;
    assert_eq!(hit, ListHit::Review(PANE, 0));
    assert_eq!(menu.key_answer("1", size, size.width), Some(hit));
    menu.inspect(PANE, 0, layout.panel, 2.0, &cache);
    assert!(
        menu.review_action(Action::Choose).is_none(),
        "wait for the frame"
    );
    menu.mark_presented(&layout, Instant::now());
    assert!(menu.review_action(Action::Choose).is_none(), "second click after opening Review");
    assert!(menu.review.is_some());
    let first = menu.review.as_ref().unwrap().visible().to_vec();
    let next = menu.review.as_ref().unwrap().controls()[2].1;
    let (x, y) = next.centre();
    assert_eq!(menu.review.as_ref().unwrap().hit(x, y), Some(Action::Next));
    menu.review_action(Action::Next);
    let second = menu.review.as_ref().unwrap().visible().to_vec();
    assert!(format!("{}{}", first.concat(), second.concat()).contains("STAGING"));
    menu.review_action(Action::Previous);
    assert_eq!(menu.review.as_ref().unwrap().visible(), first);
    assert!(menu.review_action(Action::Back).is_none());
    assert!(menu.review.is_none());
    present(&mut menu);
    menu.inspect(PANE, 0, layout.panel, 2.0, &cache);
    present(&mut menu);
    let answer = menu.review_action(Action::Choose).unwrap();
    assert!(menu.review_action(Action::Choose).is_none());
    answer.apply(&mut status, &mut Grants::default(), Instant::now());
    let mut reply = String::new();
    peer.read_to_string(&mut reply).unwrap();
    assert_eq!(reply, format!("answers [\"{}\"]\n", q.options[0]));

    status.on_question(Instant::now(), vec![q.clone()]);
    let _waiting = attach(&mut status);
    let mut items = rows(&status);
    ridge::chrome::card_text::prepare(&mut items, &menu.items, size.width, 2.0, &cache);
    menu.set_items(items);
    present(&mut menu);
    menu.inspect(PANE, 1, layout.panel, 2.0, &cache);
    assert!(menu.review.is_some());
    status.on_question(Instant::now(), vec![q]);
    menu.set_items(rows(&status));
    present(&mut menu);
    assert!(menu.review.is_none());
    assert!(menu.review_action(Action::Choose).is_none());
}

#[test]
fn a_hidden_other_field_cannot_send_its_draft_while_the_title_still_shows() {
    let mut status = PaneStatus::default();
    status.on_question(
        Instant::now(),
        vec![Question {
            options: vec!["全幅".repeat(100); 4],
            ..question()
        }],
    );
    let _waiting = attach(&mut status);
    let size = LogicalSize::new(320.0, 350.0);
    let mut items = rows(&status);
    let cache = ridge::render::glyphs::GlyphCache::new(13.0, 2.0);
    ridge::chrome::card_text::prepare(&mut items, &[], size.width, 2.0, &cache);
    let mut menu = NeedsYouMenu::opened(items, size, size.width);
    menu.scroll(10000.0, size, size.width);
    assert_eq!(
        menu.key_answer("5", size, size.width),
        Some(ListHit::Type(PANE))
    );
    menu.start_typing(PANE);
    menu.type_text("only staging");
    menu.scroll(-10000.0, size, size.width);
    present(&mut menu);
    assert_eq!(menu.selected_pane(), Some(PANE));
    assert_eq!(menu.key_answer("5", size, size.width), None);
    assert!(
        menu.typed().is_none(),
        "The title alone cannot authorise a hidden answer"
    );
    menu.reveal_editor(size, size.width);
    assert!(!menu.presented());
    assert!(
        menu.submission(PANE, Response::Text("only staging".into()))
            .is_none()
    );
    present(&mut menu);
    assert_eq!(
        menu.key_answer("5", size, size.width),
        Some(ListHit::Type(PANE))
    );
    assert_eq!(menu.typed(), Some((PANE, "only staging".into())));
}
