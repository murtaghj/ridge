//! "Close while something is running?": the rule, the copy and the card
//! layout. Pure; drawing is in `draw.rs`, input in `window.rs`.

use winit::dpi::LogicalSize;

use super::strip::{Rect, StripMetrics};
use crate::pane::PaneId;

/// What closing would close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseScope {
    Tab(PaneId),
    Split(PaneId, usize),
    Pane(PaneId),
    /// A program requested a new shell, optionally with a command.
    RequestedTab { from: PaneId, run: bool },
    ShareTeam(PaneId),
    Window,
    /// Quitting Ridge (Cmd+Q, the Dock, logging out).
    App,
    /// Not a close at all: the offer to install the Claude Code add-on.
    ClaudeAddon,
    /// The offer to reopen last time's agent sessions; the card's
    /// `programs` holds its heading and body.
    RestoreSessions,
    /// Last session could not be read. Offer history if there is any.
    SessionNotice { history: bool },
    /// An earlier snapshot, asked for by the user; `programs` holds its
    /// heading and body. The second button steps to an older one.
    History,
    /// Closing a tab that leads a team: all of it, or the lead alone.
    /// `programs` holds how many it leads and how many of the team still
    /// run something.
    Team(PaneId),
    /// A notice, one button: the add-on went in.
    AddonInstalled,
    /// A notice: it didn't; the card's `programs` holds the reason.
    AddonFailed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmCard {
    pub scope: CloseScope,
    pub programs: Vec<String>,
}

impl CloseScope {
    pub fn needs_full_review(self) -> bool {
        matches!(self, Self::RequestedTab { .. } | Self::ShareTeam(_))
    }
}

pub fn requested_tab_card(from: PaneId, tab: &crate::agent::command::NewTab) -> ConfirmCard {
    let mut programs = vec![format!("Folder     {}", tab.cwd.display())];
    if tab.team {
        programs.push("Joins the requesting tab’s team".into());
    }
    if let Some(name) = &tab.name {
        programs.push(format!("Tab name     {name}"));
    }
    if let Some(command) = &tab.command {
        programs.push(format!("Command     {command}"));
    }
    ConfirmCard { scope: CloseScope::RequestedTab { from, run: tab.command.is_some() }, programs }
}

pub fn share_card(lead: PaneId, count: usize) -> ConfirmCard {
    ConfirmCard {
        scope: CloseScope::ShareTeam(lead),
        programs: vec![
            format!("Programs in these {count} tabs can see each other’s"),
            "agent, role and activity. Tab names, messages,".into(),
            "commands and paths stay private.".into(),
            "Sharing ends when the team or session changes.".into(),
            "Stop sharing from the lead tab’s menu.".into(),
        ],
    }
}

pub struct CardLayout {
    pub card: Rect,
    pub cancel: Rect,
    pub close: Rect,
}

/// Card geometry and colours (logical px), from the plan.
pub struct CardMetrics;

impl CardMetrics {
    pub const WIDTH: f32 = 360.0;
    pub const HEIGHT: f32 = 140.0;
    /// Below the strip.
    pub const TOP: f32 = 80.0;
    pub const RADIUS: f32 = 12.0;
    pub const PAD: f32 = 20.0;
    pub const BUTTON_W: f32 = 84.0;
    pub const BUTTON_H: f32 = 32.0;
    pub const BUTTON_GAP: f32 = 8.0;
    pub const BUTTON_RADIUS: f32 = 8.0;
    pub const HEADING_PX: f32 = 13.0;
    pub const BODY_PX: f32 = 12.5;
    /// How many program names the window card lists.
    pub const MAX_NAMES: usize = 3;
}

/// The non-shell programs among `tabs` (each: runs only its shell, and
/// its foreground program's name).
pub fn running_programs(tabs: impl Iterator<Item = (bool, String)>) -> Vec<String> {
    tabs.filter(|(only_shell, _)| !only_shell).map(|(_, program)| program).collect()
}

/// In an add-on offer's `programs`: an older add-on is there already.
pub const ADDON_UPDATE: &str = "update";

/// (heading, body) for `card`.
pub fn card_text(card: &ConfirmCard) -> (String, String) {
    if card.scope == CloseScope::ClaudeAddon && card.programs.first().map(String::as_str) == Some(ADDON_UPDATE) {
        use crate::agent::claude_addon::{VERSION, whats_new};
        let body = format!("Update the Claude Code add-on to version {VERSION}?\nNew: {}.", whats_new());
        return ("Ridge add-on update".to_string(), body);
    }
    if card.scope == CloseScope::ClaudeAddon {
        // Two short lines: the card doesn't wrap text.
        let body = "Install the Ridge add-on for Claude Code?\nAnswer requests and see usage in Needs You.";
        return ("Claude Code detected".to_string(), body.to_string());
    }
    if matches!(card.scope, CloseScope::RestoreSessions | CloseScope::History | CloseScope::SessionNotice { .. }) {
        let part = |i: usize| card.programs.get(i).cloned().unwrap_or_default();
        return (part(0), part(1));
    }
    if let CloseScope::Team(_) = card.scope {
        let count = |i: usize| card.programs.get(i).and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
        let (members, running) = (count(0), count(1));
        let mut body = format!("This tab leads {members} other{}.", if members == 1 { "" } else { "s" });
        if running > 0 {
            body.push_str(&format!("\n{running} of the team {} still running something.", if running == 1 { "is" } else { "are" }));
        }
        return ("Close this team?".to_string(), body);
    }
    if card.scope == CloseScope::AddonInstalled {
        let body = "Claude Code will report to Ridge the\nnext time you start Claude Code.";
        return ("Add-on installed".to_string(), body.to_string());
    }
    if card.scope == CloseScope::AddonFailed {
        // Two lines of the reason; `ridge claude install` prints all of it.
        let reason = card.programs.first().map(String::as_str).unwrap_or("Unknown error.");
        let mut lines: Vec<String> = Vec::new();
        for word in reason.split_whitespace() {
            let fits = lines.last().is_some_and(|l| l.chars().count() + 1 + word.chars().count() <= 50);
            if fits {
                let line = lines.last_mut().expect("checked");
                line.push(' ');
                line.push_str(word);
            } else if lines.len() == 2 {
                break;
            } else {
                lines.push(word.chars().take(50).collect());
            }
        }
        return ("Couldn't install the add-on".to_string(), lines.join("\n"));
    }
    if let CloseScope::RequestedTab { run, .. } = card.scope {
        let heading = if run { "Run a command outside the agent sandbox?" }
            else { "Open a new shell outside the agent sandbox?" };
        return (heading.into(), card.programs.join("\n"));
    }
    let heading = match card.scope {
        CloseScope::Tab(_) => "Close this tab?",
        CloseScope::Pane(_) => "Close this pane?",
        CloseScope::Split(_, n) => return (format!("Close all {n} panes?"), "This will end every session in this split tab.".into()),
        CloseScope::Window => "Close this window?",
        CloseScope::App => "Quit Ridge?",
        CloseScope::ShareTeam(_) => return ("Share status within this team?".into(), card.programs.join("\n")),
        CloseScope::RequestedTab { .. } | CloseScope::Team(_) | CloseScope::ClaudeAddon | CloseScope::AddonInstalled | CloseScope::AddonFailed | CloseScope::RestoreSessions | CloseScope::History | CloseScope::SessionNotice { .. } => "",
    };
    let body = match card.programs.as_slice() {
        [] => "A program is still running.".to_string(),
        [one] => format!("{one} is still running."),
        many => {
            let names = many.iter().take(CardMetrics::MAX_NAMES).map(String::as_str).collect::<Vec<_>>().join(", ");
            let end = if many.len() > CardMetrics::MAX_NAMES { "…" } else { "." };
            format!("{} programs are still running: {names}{end}", many.len())
        },
    };
    (heading.to_string(), body)
}

/// The card for closing `lead`, which leads `members` tabs; `running` of
/// the team (the lead included) still run something.
pub fn team_card(lead: PaneId, members: usize, running: usize) -> ConfirmCard {
    ConfirmCard { scope: CloseScope::Team(lead), programs: vec![members.to_string(), running.to_string()] }
}

/// What the user did to a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardInput {
    Enter,
    Escape,
    ConfirmButton,
    CancelButton,
    ClickOutside,
}

/// What a card does about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardResponse {
    Confirm,
    Cancel,
    /// Go away without an answer (an offer may come back another day).
    Dismiss,
    Ignore,
}

/// How long a card ignores input after opening, so a double-click or a
/// held key meant for what was there before can't answer it.
pub const CARD_SETTLE: std::time::Duration = std::time::Duration::from_millis(350);

/// What `input` does to a card of `scope`. Offers appear unasked, so only
/// their buttons answer them: keys meant for the terminal never do.
pub fn card_response(scope: CloseScope, input: CardInput) -> CardResponse {
    use CardInput::*;
    match scope {
        CloseScope::RequestedTab { .. } | CloseScope::ShareTeam(_) => match input {
            ConfirmButton => CardResponse::Confirm,
            Escape | CancelButton | ClickOutside => CardResponse::Cancel,
            Enter => CardResponse::Ignore,
        },
        CloseScope::Split(..) => match input {
            ConfirmButton => CardResponse::Confirm,
            Enter => CardResponse::Ignore,
            Escape | CancelButton | ClickOutside => CardResponse::Cancel,
        },
        CloseScope::Tab(_) | CloseScope::Pane(_) | CloseScope::Window | CloseScope::App => match input {
            Enter | ConfirmButton => CardResponse::Confirm,
            Escape | CancelButton | ClickOutside => CardResponse::Cancel,
        },
        CloseScope::ClaudeAddon => match input {
            ConfirmButton => CardResponse::Confirm,
            CancelButton => CardResponse::Cancel,
            Escape | ClickOutside => CardResponse::Dismiss,
            Enter => CardResponse::Ignore,
        },
        CloseScope::RestoreSessions => match input {
            ConfirmButton => CardResponse::Confirm,
            CancelButton => CardResponse::Cancel,
            Enter | Escape | ClickOutside => CardResponse::Ignore,
        },
        CloseScope::SessionNotice { history } => match input {
            ConfirmButton if history => CardResponse::Confirm,
            _ => CardResponse::Dismiss,
        },
        CloseScope::History => match input {
            Enter | ConfirmButton => CardResponse::Confirm,
            CancelButton => CardResponse::Cancel,
            Escape | ClickOutside => CardResponse::Dismiss,
        },
        CloseScope::Team(_) => match input {
            ConfirmButton => CardResponse::Confirm,
            CancelButton => CardResponse::Cancel,
            Escape | ClickOutside => CardResponse::Dismiss,
            Enter => CardResponse::Ignore,
        },
        CloseScope::AddonInstalled | CloseScope::AddonFailed => CardResponse::Dismiss,
    }
}

/// The declining button's label.
pub fn cancel_label(scope: CloseScope) -> &'static str {
    match scope {
        CloseScope::SessionNotice { history: true } => "Not now",
        CloseScope::SessionNotice { history: false } => "",
        CloseScope::ClaudeAddon | CloseScope::RestoreSessions => "Not now",
        CloseScope::AddonInstalled | CloseScope::AddonFailed => "",
        CloseScope::History => "Older",
        CloseScope::Team(_) => "Lead only",
        _ => "Cancel",
    }
}

/// The confirming button's label.
pub fn confirm_label(scope: CloseScope) -> &'static str {
    match scope {
        CloseScope::RequestedTab { run: true, .. } => "Run",
        CloseScope::RequestedTab { run: false, .. } => "Open",
        CloseScope::ShareTeam(_) => "Share",
        CloseScope::App => "Quit",
        CloseScope::ClaudeAddon => "Install",
        CloseScope::SessionNotice { history: true } => "Earlier runs",
        CloseScope::SessionNotice { history: false } => "OK",
        CloseScope::RestoreSessions | CloseScope::History => "Reopen",
        CloseScope::AddonInstalled | CloseScope::AddonFailed => "OK",
        CloseScope::Team(_) | CloseScope::Split(..) => "Close all",
        CloseScope::Tab(_) | CloseScope::Pane(_) | CloseScope::Window => "Close",
    }
}

/// The confirming button's label for `card`.
pub fn button_label(card: &ConfirmCard) -> &'static str {
    if card.scope == CloseScope::ClaudeAddon && card.programs.first().map(String::as_str) == Some(ADDON_UPDATE) {
        return "Update";
    }
    confirm_label(card.scope)
}

/// Where the card and its buttons go in a window of `window` logical px.
pub fn card_layout(window: LogicalSize<f32>) -> CardLayout {
    sized_layout(window, CardMetrics::WIDTH.min(window.width), CardMetrics::HEIGHT)
}

fn sized_layout(window: LogicalSize<f32>, width: f32, height: f32) -> CardLayout {
    type C = CardMetrics;
    let card = Rect {
        x: ((window.width - width) / 2.0).max(0.0).floor(),
        y: (StripMetrics::HEIGHT + C::TOP).min((window.height - height).max(0.0)),
        w: width,
        h: height,
    };
    let button_y = card.y + card.h - C::PAD - C::BUTTON_H;
    let button_w = C::BUTTON_W.min(((width - 2.0 * C::PAD - C::BUTTON_GAP) / 2.0).max(0.0));
    let close = Rect { x: card.right() - C::PAD - button_w, y: button_y, w: button_w, h: C::BUTTON_H };
    let cancel = Rect { x: close.x - C::BUTTON_GAP - button_w, ..close };
    CardLayout { card, cancel, close }
}

/// Wrap verbatim, then remeasure the final lines. A request that
/// cannot be displayed in full never gets a Run button.
pub fn command_view(card: &ConfirmCard, window: LogicalSize<f32>, cache: &crate::render::glyphs::GlyphCache, scale: f32) -> Option<(ConfirmCard, CardLayout)> {
    use crate::render::ui_text::{grapheme_widths, line_height};
    type C = CardMetrics;
    let max_width = if matches!(card.scope, CloseScope::ShareTeam(_)) { 392.0 } else { 800.0 };
    let width = (window.width - 24.0).min(max_width);
    if width < C::WIDTH { return None; }
    let limit = (width - 2.0 * C::PAD - 6.0) * scale;
    let px = C::BODY_PX * scale;
    let mut lines = Vec::new();
    for text in &card.programs {
        let (mut start, mut used) = (0, 0.0);
        for (range, w) in grapheme_widths(cache, text, px, 400) {
            if w > limit { return None; }
            if used + w > limit {
                lines.push(text[start..range.start].to_owned());
                start = range.start;
                used = 0.0;
            }
            used += w;
        }
        lines.push(text[start..].to_owned());
    }
    let height = 126.0 + lines.len() as f32 * line_height(px) / scale;
    if height + StripMetrics::HEIGHT + 10.0 > window.height { return None; }
    if lines.iter().any(|line| grapheme_widths(cache, line, px, 400).iter().map(|(_, w)| w).sum::<f32>() > limit + 4.0 * scale) {
        return None;
    }
    Some((ConfirmCard { scope: card.scope, programs: lines }, sized_layout(window, width, height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_shows_team_membership_for_both_shells_and_commands() {
        for command in [None, Some("cargo test".to_owned())] {
            let mut tab = crate::agent::command::NewTab {
                cwd: "/tmp".into(), name: Some("Review".into()), team: true, command,
            };
            let card = requested_tab_card(PaneId(2), &tab);
            assert!(card_text(&card).1.contains("Joins the requesting tab’s team"));
            assert_eq!(confirm_label(card.scope), if tab.command.is_some() { "Run" } else { "Open" });
            tab.team = false;
            assert!(!card_text(&requested_tab_card(PaneId(2), &tab)).1.contains("team"));
        }
    }

    #[test]
    fn only_an_explicit_click_can_share_a_fully_visible_team_card() {
        let card = share_card(PaneId(4), 32);
        assert!(card.scope.needs_full_review());
        assert_eq!(confirm_label(card.scope), "Share");
        assert_eq!(card_response(card.scope, CardInput::Enter), CardResponse::Ignore);
        for input in [CardInput::Escape, CardInput::ClickOutside, CardInput::CancelButton] {
            assert_eq!(card_response(card.scope, input), CardResponse::Cancel);
        }
        assert_eq!(card_response(card.scope, CardInput::ConfirmButton), CardResponse::Confirm);
        let cache = crate::render::glyphs::GlyphCache::new(13.0, 2.0);
        let view = |w, h| command_view(&card, LogicalSize::new(w, h), &cache, 2.0);
        let (wrapped, layout) = view(960.0, 600.0).unwrap();
        assert_eq!(wrapped.programs, card.programs);
        assert!(layout.card.w < 400.0);
        assert!(view(960.0, 150.0).is_none());
        assert!(view(280.0, 600.0).is_none());
    }

    #[test]
    fn a_shell_command_needs_a_click_and_must_fit_without_truncation() {
        let empty = CloseScope::RequestedTab { from: PaneId(4), run: false };
        assert_eq!(confirm_label(empty), "Open");
        assert_eq!(card_response(empty, CardInput::Enter), CardResponse::Ignore);
        assert_eq!(card_response(empty, CardInput::Escape), CardResponse::Cancel);
        assert_eq!(card_response(empty, CardInput::ConfirmButton), CardResponse::Confirm);
        let scope = CloseScope::RequestedTab { from: PaneId(4), run: true };
        assert_eq!(confirm_label(scope), "Run");
        assert_eq!(card_response(scope, CardInput::Enter), CardResponse::Ignore);
        assert_eq!(card_response(scope, CardInput::Escape), CardResponse::Cancel);
        assert_eq!(card_response(scope, CardInput::ConfirmButton), CardResponse::Confirm);
        let cache = crate::render::glyphs::GlyphCache::new(13.0, 2.0);
        let card = ConfirmCard { scope, programs: vec!["Folder   /tmp".into(), "echo 東京  ".repeat(40)] };
        let view = |w, h| command_view(&card, LogicalSize::new(w, h), &cache, 2.0);
        let (wrapped, _) = view(540.0, 600.0).unwrap();
        assert!(wrapped.programs.len() > 2);
        assert_eq!(wrapped.programs.concat(), card.programs.concat());
        assert!(view(540.0, 140.0).is_none());
        assert!(view(280.0, 600.0).is_none());
    }

    fn tabs(list: &[(bool, &str)]) -> impl Iterator<Item = (bool, String)> {
        list.iter().map(|&(shell, p)| (shell, p.to_string())).collect::<Vec<_>>().into_iter()
    }

    fn window_card(names: &[&str]) -> ConfirmCard {
        ConfirmCard { scope: CloseScope::Window, programs: names.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn a_recovery_notice_and_its_buttons_fit_small_windows() {
        let scope = CloseScope::SessionNotice { history: true };
        assert_eq!(card_response(scope, CardInput::ConfirmButton), CardResponse::Confirm);
        assert_eq!(card_response(scope, CardInput::Escape), CardResponse::Dismiss);
        assert_eq!(confirm_label(scope), "Earlier runs");
        for (width, height) in [(320.0, 300.0), (260.0, 230.0), (440.0, 600.0)] {
            let layout = card_layout(LogicalSize::new(width, height));
            assert!(layout.card.right() <= width);
            assert!(layout.card.y + layout.card.h <= height);
            assert!(layout.cancel.x >= 0.0 && layout.close.right() <= width);
            assert!(layout.cancel.right() < layout.close.x);
        }
    }

    #[test]
    fn the_install_result_is_a_one_button_notice() {
        let done = ConfirmCard { scope: CloseScope::AddonInstalled, programs: Vec::new() };
        let (heading, body) = card_text(&done);
        assert_eq!(heading, "Add-on installed");
        assert!(body.contains("next time you start Claude Code"), "{body}");
        assert_eq!((cancel_label(done.scope), confirm_label(done.scope)), ("", "OK"));

        let failed = ConfirmCard { scope: CloseScope::AddonFailed, programs: vec!["settings.json isn't valid JSON".into()] };
        let (heading, body) = card_text(&failed);
        assert_eq!(heading, "Couldn't install the add-on");
        assert!(body.contains("isn't valid JSON"), "{body}");
        assert_eq!((cancel_label(failed.scope), confirm_label(failed.scope)), ("", "OK"));
        // A long reason is cut to fit the card's two lines.
        let long = ConfirmCard { scope: CloseScope::AddonFailed, programs: vec!["x".repeat(500)] };
        assert!(card_text(&long).1.lines().count() <= 2 && card_text(&long).1.chars().count() <= 110);
    }

    #[test]
    fn the_restore_offer_shows_what_it_was_given() {
        let card = ConfirmCard { scope: CloseScope::RestoreSessions, programs: vec!["Reopen 2 Claude sessions?".into(), "ridge, atlas".into()] };
        assert_eq!(card_text(&card), ("Reopen 2 Claude sessions?".to_string(), "ridge, atlas".to_string()));
        assert_eq!((cancel_label(card.scope), confirm_label(card.scope)), ("Not now", "Reopen"));
    }

    #[test]
    fn closing_a_split_counts_sessions_and_requires_a_deliberate_click() {
        let scope = CloseScope::Split(PaneId(4), 3);
        let card = ConfirmCard { scope, programs: vec![] };
        assert_eq!(card_text(&card).0, "Close all 3 panes?");
        assert_eq!(confirm_label(scope), "Close all");
        assert_eq!(card_response(scope, CardInput::Enter), CardResponse::Ignore);
        assert_eq!(card_response(scope, CardInput::Escape), CardResponse::Cancel);
        assert_eq!(card_response(scope, CardInput::ConfirmButton), CardResponse::Confirm);
    }

    #[test]
    fn close_cards_answer_to_keys_and_clicks() {
        use CardInput::*;
        for scope in [CloseScope::Window, CloseScope::App, CloseScope::Tab(PaneId(1))] {
            assert_eq!(card_response(scope, Enter), CardResponse::Confirm);
            assert_eq!(card_response(scope, ConfirmButton), CardResponse::Confirm);
            for input in [Escape, CancelButton, ClickOutside] {
                assert_eq!(card_response(scope, input), CardResponse::Cancel);
            }
        }
    }

    #[test]
    fn offers_are_answered_only_by_their_buttons() {
        use CardInput::*;
        // Enter meant for Claude must not install; Esc must not decline for good.
        assert_eq!(card_response(CloseScope::ClaudeAddon, Enter), CardResponse::Ignore);
        assert_eq!(card_response(CloseScope::ClaudeAddon, Escape), CardResponse::Dismiss);
        assert_eq!(card_response(CloseScope::ClaudeAddon, ClickOutside), CardResponse::Dismiss);
        assert_eq!(card_response(CloseScope::ClaudeAddon, ConfirmButton), CardResponse::Confirm);
        assert_eq!(card_response(CloseScope::ClaudeAddon, CancelButton), CardResponse::Cancel);
        // Last time's sessions are lost by "Not now": nothing else may say it.
        for input in [Enter, Escape, ClickOutside] {
            assert_eq!(card_response(CloseScope::RestoreSessions, input), CardResponse::Ignore);
        }
        assert_eq!(card_response(CloseScope::RestoreSessions, ConfirmButton), CardResponse::Confirm);
        assert_eq!(card_response(CloseScope::RestoreSessions, CancelButton), CardResponse::Cancel);
    }

    #[test]
    fn notices_go_away_however_they_are_answered() {
        use CardInput::*;
        for scope in [CloseScope::AddonInstalled, CloseScope::AddonFailed] {
            for input in [Enter, Escape, ConfirmButton, CancelButton, ClickOutside] {
                assert_eq!(card_response(scope, input), CardResponse::Dismiss);
            }
        }
    }

    #[test]
    fn the_history_card_steps_back_or_reopens() {
        use CardInput::*;
        let card = ConfirmCard { scope: CloseScope::History, programs: vec!["Reopen from yesterday?".into(), "2 tabs\n1 of 3".into()] };
        assert_eq!(card_text(&card), ("Reopen from yesterday?".to_string(), "2 tabs\n1 of 3".to_string()));
        assert_eq!((cancel_label(card.scope), confirm_label(card.scope)), ("Older", "Reopen"));
        // The user asked for it: keys work, and leaving it loses nothing.
        assert_eq!(card_response(card.scope, Enter), CardResponse::Confirm);
        assert_eq!(card_response(card.scope, ConfirmButton), CardResponse::Confirm);
        assert_eq!(card_response(card.scope, CancelButton), CardResponse::Cancel);
        assert_eq!(card_response(card.scope, Escape), CardResponse::Dismiss);
        assert_eq!(card_response(card.scope, ClickOutside), CardResponse::Dismiss);
    }

    #[test]
    fn an_addon_from_an_older_ridge_is_offered_as_an_update() {
        let card = ConfirmCard { scope: CloseScope::ClaudeAddon, programs: vec![ADDON_UPDATE.to_string()] };
        let (heading, body) = card_text(&card);
        assert_eq!(heading, "Ridge add-on update");
        // It says it is an update, to which version, and what that brings.
        let version = crate::agent::claude_addon::VERSION;
        assert!(body.starts_with(&format!("Update the Claude Code add-on to version {version}?")), "{body}");
        assert!(body.lines().nth(1).is_some_and(|l| l.starts_with("New: ")), "{body}");
        assert_eq!((cancel_label(card.scope), button_label(&card)), ("Not now", "Update"));
        let first = ConfirmCard { scope: CloseScope::ClaudeAddon, programs: Vec::new() };
        assert_eq!(button_label(&first), "Install");
        assert_eq!(button_label(&ConfirmCard { scope: CloseScope::App, programs: Vec::new() }), "Quit");
        assert!(body.lines().count() <= 2 && body.lines().all(|l| l.chars().count() <= 48), "fits the card: {body}");
    }

    #[test]
    fn closing_a_lead_asks_about_its_team() {
        let card = team_card(PaneId(4), 3, 2);
        assert_eq!(card.scope, CloseScope::Team(PaneId(4)));
        let (heading, body) = card_text(&card);
        assert_eq!(heading, "Close this team?");
        assert_eq!(body, "This tab leads 3 others.\n2 of the team are still running something.");
        assert_eq!(card_text(&team_card(PaneId(4), 1, 0)).1, "This tab leads 1 other.");
        assert_eq!(card_text(&team_card(PaneId(4), 2, 1)).1, "This tab leads 2 others.\n1 of the team is still running something.");
        assert_eq!((cancel_label(card.scope), button_label(&card)), ("Lead only", "Close all"));
        use CardInput::*;
        let answer = |input| card_response(card.scope, input);
        assert_eq!((answer(ConfirmButton), answer(CancelButton)), (CardResponse::Confirm, CardResponse::Cancel));
        // Backing out closes nothing; Enter is not a way to close four tabs.
        assert_eq!((answer(Escape), answer(ClickOutside), answer(Enter)), (CardResponse::Dismiss, CardResponse::Dismiss, CardResponse::Ignore));
    }

    #[test]
    fn the_addon_offer_has_its_own_words() {
        let card = ConfirmCard { scope: CloseScope::ClaudeAddon, programs: Vec::new() };
        let (heading, body) = card_text(&card);
        assert_eq!(heading, "Claude Code detected");
        assert!(body.starts_with("Install the Ridge add-on"), "{body}");
        assert!(body.lines().count() <= 2 && body.lines().all(|l| l.chars().count() <= 48), "fits the card: {body}");
        assert_eq!((cancel_label(card.scope), confirm_label(card.scope)), ("Not now", "Install"));
        assert_eq!(cancel_label(CloseScope::Window), "Cancel");
    }

    #[test]
    fn shell_only_tabs_need_no_confirmation() {
        assert!(running_programs(tabs(&[(true, "zsh"), (true, "bash")])).is_empty());
        assert!(running_programs(tabs(&[])).is_empty());
    }

    #[test]
    fn agent_tab_needs_confirmation() {
        assert_eq!(running_programs(tabs(&[(true, "zsh"), (false, "claude")])), vec!["claude"]);
    }

    #[test]
    fn tab_card_text() {
        let card = ConfirmCard { scope: CloseScope::Tab(PaneId(1)), programs: vec!["vim".into()] };
        assert_eq!(card_text(&card), ("Close this tab?".into(), "vim is still running.".into()));
    }

    #[test]
    fn window_card_with_one_program() {
        assert_eq!(
            card_text(&window_card(&["claude"])),
            ("Close this window?".into(), "claude is still running.".into())
        );
    }

    #[test]
    fn window_card_text_lists_three_then_ellipsis() {
        let (heading, body) = card_text(&window_card(&["claude", "codex", "vim", "htop"]));
        assert_eq!(heading, "Close this window?");
        assert_eq!(body, "4 programs are still running: claude, codex, vim…");
        let (_, body) = card_text(&window_card(&["claude", "vim"]));
        assert_eq!(body, "2 programs are still running: claude, vim.");
    }

    #[test]
    fn quit_card_text() {
        let card = ConfirmCard { scope: CloseScope::App, programs: vec!["claude".into(), "codex".into()] };
        assert_eq!(card_text(&card), ("Quit Ridge?".into(), "2 programs are still running: claude, codex.".into()));
    }

    #[test]
    fn quit_card_button_says_quit() {
        assert_eq!(confirm_label(CloseScope::App), "Quit");
        assert_eq!(confirm_label(CloseScope::Window), "Close");
        assert_eq!(confirm_label(CloseScope::Tab(PaneId(1))), "Close");
    }

    #[test]
    fn card_is_centred_below_strip() {
        let l = card_layout(LogicalSize::new(1000.0, 700.0));
        assert_eq!((l.card.x, l.card.y, l.card.w), (320.0, StripMetrics::HEIGHT + 80.0, 360.0));
        for b in [l.cancel, l.close] {
            assert_eq!(b.h, CardMetrics::BUTTON_H);
            assert!(b.x >= l.card.x && b.right() <= l.card.right(), "{b:?}");
            assert!(b.y >= l.card.y && b.y + b.h <= l.card.y + l.card.h, "{b:?}");
        }
        assert!(l.cancel.right() < l.close.x, "Cancel is left of Close");
        assert_eq!(l.close.right(), l.card.right() - CardMetrics::PAD);
    }

    #[test]
    fn card_stays_on_screen_in_a_narrow_window() {
        let l = card_layout(LogicalSize::new(300.0, 200.0));
        assert!(l.card.x >= 0.0);
    }
}
