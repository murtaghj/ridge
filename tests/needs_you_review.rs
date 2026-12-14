
use ridge::agent::board::AgentRow;
use ridge::agent::hooks::Answer;
use ridge::agent::status::{Mark, Status};
use ridge::chrome::needs_you::{ListHit, ListItem, ListMetrics, NeedsYouMenu, list_hit, list_items, row_parts};
use ridge::pane::PaneId;
use std::time::Instant;
use winit::dpi::LogicalSize;
use winit::window::WindowId;

fn request(id: u64) -> AgentRow {
    AgentRow {
        pane: PaneId(id),
        window: WindowId::from(1),
        title: format!("Project {id}"),
        task: None,
        status: Status::Waiting,
        provider: None,
        request: None,
        lines: None,
        source: Default::default(),
        waiting_since: Some(Instant::now()),
        mark: Mark::Asking,
        ask: Some("Run the tests?".to_owned()),
        answerable: true,
        detail: Some("Bash: cargo test".to_owned()),
        always: None,
        hour: false,
        choices: vec![],
        policy: Default::default(), ticked: None,
        usage: None,
        usage_high: false,
        granted: None,
        team: None,
    }
}

#[test]
fn scrolling_cannot_leave_an_offscreen_approval_target() {
    let rows = (1..=10).map(request).collect::<Vec<_>>();
    let mut menu = NeedsYouMenu::new(list_items(&rows));
    let size = LogicalSize::new(1200.0, 640.0);
    scroll_to_card(&mut menu, size, 4);
    let visible = visible(&menu, size);
    assert!(!visible.is_empty());
    assert!(
        !visible.contains(&PaneId(1)),
        "The first request should have scrolled out of view"
    );
    // Ignoring the shortcut or acting on a visible selection both satisfy this check.
    if let Some(ListHit::Answer(id, _)) = menu.key_answer("a", size, 1100.0) {
        assert!(
            visible.contains(&id),
            "Shortcut targeted {id:?} while only {visible:?} were visible"
        );
    }
}

#[test]
fn a_replacement_question_in_the_same_tab_starts_without_the_old_draft() {
    let question = |text: &str| AgentRow {
        ask: Some(text.to_owned()),
        choices: vec!["One".to_owned(), "Two".to_owned()],
        answerable: false,
        ..request(1)
    };
    let mut menu = NeedsYouMenu::new(list_items(&[question("Which project?")]));
    menu.start_typing(PaneId(1));
    menu.type_text("Project Three");
    menu.set_items(list_items(&[question("Which test suite?")]));
    assert_eq!(
        menu.typed(),
        None,
        "The previous draft should no longer be sendable"
    );
}


fn open_menu(count: u64) -> (NeedsYouMenu, LogicalSize<f32>) {
    let rows = (1..=count).map(request).collect::<Vec<_>>();
    (NeedsYouMenu::new(list_items(&rows)), LogicalSize::new(1200.0, 640.0))
}

/// Scroll by the point until the `n`th request's card is at the top of the
/// list, under the line saying what is above: the heading and the cards
/// before it are wholly out of view.
fn scroll_to_card(menu: &mut NeedsYouMenu, size: LogicalSize<f32>, n: usize) {
    let top = menu.layout(LogicalSize::new(size.width, 5000.0), 1100.0);
    let offset = top.items[n].y - top.viewport.y - ListMetrics::LINE_H;
    menu.scroll(offset, size, 1100.0);
}

#[test]
fn full_width_decisions_reflow_and_keep_their_targets() {
    let (mut menu, _) = open_menu(3);
    let size = LogicalSize::new(1280.0, 810.0);
    let layout = menu.layout(size, 1260.0);
    assert_eq!((layout.panel.x, layout.panel.w), (0.0, size.width));
    assert_eq!(layout.panel.y, ridge::chrome::strip::StripMetrics::HEIGHT);
    assert_eq!(layout.panel.y + layout.panel.h, size.height);
    let (left, right, last) = (layout.items[1], layout.items[2], layout.items[3]);
    assert_eq!((left.y, left.h, left.w), (right.y, right.h, right.w));
    assert!(left.right() < right.x && left.w > 500.0);
    assert!(last.y > left.y + left.h && last.w > 2.0 * left.w);
    assert_eq!(list_hit(&layout, &menu.items, left.right() + 1.0, left.y + 10.0), None);
    for i in 1..=3 {
        let (x, y) = layout.buttons[i].unwrap().allow.centre();
        assert_eq!(list_hit(&layout, &menu.items, x, y), Some(ListHit::Answer(PaneId(i as u64), Answer::Allow)));
        assert_eq!(list_hit(&layout, &menu.items, x, layout.items[i].y + 10.0), Some(ListHit::Jump(PaneId(i as u64))));
    }
    menu.step(1, size, size.width);
    let small = LogicalSize::new(620.0, 810.0);
    menu.clamp_to_view(small, small.width);
    let layout = menu.layout(small, small.width);
    assert!(layout.items[1].y + layout.items[1].h < layout.items[2].y);
    assert_eq!(menu.key_answer("d", small, small.width), Some(ListHit::Answer(PaneId(2), Answer::Deny)));
}

#[test]
fn paired_cards_align_actions_and_do_not_split_a_tall_question_across_scroll_stops() {
    let longer = AgentRow { detail: Some("test ".repeat(25)), ..request(2) };
    let menu = NeedsYouMenu::new(list_items(&[request(1), longer]));
    let layout = menu.layout(LogicalSize::new(1280.0, 810.0), 1270.0);
    assert_eq!(layout.buttons[1].unwrap().allow.y, layout.buttons[2].unwrap().allow.y);
    let tall = AgentRow { answerable: false, choices: vec!["test ".repeat(80); 5], ..request(1) };
    let mut menu = NeedsYouMenu::new(list_items(&[tall, request(2)]));
    let size = LogicalSize::new(1280.0, 410.0);
    let layout = menu.layout(size, size.width);
    assert!(layout.items[1].w > 1000.0);
    for _ in 0..20 {
        menu.step(1, size, size.width);
        if menu.selected_pane() == Some(PaneId(2)) { break; }
    }
    assert_eq!(menu.key_answer("a", size, size.width), Some(ListHit::Answer(PaneId(2), Answer::Allow)));
}

/// The requests the person can see: a card counts when its title line, or
/// one of its buttons, is wholly inside the list (not a sliver of it).
fn visible(menu: &NeedsYouMenu, size: LogicalSize<f32>) -> Vec<PaneId> {
    let layout = menu.layout(size, 1100.0);
    let v = layout.viewport;
    let whole = |y: f32, h: f32| y >= v.y - 0.01 && y + h <= v.y + v.h + 0.01;
    menu.items
        .iter()
        .skip(layout.first)
        .zip(&layout.items)
        .zip(&layout.buttons)
        .filter_map(|((it, card), buttons)| {
            let ListItem::Row(r) = it else { return None };
            let title = row_parts(*card, r).title_cy - ListMetrics::TITLE_H / 2.0;
            let button = buttons.is_some_and(|b| whole(b.allow.y, b.allow.h));
            (whole(title, ListMetrics::TITLE_H) || button).then_some(r.pane)
        })
        .collect()
}

#[test]
fn scrolling_moves_the_selection_to_the_first_visible_row() {
    let (mut menu, size) = open_menu(10);
    scroll_to_card(&mut menu, size, 5);
    assert_eq!(visible(&menu, size).first(), Some(&PaneId(5)));
    assert_eq!(menu.selected_pane(), Some(PaneId(5)));
    assert_eq!(menu.key_answer("a", size, 1100.0), Some(ListHit::Answer(PaneId(5), Answer::Allow)));
}

#[test]
fn a_refresh_after_scrolling_cannot_select_a_hidden_row() {
    let (mut menu, size) = open_menu(10);
    scroll_to_card(&mut menu, size, 5);
    // The selected pane is answered and drops off the board.
    let rows = (1..=10).filter(|&i| i != 5).map(request).collect::<Vec<_>>();
    menu.set_items(list_items(&rows));
    menu.clamp_to_view(size, 1100.0);
    let shown = visible(&menu, size);
    assert!(shown.contains(&menu.selected_pane().expect("a visible row is selected")));
    assert!(!shown.contains(&PaneId(1)));
}

#[test]
fn a_smaller_window_cannot_leave_the_selection_below_the_fold() {
    let (mut menu, size) = open_menu(10);
    menu.move_selection(2);
    menu.reveal(size, 1100.0);
    let small = LogicalSize::new(1200.0, 300.0);
    menu.clamp_to_view(small, 1100.0);
    let shown = visible(&menu, small);
    assert!(shown.contains(&menu.selected_pane().expect("a visible row is selected")));
}

#[test]
fn scrolling_a_question_out_of_view_ends_the_typing() {
    let (mut menu, size) = open_menu(10);
    menu.start_typing(PaneId(1));
    menu.type_text("hello");
    scroll_to_card(&mut menu, size, 4);
    assert_eq!(menu.typed(), None);
}

#[test]
fn scrolling_back_selects_a_visible_row_when_none_was() {
    let (mut menu, size) = open_menu(10);
    menu.selected = None;
    menu.clamp_to_view(size, 1100.0);
    assert_eq!(menu.selected_pane(), Some(PaneId(1)));
}

fn permission_menu() -> NeedsYouMenu {
    let row = AgentRow { always: Some("Bash(cargo test)".into()), hour: true, ..request(1) };
    NeedsYouMenu::new(list_items(&[row]))
}

#[test]
fn permission_buttons_wrap_and_stay_clickable_on_a_narrow_card() {
    let menu = permission_menu();
    let size = LogicalSize::new(320.0, 410.0);
    let layout = menu.layout(size, size.width);
    let b = layout.buttons[1].unwrap();
    let card = layout.items[1];
    assert!(b.deny.y > b.allow.y);
    for (rect, key, answer) in [
        (b.allow, "a", Answer::Allow),
        (b.hour.unwrap(), "h", Answer::ForNow),
        (b.always.unwrap(), "s", Answer::Always),
        (b.deny, "d", Answer::Deny),
    ] {
        assert!(rect.right() <= card.right() - ListMetrics::TEXT_RIGHT);
        assert!(rect.y + rect.h <= card.y + card.h - ListMetrics::CARD_BOTTOM);
        let (x, y) = rect.centre();
        let expected = Some(ListHit::Answer(PaneId(1), answer));
        assert_eq!(menu.key_answer(key, size, size.width), expected);
        assert_eq!(list_hit(&layout, &menu.items, x, y), expected);
    }
}

#[test]
fn a_horizontally_clipped_button_ignores_both_shortcuts_and_clicks() {
    let menu = permission_menu();
    let size = LogicalSize::new(146.0, 720.0);
    let layout = menu.layout(size, size.width);
    let b = layout.buttons[1].unwrap();
    let always = b.always.unwrap();
    assert!(always.right() > layout.viewport.right());
    assert_eq!(menu.key_answer("s", size, size.width), None);
    assert_eq!(list_hit(&layout, &menu.items, always.x + 1.0, always.y + 1.0), None);
    assert_eq!(menu.key_answer("a", size, size.width), Some(ListHit::Answer(PaneId(1), Answer::Allow)));
}

#[test]
fn clicking_a_sliver_cannot_answer_or_jump_even_when_the_title_is_visible() {
    let (menu, size) = open_menu(1);
    let mut layout = menu.layout(size, size.width);
    let b = layout.buttons[1].unwrap().allow;
    layout.viewport.h = b.y - layout.viewport.y + 2.0;
    assert_eq!(list_hit(&layout, &menu.items, b.x + 1.0, b.y + 1.0), None);
    let card = layout.items[1];
    layout.viewport.h = card.y - layout.viewport.y + 2.0;
    assert_eq!(list_hit(&layout, &menu.items, card.x + 1.0, card.y + 1.0), None);
}

#[test]
fn a_scrolled_permission_sliver_is_inert_at_the_top_too() {
    let (mut menu, _) = open_menu(6);
    let size = LogicalSize::new(1002.0, 427.0);
    let start = menu.layout(size, size.width);
    let allow = start.buttons[1].unwrap().allow;
    menu.scroll(allow.y + allow.h - start.viewport.y - ListMetrics::LINE_H - 3.0, size, size.width);
    let layout = menu.layout(size, size.width);
    let allow = layout.buttons[1 - layout.first].unwrap().allow;
    assert_eq!(allow.y + allow.h - layout.viewport.y, 3.0);
    assert_ne!(menu.selected_pane(), Some(PaneId(1)));
    assert_eq!(list_hit(&layout, &menu.items, allow.x + 1.0, layout.viewport.y + 1.0), None);
}

#[test]
fn a_partly_visible_choice_or_other_cannot_be_clicked() {
    let row = AgentRow { answerable: false, choices: vec!["Yes".into()], ..request(1) };
    let menu = NeedsYouMenu::new(list_items(&[row]));
    let mut layout = menu.layout(LogicalSize::new(760.0, 640.0), 700.0);
    assert_eq!(layout.choices[1].len(), 2);
    for button in &layout.choices[1] {
        layout.viewport.h = button.y - layout.viewport.y + 2.0;
        assert_eq!(list_hit(&layout, &menu.items, button.x + 1.0, button.y + 1.0), None);
    }
}

#[test]
fn identical_cards_share_layout_and_keep_it_when_the_list_reorders() {
    use ridge::chrome::card_text::prepare;
    use ridge::render::glyphs::GlyphCache;
    use std::sync::Arc;
    let cache = GlyphCache::new(13.0, 2.0);
    let mut first = list_items(&[request(1), request(2)]);
    prepare(&mut first, &[], 320.0, 2.0, &cache);
    let lines = |items: &[ListItem], i: usize| match &items[i] {
        ListItem::Row(row) => row.lines.clone().unwrap(),
        _ => panic!(),
    };
    let original = lines(&first, 1);
    assert!(Arc::ptr_eq(&original, &lines(&first, 2)));
    let updated = AgentRow { detail: Some("A different command".into()), ..request(2) };
    let mut next = list_items(&[updated, request(1)]);
    prepare(&mut next, &first, 320.0, 2.0, &cache);
    assert!(!Arc::ptr_eq(&original, &lines(&next, 1)));
    assert!(Arc::ptr_eq(&original, &lines(&next, 2)));
    let mut resized = next.clone();
    prepare(&mut resized, &next, 430.0, 2.0, &cache);
    assert!(!Arc::ptr_eq(&original, &lines(&resized, 2)));
}

#[test]
fn thirty_waiting_agents_can_all_be_answered_by_keyboard_in_a_short_window() {
    use ridge::agent::usage::{Meter, PlanView};
    use ridge::chrome::needs_you::with_plan;
    use ridge::render::glyphs::GlyphCache;
    use std::collections::HashSet;
    let cache = GlyphCache::new(13.0, 2.0);
    let rows = (1..=30).map(|id| AgentRow {
        ask: Some("Which environment should I use? ".repeat(10)),
        answerable: false,
        choices: vec!["長い質問の選択肢😀".repeat(12); 4],
        ..request(id)
    }).collect::<Vec<_>>();
    let meters = vec![
        Meter { label: "5-hour", used_pct: 74.0, note: None },
        Meter { label: "Week", used_pct: 2.0, note: None },
    ];
    let mut items = list_items(&rows);
    ridge::chrome::card_text::prepare(&mut items, &[], 460.0, 2.0, &cache);
    for h in [300.0, 350.0, 400.0, 450.0] {
        for plan in [None, Some(PlanView::Limits(meters.clone()))] {
            let size = LogicalSize::new(1000.0, h);
            let mut menu = NeedsYouMenu::opened(with_plan(items.clone(), plan), size, size.width);
            let mut reached = HashSet::new();
            for _ in 0..350 {
                if let Some(pane) = menu.selected_pane() {
                    for key in ["1", "2", "3", "4", "5"] {
                        if menu.key_answer(key, size, size.width).is_some() {
                            reached.insert((pane, key));
                        }
                    }
                }
                let before = (menu.selected, menu.offset);
                menu.step(1, size, size.width);
                if before == (menu.selected, menu.offset) { break; }
                assert!(menu.offset >= before.1);
            }
            assert_eq!(reached.len(), 150, "height {h}");
            for _ in 0..350 {
                let before = menu.offset;
                menu.step(-1, size, size.width);
                assert!(menu.offset <= before);
                if menu.offset == 0.0 { break; }
            }
            assert_eq!(menu.offset, 0.0);
        }
    }
}

#[test]
fn both_agent_names_survive_when_the_tabs_show_the_same_task() {
    use ridge::agent::status::PaneStatus;
    use ridge::chrome::needs_you::headline;
    let task = "Check the checkout";
    for (program, label) in [("claude", "Claude Code"), ("codex", "Codex")] {
        let mut status = PaneStatus::default();
        status.set_agent(Some(program.into()));
        status.on_permission_request(Instant::now(), "Run this?".into(), None);
        let mut row = AgentRow::from_status(PaneId(1), WindowId::from(1), format!("{task} — api"), &status, Instant::now());
        row.task = Some(task.into());
        assert_eq!(headline(&row), (task.into(), Some(format!("{label} — api"))));
        row.title = "Backend review".into();
        assert_eq!(headline(&row), (task.into(), Some(format!("{label} — Backend review"))));
        row.task = None;
        assert_eq!(headline(&row), ("Backend review".into(), Some(label.into())));
    }
}
