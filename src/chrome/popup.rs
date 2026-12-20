//! A small menu that drops from a tab: a folded team's members, or what
//! can be done with a tab. Pure; drawing is in `draw.rs`, input in
//! `window.rs`.

use winit::dpi::LogicalSize;

use super::strip::{Dot, Rect, StripMetrics};
use crate::pane::PaneId;

/// What picking a line does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Pane(PaneId, crate::input::shortcuts::Action),
    GoTo(PaneId),
    /// Fold the team this tab leads, or unfold it.
    Fold(PaneId),
    Leave(PaneId),
    #[cfg(unix)]
    ShareStatus(PaneId),
    #[cfg(unix)]
    StopSharing(PaneId),
    CloseTab(PaneId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// A caption: not to be picked.
    Note(String),
    Rule,
    Pick { label: String, hint: String, dot: Option<Dot>, act: Act },
}

/// Why the menu is up, which decides what takes it down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Shown while the pointer is on tab `0`'s chip or on the menu.
    Hover(usize),
    /// Asked for with a right-click: stays until answered or dismissed.
    Context,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Popup {
    pub kind: Kind,
    pub lines: Vec<Line>,
    /// Its left edge, before it is kept inside the window.
    pub x: f32,
    /// The line under the pointer.
    pub hovered: Option<usize>,
}

pub struct PopupMetrics;

impl PopupMetrics {
    pub const WIDTH: f32 = 300.0;
    pub const ROW_H: f32 = 28.0;
    pub const NOTE_H: f32 = 24.0;
    pub const RULE_H: f32 = 9.0;
    pub const PAD: f32 = 5.0;
    /// Below the strip.
    pub const TOP: f32 = StripMetrics::HEIGHT + 2.0;
}

#[derive(Clone, Debug, PartialEq)]
pub struct PopupLayout {
    pub panel: Rect,
    /// One per line.
    pub rows: Vec<Rect>,
}

/// The lines for a folded team: who is on it, how each stands, and the
/// way to unfold it. `members` are each tab's id, title and state.
pub fn team_lines(lead: PaneId, members: &[(PaneId, String, Dot)]) -> Vec<Line> {
    let mut lines = vec![Line::Note(format!("Team of {}", members.len()))];
    lines.extend(members.iter().map(|(id, title, dot)| Line::Pick { label: title.clone(), hint: dot_word(*dot).to_string(), dot: Some(*dot), act: Act::GoTo(*id) }));
    lines.push(Line::Rule);
    lines.push(pick("Unfold team", Act::Fold(lead)));
    lines
}

/// A member's state in a word.
pub fn dot_word(dot: Dot) -> &'static str {
    match dot {
        Dot::Idle => "Idle",
        Dot::Working => "Working",
        Dot::Waiting => "Needs you",
        Dot::Done => "Done",
        Dot::Failed => "Failed",
    }
}

/// What can be done with a tab: `lead` if it is a member (of that lead),
/// `leads` if it leads a team (and whether that is folded).
pub fn tab_lines(tab: PaneId, lead: Option<PaneId>, leads: Option<bool>) -> Vec<Line> {
    let mut lines = Vec::new();
    if let Some(lead) = lead {
        lines.extend([pick("Go to lead", Act::GoTo(lead)), pick("Leave team", Act::Leave(tab)), pick("Fold team", Act::Fold(lead)), Line::Rule]);
    }
    match leads {
        Some(folded) => {
            lines.extend([pick(if folded { "Unfold team" } else { "Fold team" }, Act::Fold(tab)), Line::Rule]);
            // Closing a lead asks about its team.
            lines.push(pick("Close team…", Act::CloseTab(tab)));
        },
        None => lines.push(pick("Close tab", Act::CloseTab(tab))),
    }
    lines
}

fn pick(label: &str, act: Act) -> Line {
    Line::Pick { label: label.to_string(), hint: String::new(), dot: None, act }
}

#[cfg(unix)]
pub fn status_line(lead: PaneId, sharing: bool) -> Line {
    if sharing {
        pick("Stop sharing team status", Act::StopSharing(lead))
    } else {
        pick("Share team status…", Act::ShareStatus(lead))
    }
}

pub fn layout(window: LogicalSize<f32>, popup: &Popup) -> PopupLayout {
    type P = PopupMetrics;
    let height = |line: &Line| match line {
        Line::Note(_) => P::NOTE_H,
        Line::Rule => P::RULE_H,
        Line::Pick { .. } => P::ROW_H,
    };
    let h = popup.lines.iter().map(height).sum::<f32>() + 2.0 * P::PAD;
    let x = popup.x.min(window.width - 8.0 - P::WIDTH).max(8.0).floor();
    let panel = Rect { x, y: P::TOP, w: P::WIDTH, h };
    let mut y = panel.y + P::PAD;
    let rows = popup
        .lines
        .iter()
        .map(|line| {
            let row = Rect { x: panel.x + P::PAD, y, w: panel.w - 2.0 * P::PAD, h: height(line) };
            y += row.h;
            row
        })
        .collect();
    PopupLayout { panel, rows }
}

/// The line at (`x`, `y`) that can be picked.
pub fn hit(layout: &PopupLayout, popup: &Popup, x: f32, y: f32) -> Option<usize> {
    let i = layout.rows.iter().position(|row| row.contains(x, y))?;
    matches!(popup.lines.get(i), Some(Line::Pick { .. })).then_some(i)
}

/// Whether a hover menu stays up with the pointer at (`x`, `y`): on the
/// pill it hangs from, on the menu, or anywhere between the two on the
/// way down.
pub fn hover_stays(panel: Rect, chip: Rect, x: f32, y: f32) -> bool {
    let between = y >= chip.y + chip.h && y < panel.y && x >= chip.x.min(panel.x) && x < panel.right().max(chip.right());
    panel.contains(x, y) || chip.contains(x, y) || between
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hover_menu_lasts_from_its_pill_down_onto_itself() {
        let chip = Rect { x: 100.0, y: 14.0, w: 60.0, h: 18.0 };
        let panel = Rect { x: 100.0, y: 48.0, w: 300.0, h: 120.0 };
        // On the pill, on the menu, and all the way between the two.
        for (x, y) in [(110.0, 20.0), (120.0, 100.0), (130.0, 33.0), (130.0, 40.0), (130.0, 47.0), (155.0, 45.0)] {
            assert!(hover_stays(panel, chip, x, y), "{x},{y}");
        }
        // Heading diagonally for a row further along is still on the way.
        assert!(hover_stays(panel, chip, 220.0, 44.0));
        // Off to the side of the pill, above it, or past the menu: gone.
        for (x, y) in [(90.0, 20.0), (130.0, 5.0), (420.0, 100.0), (130.0, 180.0), (300.0, 20.0)] {
            assert!(!hover_stays(panel, chip, x, y), "{x},{y}");
        }
    }

    type P = PopupMetrics;

    fn picks(lines: &[Line]) -> Vec<(String, String, Act)> {
        lines
            .iter()
            .filter_map(|l| match l {
                Line::Pick { label, hint, act, .. } => Some((label.clone(), hint.clone(), *act)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_folded_team_lists_its_members_and_the_way_to_unfold() {
        let (lead, a, b) = (PaneId(1), PaneId(2), PaneId(3));
        let lines = team_lines(lead, &[(a, "Add refund endpoint — api".into(), Dot::Done), (b, "Refund button — web".into(), Dot::Waiting)]);
        assert_eq!(lines[0], Line::Note("Team of 2".into()));
        assert_eq!(lines[1], Line::Pick { label: "Add refund endpoint — api".into(), hint: "Done".into(), dot: Some(Dot::Done), act: Act::GoTo(a) });
        assert_eq!(
            picks(&lines),
            [
                ("Add refund endpoint — api".into(), "Done".into(), Act::GoTo(a)),
                ("Refund button — web".into(), "Needs you".into(), Act::GoTo(b)),
                ("Unfold team".into(), String::new(), Act::Fold(lead)),
            ]
        );
        assert_eq!(lines[3], Line::Rule);
        let words: Vec<&str> = [Dot::Idle, Dot::Working, Dot::Waiting, Dot::Done, Dot::Failed].into_iter().map(dot_word).collect();
        assert_eq!(words, ["Idle", "Working", "Needs you", "Done", "Failed"]);
    }

    #[test]
    fn a_tabs_menu_offers_what_its_place_in_a_team_allows() {
        let (tab, lead) = (PaneId(5), PaneId(1));
        let labels = |lines: Vec<Line>| picks(&lines).into_iter().map(|(label, _, act)| (label, act)).collect::<Vec<_>>();
        assert_eq!(labels(tab_lines(tab, None, None)), [("Close tab".to_string(), Act::CloseTab(tab))]);
        assert_eq!(
            labels(tab_lines(tab, Some(lead), None)),
            [("Go to lead".into(), Act::GoTo(lead)), ("Leave team".into(), Act::Leave(tab)), ("Fold team".into(), Act::Fold(lead)), ("Close tab".into(), Act::CloseTab(tab))]
        );
        assert_eq!(labels(tab_lines(tab, None, Some(false))), [("Fold team".into(), Act::Fold(tab)), ("Close team…".into(), Act::CloseTab(tab))]);
        assert_eq!(labels(tab_lines(tab, None, Some(true)))[0], ("Unfold team".into(), Act::Fold(tab)));
    }

    #[test]
    fn the_menu_stays_in_the_window_and_only_picks_can_be_hit() {
        let popup = Popup { kind: Kind::Context, lines: tab_lines(PaneId(5), Some(PaneId(1)), None), x: 760.0, hovered: None };
        let l = layout(LogicalSize::new(900.0, 600.0), &popup);
        assert_eq!((l.panel.w, l.panel.y), (P::WIDTH, P::TOP));
        assert_eq!(l.panel.right(), 900.0 - 8.0, "pulled back inside");
        assert_eq!(l.rows.len(), popup.lines.len());
        assert_eq!(l.panel.h, 3.0 * P::ROW_H + P::RULE_H + P::ROW_H + 2.0 * P::PAD);
        assert_eq!(l.rows[0].y, l.panel.y + P::PAD);
        assert!(l.rows.windows(2).all(|w| w[1].y == w[0].y + w[0].h));
        for (i, row) in l.rows.iter().enumerate() {
            let (cx, cy) = row.centre();
            let picked = matches!(popup.lines[i], Line::Pick { .. });
            assert_eq!(hit(&l, &popup, cx, cy), picked.then_some(i), "line {i}");
        }
        assert_eq!(hit(&l, &popup, l.panel.x - 5.0, l.rows[0].y + 5.0), None);
        let at_left = Popup { x: -40.0, ..popup };
        assert_eq!(layout(LogicalSize::new(900.0, 600.0), &at_left).panel.x, 8.0);
    }
}
