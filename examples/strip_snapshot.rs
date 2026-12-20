//! Render the tab strip offscreen and write a PNG, without opening a
//! window (works with the screen locked, and in CI).
//!
//!     cargo run --release --example strip_snapshot -- out.png [width] [tabs] [hover] [card]
//!
//! `hover` is a tab index (its close button is shown hovered), `cup`, `count`, `plus` or
//! `-`. `card` adds the close-confirmation card and a taller window.
//! `working` as the last argument shows agents working in the strip alone.
//! `RIDGE_SNAPSHOT_TIP=tab:N|count|cup` shows that thing's tooltip.
//! `RIDGE_SNAPSHOT_BUDGET=1` adds a simulated Claude monthly budget to the agents view.
//! `RIDGE_SNAPSHOT_INBOX=all|approval|editor|decisions|incidents|suggestions|matches|related|connections|shared` shows the agent inbox.
//! `RIDGE_SNAPSHOT_WAITING=N` sets the badge count. `RIDGE_SNAPSHOT_PINNED=1` pins the cup.

#[cfg(unix)]
#[path = "fixtures/memory.rs"]
mod memory;

use std::fs::File;
use std::io::BufWriter;

use ridge::chrome::confirm::{CloseScope, ConfirmCard, card_layout};
use ridge::chrome::draw::{StripView, draw_card};
use ridge::chrome::strip::{Platform, StripHit, StripMetrics, layout_strip};
use ridge::procinfo::TabTitle;
use ridge::render::cells::{Frame, RectInstance, RectShape};
use ridge::render::glyphs::GlyphCache;
use ridge::render::gpu::{GpuContext, OFFSCREEN_FORMAT, Pipelines};
use ridge::theme::Theme;

const SCALE: f32 = 2.0;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = args.first().map_or("strip.png", String::as_str);
    let width: f32 = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(1152.0);
    let n: usize = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(4);
    let hovered = match args.get(3).map(String::as_str) {
        Some("cup") => Some(StripHit::KeepAwake),
        Some("count") => Some(StripHit::NeedsYou),
        Some("plus") => Some(StripHit::Plus),
        Some("-") => None,
        Some(i) => i.parse().ok().map(StripHit::Close),
        None => None,
    };
    // `agents` as the last argument: every icon state, one per tab.
    let agents = args.last().is_some_and(|a| a == "agents");
    let working = args.last().is_some_and(|a| a == "working");
    let mixed = agents && std::env::var("RIDGE_SNAPSHOT_ASK").as_deref() == Ok("codex");
    let inbox_fixture = agents && std::env::var_os("RIDGE_SNAPSHOT_INBOX").is_some();
    let fixture = std::env::var("RIDGE_SNAPSHOT_INBOX").unwrap_or_default();
    let memory_fixture = agents && matches!(fixture.as_str(), "matches" | "related" | "connections");
    let suggestions = memory_fixture || agents && fixture == "suggestions";
    let names: &[(&str, &str)] = if memory_fixture {
        &[("codex","release"), ("claude","payments")]
    } else if suggestions {
        &[("codex", "release"), ("claude", "layout")]
    } else if fixture == "shared" {
        &[("claude", "ridge"), ("codex", "src"), ("codex", "docs")]
    } else if inbox_fixture {
        &[("claude","auth"), ("codex","payments"), ("codex","api"), ("claude","ridge")]
    } else if mixed {
        &[("claude", "login"), ("codex", "ridge"), ("codex", "api"), ("claude", "ridge")]
    } else if working {
        &[("claude", "ridge"), ("codex", "api"), ("opencode", "infra"), ("gemini", "web")]
    } else if agents {
        &[("claude", "ridge"), ("codex", "api"), ("opencode", "infra"), ("gemini", "web"), ("aider", "docs"), ("claude", "login"), ("codex", "signup"), ("zsh", "~")]
    } else {
        &[("claude", "ridge"), ("codex", "api"), ("zsh", "~"), ("nvim", "dotfiles"), ("cargo", "ridge")]
    };
    // RIDGE_SNAPSHOT_NUMBERED: titles that differ only in a number
    // (`Agent 07 — ridge`), as many agents in one project look.
    // RIDGE_SNAPSHOT_SHELL=k: tab k a shell (`zsh — ~/x`) among them.
    // RIDGE_SNAPSHOT_FOLDERS: the second half of them in `web`.
    let numbered = std::env::var_os("RIDGE_SNAPSHOT_NUMBERED").is_some();
    let shell: Option<usize> = std::env::var("RIDGE_SNAPSHOT_SHELL").ok().and_then(|k| k.parse().ok());
    let folders = std::env::var_os("RIDGE_SNAPSHOT_FOLDERS").is_some();
    let titles: Vec<TabTitle> = (0..n)
        .map(|i| {
            if shell == Some(i) {
                return TabTitle { program: "zsh".into(), folder: "~/x".into() };
            }
            if numbered {
                let folder = if folders && i >= n / 2 { "web" } else { "ridge" };
                return TabTitle { program: format!("Agent {:02}", i + 1), folder: folder.into() };
            }
            let (p, f) = names[i % names.len()];
            TabTitle { program: p.into(), folder: f.into() }
        })
        .collect();
    // RIDGE_SNAPSHOT_ACTIVE=k: the tab you are in (the first by default).
    let active: usize = std::env::var("RIDGE_SNAPSHOT_ACTIVE").ok().and_then(|a| a.parse().ok()).filter(|&a| a < n).unwrap_or(0);

    let theme = Theme::dark();
    let with_card = args.get(4).is_some_and(|a| a == "card");
    let height = StripMetrics::HEIGHT + if std::env::var_os("RIDGE_SNAPSHOT_HISTORY").is_some() { 400.0 } else if std::env::var_os("RIDGE_SNAPSHOT_POPUP").is_some() { 220.0 } else if agents { std::env::var("RIDGE_SNAPSHOT_H").ok().and_then(|h| h.parse().ok()).unwrap_or(740.0) } else if with_card { 320.0 } else { 60.0 };
    let mut cache = GlyphCache::new(13.0, SCALE);
    let hovered_tab = match hovered {
        Some(StripHit::Close(i)) => Some(i),
        _ => None,
    };
    // RIDGE_SNAPSHOT_TEAM=open|folded: tabs 0-3 as a lead and three members.
    use ridge::chrome::strip::{Dot, TeamMark};
    let team = std::env::var("RIDGE_SNAPSHOT_TEAM").ok();
    let folded = team.as_deref() == Some("folded");
    let marks: Vec<TeamMark> = if team.is_some() {
        vec![TeamMark::Lead { members: vec![Dot::Done, Dot::Waiting, Dot::Working], folded, hue: 0 }, TeamMark::Member, TeamMark::Member, TeamMark::Member]
    } else {
        Vec::new()
    };
    let hidden = if folded { 0b1110 } else { 0 };
    let waiting = std::env::var("RIDGE_SNAPSHOT_WAITING").ok().and_then(|n| n.parse().ok()).unwrap_or(if fixture == "shared" { 1 } else if agents && !suggestions { 2 } else { 0 });
    let platform = if std::env::var("RIDGE_SNAPSHOT_LINUX").is_ok() { Platform::Linux } else { Platform::current() };
    let layout = layout_strip(width, n, active, hovered_tab, platform, ridge::chrome::strip::StripExtras { fullscreen: false, waiting, hidden, hidden_tail: vec![], pills: { let mut p = ridge::chrome::strip::Pills::default(); if let Some(m) = marks.first() { p.push(0, ridge::chrome::strip::chip_width(m)); } p } });
    use ridge::chrome::draw::{TabIcon, tab_icon};
    use ridge::render::icons::Icon;
    use ridge::agent::status::{Mark, Status};
    let icons: Vec<TabIcon> = if inbox_fixture {
        (0..n).map(|i| {
            let (state, mark) = match i {
                0 if fixture == "shared" => (Status::Waiting, Mark::Asking),
                _ if fixture == "shared" => (Status::Working, Mark::Asking),
                _ if suggestions => (Status::Waiting, Mark::Done),
                1 => (Status::Waiting, Mark::Failed),
                3 => (Status::Working, Mark::Asking),
                _ => (Status::Waiting, Mark::Done),
            };
            tab_icon(state, mark, Some(names[i % names.len()].0), 2)
        }).collect()
    } else if mixed {
        let states = [
            (Status::Waiting, Mark::Asking), (Status::Waiting, Mark::Asking),
            (Status::Waiting, Mark::Done), (Status::Working, Mark::Asking),
        ];
        (0..n).map(|i| {
            let (status, mark) = states[i % states.len()];
            tab_icon(status, mark, Some(names[i % names.len()].0), 2)
        }).collect()
    } else if working {
        (0..n).map(|i| tab_icon(Status::Working, Mark::Asking, Some(names[i % names.len()].0), 2)).collect()
    } else if agents {
        let all = [
            TabIcon::Agent(Icon::Claude),
            tab_icon(Status::Waiting, Mark::Done, Some("codex"), 0),
            tab_icon(Status::Waiting, Mark::Asking, Some("opencode"), 0),
            TabIcon::Agent(Icon::Gemini),
            TabIcon::Agent(Icon::Ring),
            TabIcon::Working { glyph: Some(Icon::Claude), frame: 2 },
            tab_icon(Status::Waiting, Mark::Failed, Some("codex"), 0),
            TabIcon::Prompt,
        ];
        (0..titles.len()).map(|i| all[i % all.len()]).collect()
    } else {
        vec![TabIcon::Prompt; titles.len()]
    };
    let layout_x = layout.tabs[0].rect.x;
    let standalone = std::env::var_os("RIDGE_SNAPSHOT_STANDALONE").is_some();
    let view = StripView { standalone: &[false, standalone], titles: &titles, active, hovered, dragging: std::env::var("RIDGE_SNAPSHOT_DRAG").ok().and_then(|x| x.parse().ok()).map(|x| (0, x)), icons: &icons, awake: if std::env::var("RIDGE_SNAPSHOT_PINNED").is_ok() { ridge::chrome::draw::AwakeIcon::Pinned } else if agents || working { ridge::chrome::draw::AwakeIcon::Holding } else { Default::default() }, native_spinners: false, needs_you_open: agents, context: if team.is_some() { &[] } else if mixed { &[Some(86), Some(32), Some(43), Some(31)] } else { &[Some(86), Some(31), None] }, teams: &marks };
    let mut chrome = Frame::default();
    let mut lifted = Frame::default();
    ridge::chrome::draw::draw_strip_layers(&view, &layout, SCALE, &mut cache, &mut Default::default(), &mut chrome, &mut lifted);
    // The terminal area below the strip, as the window draws it.
    let terminal = Frame {
        rects: vec![RectInstance::shaped(
            0.0,
            StripMetrics::HEIGHT * SCALE,
            width * SCALE,
            (height - StripMetrics::HEIGHT) * SCALE,
            theme.background,
            RectShape::Plain,
            0.0,
        )],
        glyphs: vec![],
        images: vec![],
        clip: None,
    };

    let mut card = Frame::default();
    // The needs-you list: its panel, then its cards cut to the list.
    let (mut list, mut cards) = (Frame::default(), Frame::default());
    if with_card {
        // `RIDGE_SNAPSHOT_CARD=installed|failed` shows the add-on notices.
        let confirm = match std::env::var("RIDGE_SNAPSHOT_CARD").as_deref() {
            Ok("share") => ridge::chrome::confirm::share_card(ridge::pane::PaneId(1), n),
            Ok("recovery") => ConfirmCard {
                scope: CloseScope::SessionNotice { history: true },
                programs: vec!["Couldn’t read the last session".into(), "Ridge saved a recovery folder in\n~/.config/ridge with the original files.".into()],
            },
            Ok("installed") => ConfirmCard { scope: CloseScope::AddonInstalled, programs: vec![] },
            Ok("failed") => ConfirmCard {
                scope: CloseScope::AddonFailed,
                programs: vec!["/Users/you/.claude/settings.json isn't valid JSON (expected value at line 3); not changed".into()],
            },
            _ => ConfirmCard { scope: CloseScope::Window, programs: vec!["claude".into(), "codex".into()] },
        };
        let size = winit::dpi::LogicalSize::new(width, height);
        let (confirm, layout) = if confirm.scope.needs_full_review() {
            ridge::chrome::confirm::command_view(&confirm, size, &cache, SCALE)
                .expect("use a wider viewport for the full request")
        } else {
            (confirm, card_layout(size))
        };
        draw_card(&confirm, &layout, SCALE, &mut cache, &mut card);
    }

    if agents {
        // The needs-you list, open under the count.
        use ridge::agent::board::AgentRow;
        use ridge::agent::status::Status;
        use ridge::chrome::needs_you::{NeedsYouMenu, list_items};
        let now = std::time::Instant::now();
        let row = |pane: u64, title: &str, task: &str, status, mins: u64, ask: Option<&str>| AgentRow {
            team: (std::env::var_os("RIDGE_SNAPSHOT_LIST_TEAM").is_some() && pane <= 3).then(|| ridge::agent::board::Team { lead: ridge::pane::PaneId(2), name: "Checkout lead".into(), size: 2, hue: 0 }),
            pane: ridge::pane::PaneId(pane),
            window: winit::window::WindowId::from(1),
            title: title.into(),
            task: Some(task.into()),
            status,
            provider: ridge::agent::Provider::named(title.split(" — ").next().unwrap_or(title)),
            request: None,
            lines: None,
            source: Default::default(),
            waiting_since: ask.map(|_| now - std::time::Duration::from_secs(mins * 60)),
            ask: ask.map(str::to_string),
            answerable: ask.is_some_and(|a| a.starts_with("Allow")),
            policy: Default::default(),
            ticked: (std::env::var_os("RIDGE_SNAPSHOT_TICK").is_some() && ask.is_some_and(|a| a.ends_with("them?"))).then(|| vec![true, false, true, false]),
            mark: Default::default(),
            choices: if ask.is_some_and(|a| a.ends_with("them?")) { vec!["Move both to Bin (Recommended)".to_string(), "Delete both permanently".into(), "Move them to Archives".into(), "Leave them alone".into()] } else { Vec::new() },
            always: ask.filter(|a| a.starts_with("Allow")).map(|_| "Bash(npm test *)".to_string()),
            hour: ask.is_some_and(|a| a.starts_with("Allow")),
            usage: Some(if pane == 1 { "ctx 86%" } else { "ctx 31%" }.to_string()),
            usage_high: pane == 1,
            granted: None,
            detail: ask.filter(|a| a.starts_with("Allow")).map(|_| "Bash: npm test -- login".to_string()),
        };
        let rows = [
            row(1, "claude — login", "Fix the login redirect", Status::Waiting, 6, Some("Allow this command in Claude?")),
            row(2, "claude — desktop", "Tidy the desktop", Status::Waiting, 2, Some("There are two leftover folders on your Desktop: a duplicate of a zip already in Archives, and about 70 leftover files from a web page saved in 2023. What should I do with them?")),
            AgentRow { mark: ridge::agent::status::Mark::Done, ..row(4, "codex — api", "Add signup tests", Status::Waiting, 1, Some("Finished")) },
            AgentRow { mark: ridge::agent::status::Mark::Failed, ..row(5, "claude — infra", "Migrate the database", Status::Waiting, 3, Some("Rate limit reached")) },
            row(3, "claude — ridge", "Refactor the strip", Status::Working, 0, None),
        ];
        // Exercise a single answer card at narrow widths without a live agent.
        let rows = match std::env::var("RIDGE_SNAPSHOT_ASK").as_deref() {
            Ok("failed") => vec![AgentRow {
                mark: ridge::agent::status::Mark::Failed,
                ..row(1, "zsh — web", "Preview changes", Status::Waiting, 0, Some("Answer not delivered. The script stopped waiting. Your answer was “Staging”."))
            }],
            Ok("review" | "options") => vec![AgentRow {
                choices: ["staging", "production"].map(|env| format!("{}Target {env}. {}", "Build the preview. ".repeat(8), "Run checks. ".repeat(22))).to_vec(),
                ..row(1, "zsh — web", "Preview changes", Status::Waiting, 0, Some("Where should I run the preview?"))
            }],
            Ok("wide") => vec![AgentRow {
                choices: vec!["W".repeat(54), "日本語のテスト".repeat(6), "Preview locally".into()],
                ..row(1, "zsh — web", "Preview changes", Status::Waiting, 0, Some("Where should I run the preview?"))
            }],
            Ok("codex") => vec![
                AgentRow {
                    usage: Some("ctx 32% · 3.0k tokens".into()),
                    detail: Some("/bin/zsh -lc 'cargo test --locked'  ·  in /projects/ridge  ·  Reason: Check the build.".into()),
                    policy: ridge::agent::status::AnswerPolicy::ReviewInTab,
                    answerable: true,
                    ..row(2, "codex — ridge", "Check agent sessions", Status::Waiting, 7, Some("Codex didn’t specify sandbox access. Review in the tab. Deny cancels this turn."))
                },
                rows[0].clone(),
                AgentRow { usage: Some("ctx 43% · 15.2k tokens".into()), ..rows[2].clone() },
                rows[4].clone()
            ],
            Ok("permission") => vec![rows[0].clone()],
            _ => rows.to_vec(),
        };
        let mut menu = NeedsYouMenu::new(ridge::chrome::needs_you::with_plan(list_items(&rows), Some(if std::env::var_os("RIDGE_SNAPSHOT_BUDGET").is_some() {
            use ridge::agent::usage::{account_view, Limit, Period, SpendLimit, Usage};
            let claude = Usage {
                spend_limit: Some(SpendLimit {
                    used_percentage: 63.5, resets_at: 17 * 86400, used_usd: Some(6350.0),
                    limit_usd: Some(10000.0), period: Some(Period::Monthly),
                }),
                ..Usage::default()
            };
            let codex = mixed.then(|| Usage {
                five_hour: Some(Limit { used_pct: 36, resets_at: Some(2700) }),
                seven_day: Some(Limit { used_pct: 12, resets_at: Some(600000) }),
                ..Usage::default()
            });
            account_view(Some(&claude), codex.as_ref(), &[], 0).unwrap()
        } else if mixed {
            use ridge::agent::usage::{account_view, Limit, Usage};
            let used = |pct| Usage {
                five_hour: Some(Limit { used_pct: pct, resets_at: Some(2700) }),
                seven_day: Some(Limit { used_pct: pct / 3, resets_at: Some(600000) }),
                ..Usage::default()
            };
            account_view(Some(&used(84)), Some(&used(36)), &[], 0).unwrap()
        } else if std::env::var_os("RIDGE_SNAPSHOT_SPEND").is_some() {
            ridge::agent::usage::PlanView::Spend("3 sessions, $12.40".to_string())
        } else {
            ridge::agent::usage::PlanView::Limits(vec![
                ridge::agent::usage::Meter { label: "5-hour", used_pct: 74.0, note: Some("resets in 48m".to_string()) },
                ridge::agent::usage::Meter { label: "Week", used_pct: 2.0, note: Some("resets in 6d".to_string()) },
            ])
        })));
        if let Ok(view) = std::env::var("RIDGE_SNAPSHOT_INBOX") {
            use ridge::agent::inbox::{Inbox, Summary, Update};
            use ridge::chrome::inbox::{self, View};
            let mut decision = row(6, "claude — auth", "Review sign-in", Status::Waiting, 3, None);
            decision.mark = ridge::agent::status::Mark::Done;
            let mut info = Summary::capture(
                "The migration passed in staging. Both paths are covered.\nDECISION: Keep legacy sign-in for one more release?",
            );
            info.tasks = Some(2);
            decision.source.update = Some(Update::new(info, false));
            let mut failure = row(7, "codex — payments", "Deploy", Status::Waiting, 2, None);
            failure.mark = ridge::agent::status::Mark::Failed;
            failure.source.update =
                Some(Update::new(Summary::capture("Staging health check timed out. The rollout is paused."), true));
            let mut latest = row(8, "codex — api", "Review checkout", Status::Waiting, 1, None);
            latest.mark = ridge::agent::status::Mark::Done;
            latest.source.update =
                Some(Update::new(Summary::capture("The checkout tests passed. I left the release branch untouched."), false));
            latest.source.can_reply = true;
            let mut rows = vec![failure, decision, latest, rows.last().unwrap().clone()];
            if view == "shared" {
                rows = vec![
                    row(1, "claude — ridge", "Check session restore", Status::Waiting, 2, Some("Allow this command in Claude?")),
                    row(2, "codex — src", "Refactor the tab strip", Status::Working, 0, None),
                    row(3, "codex — docs", "Update build instructions", Status::Working, 0, None),
                ];
            } else if suggestions {
                rows = [
                    ("codex — release", "The local preview is ready. Desktop and mobile checks passed.\nShould I go ahead and deploy this?"),
                    ("claude — layout", "Both layouts passed the accessibility review. Which approach would you prefer?"),
                ].into_iter().enumerate().map(|(i, (title, message))| {
                    let mut r = row(i as u64 + 1, title, "", Status::Waiting, 0, None);
                    r.mark = Mark::Done;
                    r.source.update = Some(Update::new(Summary::capture(message), false));
                    r.source.can_reply = i == 0;
                    r
                }).collect();
            } else if view == "approval" {
                rows.push(row(
                    1,
                    "claude — login",
                    "Fix the login redirect",
                    Status::Waiting,
                    6,
                    Some("Allow this command in Claude?"),
                ));
            }
            let mut inbox = Inbox::default();
            inbox.sync(&rows);
            menu.view = match view.as_str() {
                "decisions" => View::Decisions,
                "incidents" => View::Incidents,
                _ => View::All,
            };
            let mut items = inbox::items(&rows, &inbox);
            if view == "shared" && let Some(ridge::chrome::needs_you::ListItem::Nav(nav)) = items.first_mut() {
                let root = std::sync::Arc::from(std::path::Path::new("/projects/ridge"));
                let mut checkouts = ridge::git::Checkouts::default();
                checkouts.refresh(rows[..2].iter().map(|r| (r.pane, &root)));
                nav.shared = checkouts.shared;
            }
            if !suggestions {
                items.push(menu.items.pop().unwrap());
            }
            let items = menu.filtered(items);
            menu.set_items(items);
            #[cfg(unix)]
            if memory_fixture { memory::populate(&mut menu, rows, &view); }
            if view == "editor" {
                use ridge::chrome::{
                    inbox::{Action, Editor},
                    needs_you::ListItem,
                };
                let card = menu
                    .items
                    .iter()
                    .find_map(|item| match item {
                        ListItem::Entry(c) if c.direct => Some(c.clone()),
                        _ => None,
                    })
                    .unwrap();
                let mut edit = Editor::new(card, Action::Reply);
                edit.insert("Please run the staging tests as well.");
                menu.editor = Some(edit);
            }
        }
        let anchor = layout.count.right();
        ridge::chrome::card_text::prepare(&mut menu.items, &[], width, SCALE, &cache);
        // Scrolled down this many points.
        let offset = std::env::var("RIDGE_SNAPSHOT_LIST_OFFSET").ok().and_then(|f| f.parse().ok()).unwrap_or(0.0);
        let dl = ridge::chrome::needs_you::dropdown_layout_at(winit::dpi::LogicalSize::new(width, height), anchor, &menu.items, offset);
        menu.mark_presented(&dl, now - std::time::Duration::from_secs(1));
        if std::env::var("RIDGE_SNAPSHOT_ASK").as_deref() == Ok("review") {
            menu.inspect(ridge::pane::PaneId(1), 0, dl.panel, SCALE, &cache);
        }
        ridge::chrome::draw::draw_needs_you(&menu, &dl, now, SCALE, &mut cache, &mut list, &mut cards);
    }

    if std::env::var_os("RIDGE_SNAPSHOT_HISTORY").is_some() {
        // The earlier-runs table.
        use ridge::chrome::history_list::{HistoryMenu, Item, Pick, layout};
        let tab = |run, window, tab, name: &str, doing: Option<&str>| Item::Tab { pick: Pick::Tab { run, window, tab }, name: name.into(), doing: doing.map(str::to_string) };
        let items = vec![
            Item::Run { run: 0, when: "Today 08:25".into(), summary: "2 windows, 4 tabs".into() },
            tab(0, 0, 0, "claude — ridge", Some("Reopen picker as a table")),
            tab(0, 0, 1, "codex — api", Some("Add signup tests")),
            tab(0, 0, 2, "shell — notes", None),
            tab(0, 1, 0, "npm run dev — web", None),
            Item::Run { run: 1, when: "Yesterday 23:59".into(), summary: "2 tabs".into() },
            tab(1, 0, 0, "claude — atlas", Some("Review login tests")),
            tab(1, 0, 1, "shell — atlas", None),
            Item::Run { run: 2, when: "7 Dec 18:12".into(), summary: "1 tab".into() },
            tab(2, 0, 0, "claude — factory", Some("Milestone 1 build log")),
        ];
        let hl = layout(winit::dpi::LogicalSize::new(width, height), &items, 0);
        let mut menu = HistoryMenu::new(items);
        menu.move_selection(1);
        ridge::chrome::draw::draw_history(&menu, &hl, SCALE, &mut cache, &mut card);
    }

    if folded && std::env::var_os("RIDGE_SNAPSHOT_POPUP").is_some() {
        use ridge::chrome::popup::{Kind, Popup, layout, team_lines};
        use ridge::pane::PaneId;
        let members = [(PaneId(2), "Add refund endpoint — api".to_string(), Dot::Done), (PaneId(3), "Refund button in checkout — web".to_string(), Dot::Waiting), (PaneId(4), "Tests for refunds — shop".to_string(), Dot::Working)];
        let popup = Popup { kind: Kind::Hover(0), lines: team_lines(PaneId(1), &members), x: layout_x, hovered: Some(2) };
        let pl = layout(winit::dpi::LogicalSize::new(width, height), &popup);
        ridge::chrome::draw::draw_popup(&popup, &pl, SCALE, &mut cache, &mut card);
    }

    // The tooltip the pointer would bring up, resting on a tab, the count or the cup.
    let mut tip = Frame::default();
    if let Ok(on) = std::env::var("RIDGE_SNAPSHOT_TIP") {
        use ridge::chrome::tip::{TabTip, anchor, tip_text};
        let hit = match on.as_str() {
            "count" => StripHit::NeedsYou,
            "cup" => StripHit::KeepAwake,
            tab => StripHit::Tab(tab.trim_start_matches("tab:").parse().expect("tab:N, count or cup")),
        };
        let tabs: Vec<TabTip> = titles.iter().map(|t| TabTip { title: t.to_string(), folder: Some(format!("~/code/{}", t.folder)) }).collect();
        let text = tip_text(hit, &tabs, waiting, view.awake, platform).expect("something it explains");
        let at = anchor(&layout, hit).expect("shown");
        ridge::chrome::draw::draw_tip(&text, at, winit::dpi::LogicalSize::new(width, height), SCALE, &mut cache, &mut tip);
    }

    let ctx = GpuContext::headless().expect("no GPU adapter");
    let mut pipelines = Pipelines::new(&ctx, OFFSCREEN_FORMAT);
    let size = [(width * SCALE) as u32, (height * SCALE) as u32];
    let pixels = pipelines
        .render_offscreen(&ctx, size, &[&chrome, &lifted, &terminal, &list, &cards, &card, &tip], cache.take_uploads(), theme.background)
        .expect("offscreen render");

    let mut encoder = png::Encoder::new(BufWriter::new(File::create(out).expect("create output")), size[0], size[1]);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().and_then(|mut w| w.write_image_data(&pixels)).expect("write png");
    println!("{out}: {}x{} px, {n} tabs", size[0], size[1]);
}
