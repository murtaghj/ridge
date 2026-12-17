//! Integration checks for the inbox, using the same hook reports, live
//! rows, layout and private storage that the application uses.
use ridge::{
    agent::{
        board::AgentRow,
        hooks::{self, HookSignal},
        inbox::{Change, Delivery, Inbox, Kind, Summary},
        status::PaneStatus,
    },
    chrome::{
        inbox::{self, Action, View},
        needs_you::{LastLook, ListItem, NeedsYouMenu},
    },
    pane::PaneId,
};
use std::time::Instant;
use winit::{dpi::LogicalSize, window::WindowId};

fn claude(input: &str) -> PaneStatus {
    let mut s = PaneStatus::default();
    s.set_agent(Some("claude".into()));
    s.on_hook_from(
        Instant::now(),
        Some("alpha"),
        HookSignal::Summary(Summary::capture(input)),
    );
    s
}
fn row(s: &PaneStatus) -> AgentRow {
    AgentRow::from_status(PaneId(5), WindowId::from(1), "Auth".into(), s, Instant::now())
}
fn view(inbox: &Inbox, rows: &[AgentRow], view: View) -> NeedsYouMenu {
    let mut menu = NeedsYouMenu::new(vec![]);
    menu.view = view;
    let items = menu.filtered(inbox::items(rows, inbox));
    menu.set_items(items);
    menu
}
fn cards(menu: &NeedsYouMenu) -> usize {
    menu.items.iter().filter(|i| matches!(i, ListItem::Entry(_))).count()
}

#[test]
fn end_of_turn_compacts_just_the_counts_and_bounded_text() {
    let input = serde_json::json!({"hook_event_name":"Stop","session_id":"alpha","background_tasks":[{"name":"private task"},{}],"session_crons":[{"prompt":"private schedule"}],"last_assistant_message":format!("{}\nDECISION: Which path?", "λ".repeat(100_000))});
    let small = hooks::compact(&input.to_string()).unwrap();
    assert!(!small.contains("private"));
    assert!(small.len() < 6000);
    let Some(HookSignal::Summary(s)) = hooks::signal_from_hook(&small) else {
        panic!()
    };
    assert_eq!((s.tasks, s.schedules), (Some(2), Some(1)));
    assert_eq!(s.decisions, ["Which path?"]);
    assert!(s.text.ends_with('…'));
    assert_eq!(Summary::capture("Last message").tasks, None);
    assert_eq!(
        Summary::from_stop(&serde_json::json!({"background_tasks":[]}))
            .unwrap()
            .tasks,
        Some(0)
    );
}

#[test]
fn explicit_decisions_only_and_multiple_markdown_bullets() {
    let input = "Question?\n```\nDECISION: ignore\n```\n## Open decisions\n\n- Which path?\n* What time?\n1. Which path?\n\n## Notes\n- skip\n**Decision:** New name?";
    assert_eq!(
        Summary::capture(input).decisions,
        ["Which path?", "What time?", "New name?"]
    );
    assert!(Summary::capture("Should we approve the command?").decisions.is_empty());
}

#[test]
fn suggestions_are_for_direct_closing_requests_only() {
    for question in [
        "Should I go ahead and deploy this?",
        "Which approach would you prefer?",
        "Which of these should I keep?",
        "Would you like me to fix the remaining tests?",
        "Do you want me to run `cargo test`?",
        "Could you confirm the release date?",
        "I’ll wait for your confirmation.",
        "I'll wait for your approval before publishing.",
        "Waiting for your input",
    ] {
        for intro in ["", "Both checks passed. ", "Build complete.\n\n"] {
            let text = format!("{intro}{question}");
            let info = Summary::capture(&text);
            assert_eq!(info.suggestion.as_deref(), Some(question), "{text:?}");
            assert!(info.decisions.is_empty());
        }
    }
    for message in [
        "Tests passed.", "Should I deploy? No, the rollout has been cancelled.",
        "What caused the failure? It was a timeout.", "Should I deploy?\nI already did.",
        "Can I help with anything else?", "Would you like me to also update the docs?",
        "Let me know if you want me to continue.", "I won't wait for your confirmation.",
        "I’ll wait for your confirmation unless you say otherwise.",
        "The user asked “Should I deploy?”", "> Should I deploy?", "    Should I deploy?",
        "`Should I deploy?`", "```text\nShould I deploy?\n```", "~~~\nShould I deploy?",
        "Example:\nShould I deploy?", "Prompt:\n- Should I deploy?",
        "Should I have caught this earlier?", "Should we have spotted the bug?",
        "Do you want tests? Should I open a PR?", "1. Should we keep A?\n2. Should we switch to B?",
        "The installer will ask:\nShould I overwrite existing files?",
        "The CLI asks:\nShould I overwrite existing files?",
        "## Open decisions\n- Should I deploy?",
        "Why would anyone ask me that?", "Should I deploy the example?\n```\nOK\n```",
    ] {
        assert_eq!(Summary::capture(message).suggestion, None, "{message:?}");
    }
}

#[test]
fn a_completed_decision_does_not_hide_a_separate_closing_request() {
    let info = Summary::capture("Decision: Went with Postgres.\nShould I deploy?");
    assert!(info.decisions.is_empty());
    assert_eq!(info.suggestion.as_deref(), Some("Should I deploy?"));
}

#[test]
fn reply_requests_survive_formatting_and_hook_delivery() {
    for request in [
        "Can I publish the preview to staging?",
        "May I remove the old layout?",
        "Am I allowed to publish this build?",
        "Do you approve switching to the new provider?",
        "This will replace a file, but may I continue?",
        "Should I pick another port or try something else?",
        "OK if I update the lockfile?",
        "Do you want SSO or a password login?",
        "Which region should the preview use?",
        "What version does the runner use?",
        "Before I start, should I update the schema?",
        "Keep the icons or switch to labels?",
        "What is the repository URL?",
        "Could you share the mobile breakpoint?",
        "Please confirm whether the legacy route is still required.",
        "Pick one and I’ll update the mobile view.",
        "The API is changing, so I need your go-ahead before I continue.",
        "I’m waiting on your reply about the launch date.",
        "I’ll hold until you confirm the branch.",
        "I won't publish until you confirm the date.",
        "I'm waiting for a sample file from you.",
        "I’ll need your sign-off before the release.",
    ] {
        for input in [
            format!("`cargo test` passed. {request}"),
            format!("Tests passed.\r\n\r\n- **{request}**"),
            format!("**Quick question:** {request}"),
        ] {
            let mut summary = Summary::capture(&input);
            summary.bound();
            assert_eq!(summary.suggestion.as_deref(), Some(request), "{input:?}");
            assert!(summary.decisions.is_empty());

            let stop = serde_json::json!({"hook_event_name":"Stop", "session_id":"alpha",
                "last_assistant_message":input});
            let wire = hooks::compact(&stop.to_string()).unwrap();
            let Some(HookSignal::Summary(claude)) = hooks::signal_from_hook(&wire) else { panic!() };
            assert_eq!(claude, summary);
        }
    }
}

#[test]
fn instructions_examples_and_optional_extras_stay_plain_previews() {
    for input in [
        "The dialog now says:\n**Should I publish the preview?**",
        "The docs show this prompt:\nCan I delete the file?",
        "Example: `Build passed. Should I publish?`",
        "Sample output: `Tests complete. Can I publish?",
        "I’m waiting on your CI jobs to finish.",
        "I can't publish until your test suite passes.",
        "I won’t publish until you’re back online.",
        "I’m waiting for a response from the maintainer.",
        "I need you to know that the tests passed.",
        "I’ll wait for your approval before merging unless the timeout expires.",
        "Open Settings. Pick one from the menu.",
        "Confirm your email to finish sign-up.",
        "Paste the error into the search box.",
        "Done. Can I help with another task?",
        "Can I ask you something else?",
        "What else can I help you with?",
        "All done. Is there anything else I can help you with?",
        "The prompt reads:\nAm I allowed to publish this build?",
        "Do you approve the release? Yes, you already approved it.",
        "May I ask something else?",
        "The build is finished, but can I help with another task?",
        "Done. Would you like me to add an example as well?",
        "Would you like me to walk you through it?",
        "Which one did I pick? The faster one.",
    ] {
        let summary = Summary::capture(input);
        assert!(summary.suggestion.is_none() && summary.decisions.is_empty(), "{input:?}");
    }
}

#[test]
fn a_recommendation_belongs_in_context_and_never_in_the_pinned_question() {
    let lead = "Both exports are ready.";
    let question = "Which format should I publish?";
    let advice = "I'd recommend CSV for compatibility.";
    let message = format!("{lead} {question} {advice}");
    let rows = [row(&claude(&message))];
    let mut inbox = Inbox::default();
    inbox.sync(&rows);
    let menu = view(&inbox, &rows, View::All);
    let card = menu.selected_entry().unwrap();
    assert!(card.suggested);
    assert_eq!(card.message, question);
    assert_eq!(card.context, format!("{advice} {lead}"));
    assert_eq!(inbox.attention(), 0);
    assert!(inbox.records().is_empty());

    let mut dismissed = Inbox::default();
    dismissed.sync(&rows);
    dismissed.dismiss_suggestion(card.pane.unwrap(), card.update.unwrap());
    let plain = view(&dismissed, &rows, View::All);
    assert_eq!(plain.selected_entry().unwrap().message, message);
    assert!(dismissed.records().is_empty());

    inbox.pin_from(&card.session, &card.title, &card.message, card.pane.zip(card.update));
    assert_eq!(inbox.records()[0].text, question);
    let pinned = view(&inbox, &rows, View::Decisions);
    assert_eq!(pinned.selected_entry().unwrap().context, card.context);
}

#[test]
fn keep_one_explanation_with_an_open_request_but_drop_answered_questions() {
    for (request, note) in [
        ("May I publish the preview?", "The link will be visible to the whole team."),
        ("Which region should we use?", "Both have spare capacity."),
        ("Where is the config file?", "I couldn't find it in the repository."),
        ("I need your approval.", "The release depends on your reply."),
    ] {
        for sep in [" ", "\n"] {
            let input = format!("Checks passed. {request}{sep}{note}");
            let mut summary = Summary::capture(&input);
            summary.bound();
            assert_eq!(summary.suggestion.as_deref(), Some(request), "{input:?}");
            assert_eq!(summary.text, format!("Checks passed. {request} {note}"));
            assert!(summary.decisions.is_empty());
        }
    }
    for input in [
        "Should I publish? The team cancelled the release.",
        "Should I publish? I can't, the service is offline.",
        "Should I publish? I published it yesterday.",
        "Can I retry? It worked this time.",
        "Should we keep the icons? You picked labels.",
        "Where is the config file? It is in the root directory.",
        "Should I publish? The link will be public. The release is on hold.",
        "Example:\nMay I publish the preview? The link will be public.",
    ] {
        assert_eq!(Summary::capture(input).suggestion, None, "{input:?}");
    }
}

#[test]
fn question_and_recommendation_survive_compaction_and_revalidation() {
    let question = "Should the report cover a week or a month?";
    let advice = "I’d pick a week to keep it readable.";
    let message = format!("{}\n\n**{question}**\n{advice}", "語".repeat(10_000));
    let input = serde_json::json!({"hook_event_name":"Stop", "session_id":"alpha",
        "last_assistant_message":message});
    let wire = hooks::compact(&input.to_string()).unwrap();
    let Some(HookSignal::Summary(mut summary)) = hooks::signal_from_hook(&wire) else { panic!() };
    assert_eq!(summary.suggestion.as_deref(), Some(question));
    assert_eq!(summary.text.chars().count(), 1200);
    assert!(summary.text.ends_with(&format!("{question} {advice}")));
    summary.text = format!("{question} No, this is already done.");
    summary.bound();
    assert!(summary.suggestion.is_none());
}

#[test]
fn recognize_short_confirmations_but_ignore_examples_and_completed_work() {
    for (input, request) in [
        ("The file is ready — can you clarify?", "can you clarify?"),
        ("There are two exports; do you want both?", "do you want both?"),
        ("Does that match what you had in mind?", "Does that match what you had in mind?"),
        ("Are you happy with the new colour?", "Are you happy with the new colour?"),
        ("April only, or May too?", "April only, or May too?"),
        ("How do you want to proceed? I can sync now or queue it.", "How do you want to proceed?"),
        ("Would you rather keep the original? If so, I'll restore it.", "Would you rather keep the original?"),
        ("Which plan do you prefer? I’d lean towards the first.", "Which plan do you prefer?"),
        ("Could you describe the error?", "Could you describe the error?"),
        ("Once you approve, I’ll prepare the handover.", "Once you approve, I’ll prepare the handover."),
        ("With your go-ahead, I'll start.", "With your go-ahead, I'll start."),
    ] {
        let mut summary = Summary::capture(input);
        summary.bound();
        assert_eq!(summary.suggestion.as_deref(), Some(request), "{input:?}");
        assert_eq!(summary.text, input);
    }
    for input in [
        "Should I publish? No, I already did.",
        "Should I publish? I’d recommend waiting. I already told the editor.",
        "What is the best file format? I recommend CSV.",
        "The tooltip reads:\nShould I publish? I’d recommend waiting.",
        "What should I use? I recommend JSON, but I already sent CSV.",
        "All done. Want it as a PDF too?",
        "Would you like me to also send a copy? I can email or print it.",
        "Once you approved the draft, I sent it.",
        "Once you approve the prompt, the app opens.",
        "Should I enable it? I recommend waiting unless you need it now.",
        "The old label was `Close; should I save?`",
        "Should I archive this?\n\n```\nI’d recommend waiting.",
    ] {
        assert_eq!(Summary::capture(input).suggestion, None, "{input:?}");
    }
}

#[test]
fn claude_compaction_keeps_the_closing_request_but_limits_its_context() {
    let q = "Should I deploy the preview?";
    let input = serde_json::json!({"hook_event_name":"Stop","session_id":"alpha",
        "last_assistant_message":format!("{}\n\n**{q}**", "長".repeat(20_000))});
    let compact = hooks::compact(&input.to_string()).unwrap();
    assert!(compact.len() < 4500);
    let Some(HookSignal::Summary(summary)) = hooks::signal_from_hook(&compact) else { panic!() };
    assert_eq!(summary.suggestion.as_deref(), Some(q));
    assert_eq!(summary.text.chars().count(), 1200);
    assert!(summary.text.ends_with(q));
    let existing = serde_json::json!({"ridge_summary":{"text":"Original", "decisions":[]}});
    assert_eq!(Summary::from_stop(&existing).unwrap().suggestion, None);
}

#[test]
fn suggestions_are_transient_and_dismissal_is_per_message() {
    let mut inbox = Inbox::default();
    let message = "The build passed. Should I deploy this?";
    let status = claude(message);
    let rows = [row(&status)];
    inbox.sync(&rows);
    let first = view(&inbox, &rows, View::All);
    let card = first.selected_entry().unwrap();
    assert_eq!(cards(&first), 1);
    assert!(card.suggested && card.record.is_none());
    assert_eq!(card.label(), "Suggested decision");
    assert_eq!(card.message, "Should I deploy this?");
    assert_eq!(card.context, "The build passed.");
    assert_eq!(inbox.attention(), 0);
    assert_eq!(ridge::agent::board::waiting_count(&rows), 0);
    assert_eq!(cards(&view(&inbox, &rows, View::Decisions)), 0);
    for width in [260., 320., 390., 460., 1080.] {
        let layout = first.layout(LogicalSize::new(width, 700.), width);
        let rect = layout.items[first.selected.unwrap()];
        let actions = card.actions(rect);
        for action in [Action::Draft, Action::Pin, Action::Dismiss] {
            assert!(actions.iter().any(|(a, _)| *a == action), "{width} {action:?}");
        }
        assert!(actions.iter().all(|(_, r)| r.right() <= rect.right()));
    }
    let pane = card.pane.unwrap();
    let ticket = card.update.unwrap();
    inbox.dismiss_suggestion(pane, ticket);
    inbox.sync(&rows);
    let after = view(&inbox, &rows, View::All);
    let plain = after.selected_entry().unwrap();
    assert!(!plain.suggested);
    assert_eq!(plain.message, message);
    assert_eq!(card.stamp(), plain.stamp());
    assert!(inbox.records().is_empty());
    let rows = [row(&claude(message))];
    inbox.sync(&rows);
    inbox.dismiss_suggestion(pane, ticket);
    assert!(view(&inbox, &rows, View::All).selected_entry().unwrap().suggested);
}

#[test]
fn a_new_turn_retires_even_an_undismissed_suggestion_and_preserves_real_requests() {
    let mut inbox = Inbox::default();
    let mut status = claude("Should I deploy this?");
    inbox.sync(&[row(&status)]);
    assert!(view(&inbox, &[row(&status)], View::All).selected_entry().unwrap().suggested);
    status.on_hook(Instant::now(), HookSignal::Working);
    assert_eq!(cards(&view(&inbox, &[row(&status)], View::All)), 0);
    status.on_interrupt();
    assert!(!view(&inbox, &[row(&status)], View::All).selected_entry().unwrap().suggested);
    status.on_claude_permission(Instant::now(), "Allow?".into(), Some("Bash: echo hi".into()), None);
    let rows = [row(&status)];
    let menu = view(&inbox, &rows, View::All);
    assert_eq!(cards(&menu), 0);
    assert!(matches!(&menu.items[1], ListItem::Row(r) if r.answerable));
    assert_eq!(ridge::agent::board::waiting_count(&rows), 1);
    assert!(inbox.records().is_empty());
}

#[cfg(unix)]
#[test]
fn pinning_a_suggestion_saves_only_the_request_and_resolution_doesnt_revive_it() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut inbox = Inbox::open(home.path());
    let rows = [row(&claude("Private build details. Should I deploy?"))];
    inbox.sync(&rows);
    assert!(Inbox::open(home.path()).records().is_empty());
    let menu = view(&inbox, &rows, View::All);
    let card = menu.selected_entry().unwrap();
    inbox.pin_from(&card.session, &card.title, &card.message, card.pane.zip(card.update));
    let pinned = view(&inbox, &rows, View::All);
    assert_eq!(cards(&pinned), 1);
    assert_eq!(inbox.attention(), 1);
    assert_eq!(pinned.selected_entry().unwrap().context, "Private build details.");
    let reopened = Inbox::open(home.path());
    let record = &reopened.records()[0];
    assert_eq!(record.text, "Should I deploy?");
    assert!(inbox.edit(record.id, record.version, Change::Close, "Later"));
    assert!(!view(&inbox, &rows, View::All).selected_entry().unwrap().suggested);
    assert_eq!(inbox.attention(), 0);
}

#[test]
fn decision_survives_work_and_does_not_take_over_a_permission() {
    let mut status = claude("DECISION: Keep legacy login?");
    let mut inbox = Inbox::default();
    inbox.observe(&row(&status));
    status.on_hook(Instant::now(), HookSignal::Working);
    let menu = view(&inbox, &[row(&status)], View::All);
    assert_eq!(cards(&menu), 1);
    assert!(menu.items.iter().any(|i| matches!(i, ListItem::Header("WORKING"))));
    status.on_claude_permission(Instant::now(), "Allow?".into(), Some("Bash: echo hi".into()), None);
    let menu = view(&inbox, &[row(&status)], View::All);
    assert!(matches!(menu.items[1], ListItem::Row(_)));
    assert!(matches!(&menu.items[2],ListItem::Entry(c) if !c.direct));
    assert_eq!(cards(&view(&inbox, &[], View::Decisions)), 1);
    assert_eq!(cards(&view(&inbox, &[], View::Incidents)), 0);
}

#[test]
fn last_look_changes_only_after_the_card_has_been_drawn() {
    let s = claude("DECISION: Keep legacy login?");
    let mut inbox = Inbox::default();
    let rows = [row(&s)];
    inbox.sync(&rows);
    let first = view(&inbox, &rows, View::All);
    let mut last = LastLook::default();
    last.record(&first, &first.layout(LogicalSize::new(1080., 720.), 900.));
    let mut next = NeedsYouMenu::new(vec![]);
    next.last_look = last;
    next.show_changes(true);
    let items = next.filtered(inbox::items(&rows, &inbox));
    next.set_items(items);
    assert_eq!(cards(&next), 0);
    assert!(inbox.edit(1, 1, Change::Close, "Yes"));
    next.view = View::History;
    let items = next.filtered(inbox::items(&rows, &inbox));
    next.set_items(items);
    assert_eq!(cards(&next), 1);
}

#[test]
fn updates_explain_hidden_cards_and_count_only_the_current_view() {
    let mut status = claude("DECISION: Continue?");
    let mut inbox = Inbox::default();
    inbox.observe(&row(&status));
    let size = LogicalSize::new(1000., 720.);
    let mut menu = NeedsYouMenu::new(vec![]);
    let first = view(&inbox, &[row(&status)], View::All);
    menu.last_look.record(&first, &first.layout(size, size.width));
    menu.show_changes(true);
    let refresh = |menu: &mut NeedsYouMenu, status: &PaneStatus| {
        let items = menu.filtered(inbox::items(&[row(status)], &inbox));
        menu.set_items(items);
        let ListItem::Nav(nav) = &menu.items[0] else { panic!() };
        nav.filter_summary(menu.change_count, size.width)
    };

    let empty = refresh(&mut menu, &status).unwrap();
    assert!(empty.contains("1 unchanged card hidden"));
    assert_eq!(inbox.attention(), 1);
    assert_eq!(menu.selected, None);

    status.on_claude_permission(Instant::now(), "Allow?".into(), None, None);
    let summary = refresh(&mut menu, &status).unwrap();
    assert!(summary.starts_with("Showing 1 of 2"));
    assert!(matches!(menu.items[1], ListItem::Row(_)));
    assert_eq!(cards(&menu), 0);

    menu.view = View::Decisions;
    assert_eq!(refresh(&mut menu, &status).unwrap(), empty);
    menu.show_changes(false);
    assert!(refresh(&mut menu, &status).is_none());
    assert_eq!(cards(&menu), 1);
    assert_eq!(menu.change_count, 0);
}

#[test]
fn update_filter_stays_visible_while_the_header_scrolls_away() {
    let mut inbox = Inbox::default();
    for i in 0..10 {
        inbox.pin("test", "Preview", &format!("Keep version {i}?"));
    }
    let mut menu = view(&inbox, &[], View::All);
    menu.show_changes(true);
    let items = menu.filtered(inbox::items(&[], &inbox));
    menu.set_items(items);
    for width in [320., 390., 910., 1280.] {
        for offset in [4., 40., 165.] {
            menu.offset = offset;
            let layout = menu.layout(LogicalSize::new(width, 350.), width);
            let band = layout.above.unwrap();
            for part in layout.filters(&menu.items).unwrap() {
                assert!(part.y >= band.y && part.y + part.h <= band.y + band.h);
                let (x, y) = part.centre();
                assert!(layout.filter_hit(&menu.items, x, y).is_some());
            }
        }
    }
}

#[test]
fn pinning_never_needs_a_question_mark_or_a_live_reply_socket() {
    let s = claude("Two approaches are possible.");
    let mut inbox = Inbox::default();
    let rows = [row(&s)];
    inbox.sync(&rows);
    assert_eq!(inbox.attention(), 0);
    let menu = view(&inbox, &rows, View::All);
    let card = menu.selected_entry().unwrap();
    assert!(!card.direct);
    inbox.pin(&card.session, &card.title, &card.message);
    inbox.pin(&card.session, &card.title, &card.message);
    assert_eq!(inbox.attention(), 1);
    assert_eq!(cards(&view(&inbox, &rows, View::All)), 1);
    assert_eq!(view(&inbox, &[], View::All).selected_pane(), None);
}

#[test]
fn same_title_never_reattaches_a_closed_decision_to_another_session() {
    let mut inbox = Inbox::default();
    let mut s = claude("DECISION: Continue?");
    inbox.observe(&row(&s));
    s.on_hook(Instant::now(), HookSignal::Ended);
    s.on_hook_from(Instant::now(), Some("beta"), HookSignal::Working);
    assert_eq!(view(&inbox, &[row(&s)], View::Decisions).selected_pane(), None);
    let resumed = claude("Something else.");
    assert_eq!(
        view(&inbox, &[row(&resumed)], View::Decisions).selected_pane(),
        Some(PaneId(5))
    );
    assert_eq!(
        view(&inbox, &[row(&resumed), row(&resumed)], View::Decisions).selected_pane(),
        None
    );
}

#[test]
fn journal_layout_preserves_action_bounds_and_selection_at_different_widths() {
    let s = claude("DECISION: Continue?");
    let mut inbox = Inbox::default();
    inbox.observe(&row(&s));
    inbox.pin("other", "test", "Where?");
    for w in [320., 390., 795., 1120., 1520.] {
        let mut menu = view(&inbox, &[row(&s)], View::All);
        let size = LogicalSize::new(w, 700.);
        let layout = menu.layout(size, w);
        let ListItem::Nav(ref nav) = menu.items[0] else {
            panic!()
        };
        for (_, _, tab) in nav.tabs(layout.items[0]) {
            assert!(tab.right() <= w);
            if let Some([all, _]) = layout.filters(&menu.items) {
                assert!(tab.y >= all.y + all.h || tab.right() <= all.x);
            }
        }
        menu.step(1, size, w);
        let card = menu.selected_entry().unwrap();
        assert_eq!(card.pane, Some(PaneId(5)));
        let rect = layout.items[menu.selected.unwrap()];
        let buttons = card.actions(rect);
        assert!(buttons.iter().any(|(a, _)| *a == Action::Open));
        assert!(buttons.iter().all(|(_, b)| b.right() <= rect.right()));
        let refreshed = menu.filtered(inbox::items(&[row(&s)], &inbox));
        menu.set_items(refreshed);
        assert_eq!(menu.selected_pane(), Some(PaneId(5)));
    }
}

#[test]
fn only_the_matching_acknowledgement_can_record_a_reply_once() {
    let mut inbox = Inbox::default();
    inbox.pin("codex-alpha", "Auth", "Which path?");
    inbox.deliveries.insert(
        7,
        Delivery {
            pane: PaneId(8),
            since: Instant::now(),
            result: None,
            session: "codex-alpha".into(),
            answer: Some((1, 1, "Blue".into())),
        },
    );
    inbox.received(6, PaneId(8), "codex-alpha", true);
    inbox.received(7, PaneId(9), "codex-alpha", true);
    inbox.received(7, PaneId(8), "codex-beta", true);
    assert_eq!(inbox.attention(), 1);
    inbox.received(7, PaneId(8), "codex-alpha", true);
    inbox.received(7, PaneId(8), "codex-alpha", false);
    assert_eq!(inbox.records()[0].outcome.as_deref(), Some("Blue"));
    assert_eq!(inbox.deliveries[&7].result, Some(true));
}

#[cfg(unix)]
#[test]
fn private_history_survives_a_restart_and_does_not_store_the_whole_message() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut inbox = Inbox::open(home.path());
    let s = claude("Confidential context\nDECISION: Continue?");
    inbox.observe(&row(&s));
    assert!(inbox.edit(1, 1, Change::Close, "Keep it"));
    let reopened = Inbox::open(home.path());
    assert_eq!(reopened.records(), inbox.records());
    let root = if cfg!(target_os = "macos") {
        "Library/Application Support/Ridge"
    } else {
        ".local/share/ridge"
    };
    let path = home.path().join(root).join("inbox.json");
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!std::fs::read_to_string(&path).unwrap().contains("Confidential"));
    std::fs::write(&path, "broken").unwrap();
    let mut damaged = Inbox::open(home.path());
    damaged.pin("second", "test", "Test?");
    assert!(damaged.unsaved);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken");
}

#[cfg(unix)]
#[test]
fn incidents_group_only_real_repeats_and_ack_is_separate_from_resolution() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut a = Inbox::open(home.path());
    let mut b = Inbox::open(home.path());
    let mut status = claude("Tests passed");
    for _ in 0..3 {
        status.on_hook(Instant::now(), HookSignal::Failed("timeout".into()));
        for _ in 0..10 {
            a.sync(&[row(&status)]);
        }
    }
    let record = &a.records()[0];
    assert_eq!((record.kind, record.count), (Kind::Incident, 3));
    let version = record.version;
    assert!(a.edit(1, version, Change::Acknowledge, ""));
    assert_eq!(a.attention(), 0);
    b.pin("other", "Title", "Continue?");
    assert!(!b.edit(1, version, Change::Close, "stale"));
    let mut restart = Inbox::open(home.path());
    assert_eq!(restart.records().len(), 2);
    assert!(restart.records()[0].acknowledged.is_some());
    assert!(restart.records()[0].outcome.is_none());
    assert!(restart.edit(1, version + 1, Change::Close, "Resolved"));
    assert_eq!(
        Inbox::open(home.path()).records()[0].outcome.as_deref(),
        Some("Resolved")
    );
}

#[test]
fn a_claude_draft_never_offers_direct_delivery_or_silently_truncates_a_paste() {
    let s = claude("DECISION: Which release?");
    let mut inbox = Inbox::default();
    inbox.observe(&row(&s));
    let menu = view(&inbox, &[row(&s)], View::All);
    let card = menu.selected_entry().unwrap();
    let layout = menu.layout(LogicalSize::new(1200., 720.), 1200.);
    let actions = card.actions(layout.items[1]);
    assert!(actions.iter().any(|(a, _)| *a == Action::Draft));
    assert!(!actions.iter().any(|(a, _)| *a == Action::Reply));
    let mut editor = inbox::Editor::new(card.clone(), Action::Draft);
    assert_eq!(editor.submit_label(), "Copy & open");
    editor.insert("Release 1.");
    editor.insert(&"x".repeat(1200));
    assert!(editor.over_limit);
    assert_eq!(editor.draft, "Release 1.");
}

#[test]
fn reopening_a_decision_keeps_its_previous_answer_in_history() {
    let mut inbox = Inbox::default();
    inbox.pin("one", "First", "Which colour?");
    assert!(inbox.edit(1, 1, Change::Close, "Blue"));
    assert!(inbox.edit(1, 2, Change::Reopen, ""));
    assert_eq!(cards(&view(&inbox, &[], View::History)), 1);
    assert_eq!(cards(&view(&inbox, &[], View::Decisions)), 1);
    assert_eq!(inbox.records()[0].outcome.as_deref(), Some("Blue"));
}

#[cfg(unix)]
#[test]
fn locked_inbox_retries_capture_but_never_repeats_a_codex_delivery() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut inbox = Inbox::open(home.path());
    inbox.pin("codex-alpha", "Release", "Proceed?");
    let path = if cfg!(target_os = "macos") {
        "Library/Application Support/Ridge"
    } else {
        ".local/share/ridge"
    };
    let lock = std::fs::File::open(home.path().join(path).join("inbox.lock")).unwrap();
    lock.lock().unwrap();
    let first = row(&claude("DECISION: first?"));
    inbox.observe(&first);
    inbox.observe(&first);
    inbox.observe(&row(&claude("DECISION: second?")));
    assert!(inbox.unsaved && inbox.deadline().is_some());
    assert_eq!(inbox.records().len(), 1);
    inbox.deliveries.insert(
        9,
        Delivery {
            pane: PaneId(8),
            since: Instant::now(),
            result: None,
            session: "codex-alpha".into(),
            answer: Some((1, 1, "Proceed".into())),
        },
    );
    inbox.received(9, PaneId(8), "codex-alpha", true);
    assert!(inbox.deliveries[&9].recording_failed());
    inbox.deliveries.get_mut(&9).unwrap().since = Instant::now() - std::time::Duration::from_secs(125);
    inbox.sync(&[]);
    let cards = ridge::chrome::inbox::items(&[], &inbox);
    assert!(cards.iter().any(|item| matches!(item, ridge::chrome::needs_you::ListItem::Entry(c)
        if c.record_only && !c.direct && c.background.contains("Sent to Codex"))));
    assert!(inbox.records()[0].outcome.is_none());
    drop(lock);
    inbox.flush(true);
    assert!(!inbox.unsaved && inbox.deadline().is_none());
    inbox.received(9, PaneId(8), "codex-alpha", true);
    assert!(inbox.records()[0].outcome.is_none());
    assert!(inbox.edit(1, 1, Change::Close, "Proceed"));
    inbox.sync(&[]);
    assert!(!inbox.deliveries.contains_key(&9));
    let reopened = Inbox::open(home.path());
    assert_eq!(reopened.records().len(), 3);
    assert_eq!(reopened.attention(), 2);
    assert_eq!(
        reopened.records().first().unwrap().outcome.as_deref(),
        Some("Proceed")
    );
}

#[test]
fn retention_keeps_a_just_answered_old_decision_and_all_pending_questions() {
    let mut inbox = Inbox::default();
    inbox.pin("alpha", "title", "old");
    inbox.pin("alpha", "title", "unanswered");
    for id in 3..=302 {
        inbox.pin("alpha", "title", &format!("question {id}"));
        assert!(inbox.edit(id, 1, Change::Close, "resolved"));
    }
    assert!(inbox.edit(1, 1, Change::Close, "today"));
    assert_eq!(inbox.records().len(), 301);
    assert_eq!(inbox.attention(), 1);
    assert!(
        inbox
            .records()
            .iter()
            .any(|r| r.id == 1 && r.outcome.as_deref() == Some("today"))
    );
    assert!(!inbox.records().iter().any(|r| r.id == 3));
}

#[test]
fn only_top_level_questions_are_decisions() {
    let summary = Summary::capture(
        "**Decision:** Went with Postgres.\n## Open decisions\n- None\n- N/A\n- Which database?\n  - MySQL?\n  - Postgres\n1. **Who owns migration?**\n\n## Notes\n- Also pending?",
    );
    assert_eq!(
        summary.decisions,
        ["Which database?", "Who owns migration?"]
    );
    assert!(
        Summary::capture("**Decision:** Done.\nOpen decisions:\n- N/A?")
            .decisions
            .is_empty()
    );
    assert_eq!(
        Summary::capture("Open decisions:\n  - First?\n    - Option?\n  - Second?").decisions,
        ["First?", "Second?"]
    );
}

#[cfg(unix)]
#[test]
fn failure_stays_on_the_board_until_this_turn_is_saved() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut inbox = Inbox::open(home.path());
    inbox.pin("earlier", "test", "Keep?");
    let dir = if cfg!(target_os = "macos") {
        "Library/Application Support/Ridge"
    } else {
        ".local/share/ridge"
    };
    let lock = std::fs::File::open(home.path().join(dir).join("inbox.lock")).unwrap();
    lock.lock().unwrap();
    let mut s = claude("Done");
    s.on_hook(Instant::now(), HookSignal::Failed("timeout".into()));
    let rows = [row(&s)];
    inbox.sync(&rows);
    assert!(inbox.unsaved);
    assert_eq!(inbox.waiting_count(&rows), 2);
    let visible = view(&inbox, &rows, View::All);
    assert!(
        visible
            .items
            .iter()
            .any(|item| matches!(item,ListItem::Row(r) if r.pane == rows[0].pane))
    );
    drop(lock);
    inbox.flush(true);
    assert_eq!(inbox.waiting_count(&rows), 2);
    assert_eq!(cards(&view(&inbox, &rows, View::Incidents)), 1);
    assert!(
        !view(&inbox, &rows, View::All)
            .items
            .iter()
            .any(|item| matches!(item, ListItem::Row(_)))
    );
    assert!(inbox.edit(2, 1, Change::Acknowledge, ""));
    assert_eq!(inbox.waiting_count(&rows), 1);

    let path = home.path().join(dir).join("inbox.json");
    std::fs::write(&path, b"corrupt").unwrap();
    let mut broken = Inbox::open(home.path());
    broken.sync(&rows);
    assert_eq!(broken.waiting_count(&rows), 1);
    assert_eq!(std::fs::read(path).unwrap(), b"corrupt");
}

#[test]
fn acknowledged_failures_resurface_and_only_repeat_events_preserve_a_draft() {
    let mut log = Inbox::default();
    let mut status = claude("Done");
    let mut fail = |log: &mut Inbox| {
        status.on_hook(Instant::now(), HookSignal::Failed("timeout".into()));
        let rows = [row(&status)];
        log.sync(&rows);
        assert_eq!(log.waiting_count(&rows), 1);
        rows
    };
    fail(&mut log);
    let rows = fail(&mut log);
    assert!(log.edit(1, 1, Change::Acknowledge, ""));
    assert_eq!(log.waiting_count(&rows), 0);
    let v = log.records()[0].version;
    fail(&mut log);
    assert_eq!(log.records()[0].count, 3);
    assert!(!log.edit(1, 1, Change::Close, "stale"));
    let rows = fail(&mut log);
    assert!(log.edit(1, v, Change::Close, "Recovered"));
    assert_eq!(log.waiting_count(&rows), 0);
    assert!(!log.edit(1, v, Change::Close, "stale"));
    fail(&mut log);
    assert_eq!(log.records().len(), 2);
}

#[test]
fn an_empty_failure_still_has_an_incident() {
    let mut s = claude("Done");
    s.on_hook(Instant::now(), HookSignal::Failed("  ".into()));
    let mut log = Inbox::default();
    let rows = [row(&s)];
    log.sync(&rows);
    assert_eq!(log.waiting_count(&rows), 1);
    assert_eq!(log.records()[0].text, "Failed without a message");
}

#[test]
fn dismissing_a_decision_leaves_a_reopenable_history_entry() {
    use ridge::chrome::strip::Rect;
    let mut log = Inbox::default();
    log.pin("alpha", "test", "Unneeded?");
    let menu = view(&log, &[], View::Decisions);
    let card = menu
        .items
        .iter()
        .find_map(|item| match item {
            ListItem::Entry(c) => Some(c),
            _ => None,
        })
        .unwrap();
    for w in [240.0, 450.0] {
        assert!(
            card.actions(Rect {
                x: 0.0,
                y: 0.0,
                w,
                h: 240.0
            })
            .iter()
            .any(|(a, _)| *a == Action::Dismiss)
        );
    }
    assert!(log.edit(1, 1, Change::Dismiss, ""));
    assert_eq!(log.attention(), 0);
    assert_eq!(cards(&view(&log, &[], View::History)), 1);
    assert!(log.records()[0].dismissed());
    assert!(log.edit(1, 2, Change::Reopen, ""));
    assert_eq!(log.attention(), 1);
}
